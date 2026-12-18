//! PipeWire capture: finds gamescope's node, negotiates a small image with its
//! custom fields, and publishes the newest frame (SPEC §6).

use {
    crate::{
        app::{App, CaptureState},
        layout::Frame,
    },
    pipewire::{
        self as pw,
        context::ContextRc,
        main_loop::MainLoopRc,
        node::{Node, NodeListener},
        properties::properties,
        spa::{
            param::{
                ParamType,
                format::{FormatProperties, MediaSubtype, MediaType},
                video::{VideoFormat, VideoInfoRaw},
            },
            pod::{ChoiceValue, Object, Pod, Property, Value, serialize::PodSerializer},
            utils::{Choice, ChoiceEnum, ChoiceFlags, Direction, Fraction, Id, Rectangle},
        },
        stream::{StreamFlags, StreamRc, StreamState},
        types::ObjectType,
    },
    std::{
        cell::{Cell, RefCell},
        io::Cursor,
        rc::Rc,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread::sleep,
        time::{Duration, Instant},
    },
};

// gamescope's custom negotiation fields, from src/pipewire_gamescope.hpp
// (checked at tag 3.16.28). requested_size asks gamescope to composite the
// capture at a smaller size on the GPU; both are optional on gamescope's side.
const SPA_FORMAT_VIDEO_REQUESTED_SIZE: u32 = 0x70000;
const SPA_FORMAT_VIDEO_GAMESCOPE_FOCUS_APPID: u32 = 0x70001;

// Stable ABI value from spa/utils/type.h.
const SPA_TYPE_OBJECT_FORMAT: u32 = 0x40003;

/// How often the loops look at the shared state.
const POLL: Duration = Duration::from_millis(100);
const RECONNECT: Duration = Duration::from_secs(2);
const ONCE_LIMIT: Duration = Duration::from_secs(15);

// Set by the signal handler, which may only touch an atomic.
static QUIT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_signal: libc::c_int) {
    QUIT.store(true, Ordering::SeqCst);
}

/// Turn Ctrl+C and SIGTERM into a flag, so the stream is always closed by its
/// destructor. gamescope renegotiates its capture size for us, and a client
/// that vanishes mid-frame crashes the compositor, and the game with it.
pub fn install_signal_handler() {
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
}

pub fn interrupted() -> bool {
    QUIT.load(Ordering::SeqCst)
}

/// A setup failure that ends a capture session before it produces frames.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("pipewire {op}: {source}")]
    Pipewire {
        op: &'static str,
        #[source]
        source: pw::Error,
    },
    #[error("{op} timer: {source}")]
    Timer {
        op: &'static str,
        #[source]
        source: pw::spa::utils::result::Error,
    },
    #[error("building the format pod failed")]
    BuildPod,
}

/// The client's format offer.
///
/// No VideoModifier on purpose: gamescope advertises a DMA-BUF format
/// variant (with modifier) and a shared-memory variant (without), and
/// omitting the modifier selects shared memory, which maps cleanly
/// everywhere, NVIDIA included. Size is a wide range because gamescope
/// advertises its size as fixed; the custom requested_size is what
/// makes it renegotiate to a small capture.
fn format_pod(sample_height: u32) -> Vec<u8> {
    let h = sample_height;
    let w = h.saturating_mul(16) / 9; // rough aspect; gamescope aspect-fits and rounds
    let obj = Object {
        type_: SPA_TYPE_OBJECT_FORMAT,
        id: ParamType::EnumFormat.as_raw(),
        properties: vec![
            Property::new(
                FormatProperties::MediaType.as_raw(),
                Value::Id(Id(MediaType::Video.as_raw())),
            ),
            Property::new(
                FormatProperties::MediaSubtype.as_raw(),
                Value::Id(Id(MediaSubtype::Raw.as_raw())),
            ),
            Property::new(
                FormatProperties::VideoFormat.as_raw(),
                Value::Id(Id(VideoFormat::BGRx.as_raw())),
            ),
            Property::new(
                FormatProperties::VideoSize.as_raw(),
                Value::Choice(ChoiceValue::Rectangle(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Rectangle {
                            width: w,
                            height: h,
                        },
                        min: Rectangle {
                            width: 1,
                            height: 1,
                        },
                        max: Rectangle {
                            width: 16384,
                            height: 16384,
                        },
                    },
                ))),
            ),
            Property::new(
                FormatProperties::VideoFramerate.as_raw(),
                Value::Fraction(Fraction { num: 0, denom: 1 }),
            ),
            Property::new(
                SPA_FORMAT_VIDEO_REQUESTED_SIZE,
                Value::Rectangle(Rectangle {
                    width: w,
                    height: h,
                }),
            ),
            Property::new(SPA_FORMAT_VIDEO_GAMESCOPE_FOCUS_APPID, Value::Long(0)),
        ],
    };
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(obj))
        .expect("pod serialization cannot fail")
        .0
        .into_inner()
}

