//! Whether the game shows HDR content, which gamescope tells through a
//! property of its X11 root window (SPEC §6).

use {
    crate::app::{App, CaptureState},
    std::{fs, sync::Arc, thread, time::Duration},
    x11rb::{
        connection::Connection,
        errors::ReplyError,
        protocol::xproto::{AtomEnum, ConnectionExt},
        rust_connection::RustConnection,
    },
};

const PROPERTY: &[u8] = b"GAMESCOPE_COLOR_APP_WANTS_HDR_FEEDBACK";
const POLL: Duration = Duration::from_millis(500);

/// Follow the content while the capture runs. In a thread of its own, because
/// an X server that hangs must hold back neither the capture nor the strip.
pub fn spawn(app: &Arc<App>) {
    let app = app.clone();
    thread::spawn(move || {
        let mut displays = Vec::new();
        loop {
            if app.state().capture != CaptureState::Running {
                displays.clear(); // the next session may have other ones
                app.state().hdr = false;
            } else {
                if displays.is_empty() {
                    displays = connect();
                }
                let hdr = displays
                    .iter()
                    .try_fold(false, |hdr, x| read(x).map(|v| hdr | v));
                if hdr.is_err() {
                    displays.clear();
                }
                let hdr = hdr.unwrap_or(false);
                let mut state = app.state();
                if state.hdr != hdr {
                    tracing::info!(
                        "{} content",
                        if hdr {
                            "HDR"
                        } else {
                            "SDR"
                        }
                    );
                }
                state.hdr = hdr;
            }
            thread::sleep(POLL);
        }
    });
}

/// Every X server of the machine: the service does not know which one belongs
/// to gamescope, and only that one has the property.
fn connect() -> Vec<RustConnection> {
    fs::read_dir("/tmp/.X11-unix")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number: u32 = name.strip_prefix('X')?.parse().ok()?;
            Some(x11rb::connect(Some(&format!(":{number}"))).ok()?.0)
        })
        .collect()
}

/// gamescope only creates the property at the first HDR content.
fn read(x: &RustConnection) -> Result<bool, ReplyError> {
    let atom = x.intern_atom(false, PROPERTY)?.reply()?.atom;
    let root = x.setup().roots[0].root;
    let value = x
        .get_property(false, root, atom, AtomEnum::CARDINAL, 0, 1)?
        .reply()?;
    Ok(value
        .value32()
        .and_then(|mut v| v.next())
        .is_some_and(|v| v != 0))
}