/// Wait until the capture node exists; return its global id, or None when
/// `give_up` says so.
///
/// Matches media.name against the configured node name (default
/// "gamescope"), not node.name: NixOS wraps the binary, which turns
/// node.name into ".gamescope-wrapped". media.name stays "gamescope"
/// on every distribution.
///
/// The registry's global event only carries a node's terse properties
/// (node.name, media.class, ...); media.name is in the full node info.
/// So every candidate video node is bound and its info inspected.
fn discover(
    mainloop: &MainLoopRc,
    core: &pw::core::CoreRc,
    node_name: &str,
    give_up: impl Fn() -> bool + 'static,
) -> Result<Option<u32>, CaptureError> {
    let node_name = node_name.to_string();
    let registry = Rc::new(
        core.get_registry_rc()
            .map_err(|source| CaptureError::Pipewire {
                op: "registry",
                source,
            })?,
    );
    let found: Rc<Cell<Option<u32>>> = Rc::new(Cell::new(None));
    // Bound candidates with their info listeners, alive until
    // discovery ends.
    let candidates: Rc<RefCell<Vec<(Node, NodeListener)>>> = Rc::new(RefCell::new(Vec::new()));

    let _listener = registry
        .add_listener_local()
        .global({
            let registry = registry.clone();
            let found = found.clone();
            let candidates = candidates.clone();
            let ml = mainloop.clone();
            let node_name = node_name.clone();
            move |global| {
                if global.type_ != ObjectType::Node || found.get().is_some() {
                    return;
                }
                if let Some(props) = global.props {
                    // media.class is part of the terse properties; use
                    // it to skip audio nodes. Absence means "inspect".
                    if !props
                        .get("media.class")
                        .unwrap_or("Video")
                        .contains("Video")
                    {
                        return;
                    }
                }
                let node: Node = match registry.bind(global) {
                    Ok(node) => node,
                    Err(_) => return,
                };
                let id = global.id;
                let info_listener = node
                    .add_listener_local()
                    .info({
                        let found = found.clone();
                        let ml = ml.clone();
                        let node_name = node_name.clone();
                        move |info| {
                            let hit = info
                                .props()
                                .is_some_and(|p| p.get("media.name") == Some(node_name.as_str()));
                            if hit && found.get().is_none() {
                                found.set(Some(id));
                                ml.quit();
                            }
                        }
                    })
                    .register();
                candidates.borrow_mut().push((node, info_listener));
            }
        })
        .register();

    let timer = mainloop.loop_().add_timer({
        let ml = mainloop.clone();
        let found = found.clone();
        move |_expirations| {
            if found.get().is_some() || give_up() {
                ml.quit();
            }
        }
    });
    timer
        .update_timer(Some(POLL), Some(POLL))
        .into_result()
        .map_err(|source| CaptureError::Timer {
            op: "discovery",
            source,
        })?;

    mainloop.run();
    Ok(found.get())
}

/// What a session was opened for; it ends when one of these changes.
#[derive(Clone, PartialEq)]
struct Wanted {
    sample_height: u32,
    node_name: String,
}

fn wanted(app: &App) -> Option<Wanted> {
    if app.quitting() {
        return None;
    }
    let state = app.state();
    state.capture_wanted().then(|| Wanted {
        sample_height: state.config.capture.sample_height,
        node_name: state.config.capture.node_name.clone(),
    })
}

/// Capture whenever someone needs the image, until the daemon stops.
pub fn run(app: &Arc<App>) {
    while !app.quitting() {
        let Some(wanted) = wanted(app) else {
            app.state().capture = CaptureState::Off;
            sleep(POLL);
            continue;
        };
        app.state().capture = CaptureState::Waiting;
        let result = session(app, &wanted, None);
        // A new session must not start from the image of the previous one.
        app.frame().frame = None;
        {
            let mut state = app.state();
            state.capture = CaptureState::Waiting;
            state.frames_per_second = 0.0;
        }
        let reason = match result {
            Ok(None) => continue,
            Ok(Some(reason)) => reason,
            Err(e) => e.to_string(),
        };
        tracing::warn!("capture ended: {reason}");
        let retry_at = Instant::now() + RECONNECT;
        while Instant::now() < retry_at && !app.quitting() {
            sleep(POLL);
        }
    }
}

/// Capture a single frame, for `--once`.
pub fn once(app: &Arc<App>) -> Result<Frame, String> {
    let wanted = {
        let state = app.state();
        Wanted {
            sample_height: state.config.capture.sample_height,
            node_name: state.config.capture.node_name.clone(),
        }
    };
    let deadline = Instant::now() + ONCE_LIMIT;
    match session(app, &wanted, Some(deadline)) {
        Err(e) => Err(e.to_string()),
        Ok(Some(reason)) => Err(reason),
        Ok(None) => app
            .frame()
            .frame
            .take()
            .ok_or_else(|| "no image received; is gamescope running?".into()),
    }
}

/// One capture session. Returns None when it is not wanted anymore, or why it
/// stopped. With a deadline, it ends at the first frame or at the deadline.
fn session(
    app: &Arc<App>,
    expected: &Wanted,
    deadline: Option<Instant>,
) -> Result<Option<String>, CaptureError> {
    let finished = {
        let app = app.clone();
        let expected = expected.clone();
        move || match deadline {
            Some(deadline) => {
                interrupted() || Instant::now() >= deadline || app.frame().frame.is_some()
            },
            None => wanted(&app).as_ref() != Some(&expected),
        }
    };

    let mainloop = MainLoopRc::new(None).map_err(|source| CaptureError::Pipewire {
        op: "main loop",
        source,
    })?;
    let context = ContextRc::new(&mainloop, None).map_err(|source| CaptureError::Pipewire {
        op: "context",
        source,
    })?;
    let core = context
        .connect_rc(None)
        .map_err(|source| CaptureError::Pipewire {
            op: "connect",
            source,
        })?;
    tracing::info!("waiting for gamescope");
    let Some(node_id) = discover(&mainloop, &core, &expected.node_name, finished.clone())? else {
        return Ok(None);
    };
    tracing::info!("capturing gamescope node {node_id}");

    let stream = StreamRc::new(
        core.clone(),
        "steam-ambient-sync",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|source| CaptureError::Pipewire {
        op: "stream",
        source,
    })?;

    let ended: Rc<RefCell<Option<String>>> = Rc::default();
    let size = Rc::new(Cell::new((0, 0)));
    let received = Rc::new(Cell::new(0u32));

    let _listener = stream
        .add_local_listener_with_user_data(())
        .state_changed({
            let ended = ended.clone();
            let ml = mainloop.clone();
            move |_stream, _data, _old, new| {
                let reason = match new {
                    StreamState::Error(e) => format!("stream error: {e}"),
                    StreamState::Unconnected => "gamescope went away".into(),
                    _ => return,
                };
                *ended.borrow_mut() = Some(reason);
                ml.quit();
            }
        })
        .param_changed({
            let size = size.clone();
            move |_stream, _data, id, param| {
                let Some(param) = param.filter(|_| id == ParamType::Format.as_raw()) else {
                    return;
                };
                let mut info = VideoInfoRaw::new();
                if info.parse(param).is_ok() {
                    let new = (info.size().width as usize, info.size().height as usize);
                    if size.replace(new) != new {
                        tracing::info!("capture size {}x{}", new.0, new.1);
                    }
                }
            }
        })
        .process({
            let app = app.clone();
            let size = size.clone();
            let received = received.clone();
            move |stream, _data| {
                // Keep only the newest of the queued buffers. Dropping one
                // gives it back to gamescope.
                let mut newest = None;
                while let Some(buffer) = stream.dequeue_buffer() {
                    newest = Some(buffer);
                }
                let Some(mut buffer) = newest else {
                    return;
                };
                let Some(data) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let (width, height) = size.get();
                let offset = data.chunk().offset() as usize;
                let len = data.chunk().size() as usize;
                let stride = data.chunk().stride();
                let Some(bytes) = data.data() else {
                    return;
                };
                let start = offset.min(bytes.len());
                let end = start.saturating_add(len).min(bytes.len());
                let mut slot = app.frame();
                // Reuse the previous allocation.
                let mut frame = slot.frame.take().unwrap_or_default();
                frame.data.clear();
                frame.data.extend_from_slice(&bytes[start..end]);
                frame.width = width;
                frame.height = height;
                frame.stride = if stride > 0 {
                    stride as usize
                } else {
                    width * 4
                };
                if frame.is_usable() {
                    slot.frame = Some(frame);
                    slot.number += 1;
                    received.set(received.get() + 1);
                }
            }
        })
        .register()
        .map_err(|source| CaptureError::Pipewire {
            op: "stream listener",
            source,
        })?;

    let pod = format_pod(expected.sample_height);
    let pod = Pod::from_bytes(&pod).ok_or(CaptureError::BuildPod)?;
    stream
        .connect(
            Direction::Input,
            Some(node_id),
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut [pod],
        )
        .map_err(|source| CaptureError::Pipewire {
            op: "stream connect",
            source,
        })?;

    let timer = mainloop.loop_().add_timer({
        let app = app.clone();
        let ml = mainloop.clone();
        let since = Cell::new(Instant::now());
        move |_expirations| {
            if finished() {
                ml.quit();
                return;
            }
            let has_frame = app.frame().frame.is_some();
            let mut state = app.state();
            if has_frame {
                state.capture = CaptureState::Running;
            }
            let elapsed = since.get().elapsed().as_secs_f64();
            if elapsed >= 1.0 {
                state.frames_per_second = f64::from(received.take()) / elapsed;
                since.set(Instant::now());
            }
        }
    });
    timer
        .update_timer(Some(POLL), Some(POLL))
        .into_result()
        .map_err(|source| CaptureError::Timer {
            op: "session",
            source,
        })?;

    mainloop.run();
    Ok(ended.take())
}
