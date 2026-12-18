//! The configuration page and its API (SPEC §7).

use {
    crate::{
        app::{App, Draft, State, lock},
        calibration::{Calibration, PALETTE},
        config::{Config, Segment},
        engine::identify_color,
        layout,
        trial::{self, Trial},
        wled,
    },
    argon2::{
        Argon2,
        password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    },
    percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode},
    serde::{Deserialize, de::DeserializeOwned},
    serde_json::{Value, json},
    std::{
        fs::File,
        io::Read,
        net::{IpAddr, Ipv4Addr, UdpSocket},
        panic::{AssertUnwindSafe, catch_unwind},
        path::Path,
        sync::Arc,
        thread,
        time::{Duration, Instant, SystemTime},
    },
    tiny_http::{Header, Method, Request, Response, Server},
};

/// Enough for a slow WLED test not to hold the page back.
const WORKERS: usize = 6;
const MAX_BODY: u64 = 256 * 1024;
const COOKIE: &str = "gls_session";
const PREVIEW_ASPECT: f64 = 16.0 / 9.0;
/// The image is sent uncompressed: 170 KB at this width.
const PREVIEW_WIDTH: usize = 320;

struct Reply {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    cookie: Option<String>,
}

impl Reply {
    fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Reply {
        Reply {
            status,
            content_type,
            body: body.into(),
            cookie: None,
        }
    }

    fn json(value: Value) -> Reply {
        Reply::new(200, "application/json", value.to_string())
    }

    fn error(status: u16, message: impl std::fmt::Display) -> Reply {
        let body = json!({ "error": message.to_string() }).to_string();
        Reply::new(status, "application/json", body)
    }
}

type Outcome = Result<Reply, Reply>;

fn bad_request(message: impl std::fmt::Display) -> Reply {
    Reply::error(400, message)
}

fn ok() -> Outcome {
    Ok(Reply::json(json!({ "ok": true })))
}

/// Listen in the background. The daemon works without its page, so a port
/// already in use is reported and retried.
pub fn spawn(app: &Arc<App>) {
    let app = app.clone();
    thread::spawn(move || {
        let port = app.state().config.web.port;
        let server = loop {
            match Server::http(("0.0.0.0", port)) {
                Ok(server) => break server,
                Err(e) => {
                    tracing::warn!("cannot serve the configuration page on port {port}: {e}");
                    thread::sleep(Duration::from_secs(10));
                },
            }
        };
        tracing::info!("configuration page: {}", page_url(&app.state()));
        serve(&app, Arc::new(server));
    });
}

fn serve(app: &Arc<App>, server: Arc<Server>) {
    for _ in 0..WORKERS {
        let (app, server) = (app.clone(), server.clone());
        thread::spawn(move || {
            while let Ok(mut request) = server.recv() {
                let reply = catch_unwind(AssertUnwindSafe(|| handle(&app, &mut request)))
                    .unwrap_or_else(|_| Err(Reply::error(500, "internal error")))
                    .unwrap_or_else(|error| error);
                let _ = request.respond(respond(reply));
            }
        });
    }
}

fn respond(reply: Reply) -> Response<std::io::Cursor<Vec<u8>>> {
    let header = |name: &str, value: &str| {
        Header::from_bytes(name, value).expect("header values are plain ASCII")
    };
    let mut response = Response::from_data(reply.body)
        .with_status_code(reply.status)
        .with_header(header("Content-Type", reply.content_type))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("X-Content-Type-Options", "nosniff"))
        .with_header(header("X-Frame-Options", "DENY"))
        .with_header(header(
            "Content-Security-Policy",
            "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'",
        ));
    if let Some(cookie) = &reply.cookie {
        response.add_header(header("Set-Cookie", cookie));
    }
    response
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}

/// Accept the names this machine can be reached by, and nothing a DNS
/// rebinding attack could use.
fn host_allowed(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    };
    let own = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let own = own.trim().to_lowercase();
    let name = name.to_lowercase();
    name.parse::<IpAddr>().is_ok()
        || name == "localhost"
        || (!own.is_empty() && (name == own || name == format!("{own}.local")))
}

fn logged_in(app: &App, request: &Request) -> bool {
    if app.state().config.web.password_hash.is_none() {
        return true;
    }
    if request
        .remote_addr()
        .is_some_and(|a| a.ip().to_canonical().is_loopback())
    {
        return true;
    }
    let sessions = lock(&app.sessions);
    header(request, "Cookie")
        .unwrap_or("")
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .any(|(name, value)| name == COOKIE && sessions.contains(value))
}

fn random_bytes() -> Result<[u8; 16], Reply> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| Reply::error(500, e))?;
    Ok(bytes)
}

fn new_session(app: &App) -> Result<String, Reply> {
    let token: String = random_bytes()?.iter().map(|b| format!("{b:02x}")).collect();
    lock(&app.sessions).insert(token.clone());
    Ok(format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000"
    ))
}

fn handle(app: &App, request: &mut Request) -> Outcome {
    if !header(request, "Host").is_some_and(host_allowed) {
        return Err(Reply::error(403, "unknown host name"));
    }
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));

    let method = request.method().clone();
    if method == Method::Get {
        let file = match path {
            "/" => Some((
                "text/html; charset=utf-8",
                include_str!("../web/index.html"),
            )),
            "/app.js" => Some(("text/javascript", include_str!("../web/app.js"))),
            "/style.css" => Some(("text/css", include_str!("../web/style.css"))),
            "/screen" => Some((
                "text/html; charset=utf-8",
                include_str!("../web/screen.html"),
            )),
            "/screen.js" => Some(("text/javascript", include_str!("../web/screen.js"))),
            _ => None,
        };
        if let Some((content_type, body)) = file {
            return Ok(Reply::new(200, content_type, body));
        }
    }

    let mut body = String::new();
    if method == Method::Post {
        // Other web sites cannot send this type without a preflight request,
        // which gets no permission here.
        if !header(request, "Content-Type").is_some_and(|t| t.starts_with("application/json")) {
            return Err(Reply::error(415, "JSON expected"));
        }
        request
            .as_reader()
            .take(MAX_BODY)
            .read_to_string(&mut body)
            .map_err(bad_request)?;
        if path == "/api/login" {
            return login(app, &body);
        }
    }
    if !logged_in(app, request) {
        return Err(Reply::error(401, "password required"));
    }
    match method {
        Method::Get => get(app, path, query),
        Method::Post => post(app, path, &body),
        _ => Err(Reply::error(405, "method not allowed")),
    }
}

fn parse<T: DeserializeOwned>(body: &str) -> Result<T, Reply> {
    serde_json::from_str(body).map_err(bad_request)
}

#[derive(Deserialize)]
struct Password {
    password: String,
}

fn login(app: &App, body: &str) -> Outcome {
    let Password { password } = parse(body)?;
    let hash = app.state().config.web.password_hash.clone();
    if let Some(hash) = hash {
        let valid = PasswordHash::new(&hash).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(password.as_bytes(), &hash)
                .is_ok()
        });
        if !valid {
            thread::sleep(Duration::from_millis(500));
            return Err(Reply::error(401, "wrong password"));
        }
    }
    let mut reply = Reply::json(json!({ "ok": true }));
    reply.cookie = Some(new_session(app)?);
    Ok(reply)
}

/// An empty password removes it. Every other session is closed.
fn set_password(app: &App, body: &str) -> Outcome {
    let Password { password } = parse(body)?;
    let hash = if password.is_empty() {
        None
    } else {
        let salt = SaltString::encode_b64(&random_bytes()?).map_err(|e| Reply::error(500, e))?;
        let hash = Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map_err(|e| Reply::error(500, e))?;
        Some(hash.to_string())
    };
    {
        let mut state = app.state();
        state.reload();
        let mut config = state.config.clone();
        config.web.password_hash = hash;
        state.save(config).map_err(|e| Reply::error(500, e))?;
    }
    lock(&app.sessions).clear();
    let mut reply = Reply::json(json!({ "ok": true }));
    reply.cookie = Some(new_session(app)?);
    Ok(reply)
}

/// The address to open from another device. Connecting a UDP socket sends
/// nothing; it only asks the system which of its addresses it would use.
fn page_url(state: &State) -> String {
    let towards = |target: &str| -> Option<IpAddr> {
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect((target.parse::<IpAddr>().ok()?, 9)).ok()?;
        Some(socket.local_addr().ok()?.ip())
    };
    let ip = state
        .config
        .wled
        .host
        .as_deref()
        .and_then(towards)
        .or_else(|| towards("1.1.1.1"))
        .filter(|ip| !ip.is_unspecified())
        .unwrap_or(Ipv4Addr::LOCALHOST.into());
    format!("http://{ip}:{}", state.config.web.port)
}

fn cells_json(segments: &[Segment]) -> Value {
    segments
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let cells: Vec<[f64; 4]> = layout::cells(s, PREVIEW_ASPECT)
                .iter()
                .map(|c| [c.x0, c.y0, c.x1 - c.x0, c.y1 - c.y0])
                .collect();
            json!({
                "name": s.name,
                "first_led": s.first_led,
                "leds": s.leds,
                "direction": s.direction,
                "enabled": s.enabled,
                "color": identify_color(i),
                "cells": cells,
            })
        })
        .collect()
}

fn calibration_json(c: &Calibration) -> Value {
    let step = &c.steps[c.current];
    json!({
        "current": c.current,
        "name": PALETTE[c.current].0,
        "screen": c.screen_color(),
        "adjusted": step.adjusted,
        "measured": step.measured.is_some(),
        "steps": PALETTE.iter().zip(&c.steps).map(|((name, rgb), step)| json!({
            "name": name,
            "rgb": rgb,
            "done": step.done,
        })).collect::<Vec<_>>(),
        "review": c.review.as_ref().map(|r| json!({
            "corrected": r.corrected,
            "nominal": c.steps.iter().filter(|s| s.done && s.measured.is_none()).count(),
        })),
    })
}

/// What the TV has to show full screen, if anything.
fn screen_json(state: &State) -> Value {
    if let Some(calibration) = &state.calibration {
        json!({ "color": calibration.screen_color() })
    } else if let Some(trial) = &state.trial {
        // The plugin shows it from a page of Steam, hence the port.
        json!({
            "image": format!(
                "/api/folder/image?path={}",
                utf8_percent_encode(&trial.image, NON_ALPHANUMERIC)
            ),
            "port": state.config.web.port,
        })
    } else {
        Value::Null
    }
}

fn state_json(state: &State) -> Value {
    let mut config = serde_json::to_value(&state.config).expect("the config is plain data");
    let has_password = state.config.web.password_hash.is_some();
    config
        .as_object_mut()
        .expect("the config is a table")
        .remove("web");
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "url": page_url(state),
        "revision": state.revision,
        "config": config,
        "config_error": state.config_error,
        "has_password": has_password,
        "calibrated": state.config.correction.saved_at.is_some()
            || !state.config.correction.is_identity(),
        "cells": cells_json(&state.config.segments),
        "status": status_json(state),
    })
}

fn status_json(state: &State) -> Value {
    json!({
        "paused": state.paused,
        "capture": state.capture.name(),
        "fps": state.frames_per_second.round(),
        "hdr": state.hdr,
        "sending": state.sending,
        "wled_error": state.wled_error,
    })
}

/// The `path` parameter, the only one of its query.
fn path_parameter(query: &str) -> Result<Option<String>, Reply> {
    let Some(value) = query.strip_prefix("path=") else {
        return Ok(None);
    };
    let path = percent_decode_str(value)
        .decode_utf8()
        .map_err(bad_request)?;
    Ok(Some(path.into_owned()))
}

/// The given folder. By default the saved one, or the home directory if there
/// is none or if it is gone.
fn folder(app: &App, path: Option<String>) -> Outcome {
    let folder = match path {
        Some(path) => trial::list(&app.home, Path::new(&path)),
        None => {
            let saved = app.state().config.trial.folder.clone();
            saved
                .and_then(|path| trial::list(&app.home, &path).ok())
                .map_or_else(|| trial::list(&app.home, &app.home), Ok)
        },
    };
    let folder = folder.map_err(bad_request)?;
    Ok(Reply::json(json!({
        "path": folder.path,
        "parent": folder.parent,
        "folders": folder.folders,
        "images": folder.images,
    })))
}

fn get(app: &App, path: &str, query: &str) -> Outcome {
    match path {
        "/api/folder" => folder(app, path_parameter(query)?),
        "/api/folder/image" => {
            let path = path_parameter(query)?.unwrap_or_default();
            let (kind, file) =
                trial::find(&app.home, Path::new(&path)).map_err(|e| Reply::error(404, e))?;
            let image = std::fs::read(file).map_err(|e| Reply::error(404, e))?;
            Ok(Reply::new(200, kind, image))
        },
        "/api/state" => Ok(Reply::json(state_json(&app.state()))),
        "/api/live" => {
            let mut state = app.state();
            let now = Instant::now();
            let alive = |what: &str| query.split('&').any(|q| q == what);
            if alive("editor")
                && let Some(draft) = &mut state.draft
            {
                draft.seen = now;
            }
            if alive("calibration")
                && let Some(calibration) = &mut state.calibration
            {
                calibration.seen = now;
            }
            if alive("trial")
                && let Some(trial) = &mut state.trial
            {
                trial.seen = now;
            }
            let colors: String = state
                .colors
                .as_flattened()
                .iter()
                .map(|v| format!("{v:02x}"))
                .collect();
            // Lets the page ask only for images it does not have yet.
            let image = {
                let slot = app.frame();
                slot.frame.as_ref().map(|_| slot.number)
            };
            Ok(Reply::json(json!({
                "colors": colors,
                "image": image,
                "revision": state.revision,
                "status": status_json(&state),
                "draft": state.draft.is_some(),
                "calibration": state.calibration.as_ref().map(calibration_json),
                "trial": state.trial.as_ref().map(|t| &t.image),
            })))
        },
        "/api/image" => {
            let image = app.frame().frame.as_ref().map(|f| f.bmp(PREVIEW_WIDTH));
            let image = image.ok_or_else(|| Reply::error(404, "nothing is being captured"))?;
            Ok(Reply::new(200, "image/bmp", image))
        },
        "/api/screen" => {
            let screen = screen_json(&app.state());
            Ok(Reply::json(json!({ "screen": screen })))
        },
        "/api/qr" => {
            let url = page_url(&app.state());
            let code = qrcode::QrCode::new(url).map_err(|e| Reply::error(500, e))?;
            let svg = code
                .render::<qrcode::render::svg::Color>()
                .min_dimensions(200, 200)
                .build();
            Ok(Reply::new(200, "image/svg+xml", svg))
        },
        _ => Err(Reply::error(404, "not found")),
    }
}

/// Objects are merged, anything else is replaced.
fn merge(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(base), Value::Object(patch)) => {
            for (key, value) in patch {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        },
        (base, patch) => *base = patch,
    }
}

fn patch_config(app: &App, patch: Value) -> Outcome {
    if !patch.is_object() || patch.get("web").is_some() {
        return Err(bad_request("this setting cannot be changed here"));
    }
    let mut state = app.state();
    state.reload(); // never overwrite a hand edit made just before
    let mut value = serde_json::to_value(&state.config).map_err(bad_request)?;
    let new_layout = patch.get("segment").is_some();
    merge(&mut value, patch);
    let config: Config = serde_json::from_value(value).map_err(bad_request)?;
    state.save(config).map_err(bad_request)?;
    if new_layout {
        state.draft = None;
    }
    Ok(Reply::json(state_json(&state)))
}

#[derive(Deserialize)]
struct NewDraft {
    segments: Vec<Segment>,
    live: bool,
    /// Index of the last segment changed, to solve an overlap in its favor.
    edited: Option<usize>,
}

/// Why a draft is refused and, for an overlap, the fix or why there is none.
fn refused_draft(message: &str, segments: &[Segment], edited: Option<usize>) -> Reply {
    let room = edited.and_then(|i| layout::make_room(segments, i));
    let (fix, no_fix) = match room {
        Some(Ok(fix)) => (
            Some(json!({
                "segment": fix.segment,
                "first_led": fix.first_led,
                "leds": fix.leds,
            })),
            None,
        ),
        Some(Err(reason)) => (None, Some(reason)),
        None => (None, None),
    };
    let mut reply = Reply::json(json!({ "error": message, "fix": fix, "no_fix": no_fix }));
    reply.status = 400;
    reply
}

#[derive(Deserialize)]
struct Host {
    host: String,
}

impl Host {
    /// Only a plain host name: it ends up in a URL.
    fn checked(self) -> Result<String, Reply> {
        let mut config = Config::default();
        config.wled.host = Some(self.host.clone());
        config.validate().map_err(bad_request)?;
        Ok(self.host)
    }
}

fn post(app: &App, path: &str, body: &str) -> Outcome {
    #[derive(Deserialize)]
    struct Pause {
        paused: bool,
    }
    #[derive(Deserialize)]
    struct Choice {
        image: String,
    }
    match path {
        "/api/config" => patch_config(app, parse(body)?),
        "/api/password" => set_password(app, body),
        "/api/capture" => {
            app.state().paused = parse::<Pause>(body)?.paused;
            ok()
        },
        "/api/draft" => {
            let NewDraft {
                segments,
                live,
                edited,
            } = parse(body)?;
            layout::validate(&segments).map_err(|e| refused_draft(&e, &segments, edited))?;
            let cells = cells_json(&segments);
            app.state().draft = Some(Draft {
                segments,
                live,
                seen: Instant::now(),
            });
            Ok(Reply::json(json!({ "cells": cells })))
        },
        "/api/draft/close" => {
            app.state().draft = None;
            ok()
        },
        "/api/trial" => {
            let Choice { image } = parse(body)?;
            trial::find(&app.home, Path::new(&image)).map_err(bad_request)?;
            let mut state = app.state();
            needs_segment(&state)?;
            if state.calibration.is_some() {
                return Err(Reply::error(409, "a calibration is in progress"));
            }
            state.trial = Some(Trial {
                image,
                seen: Instant::now(),
            });
            ok()
        },
        "/api/trial/close" => {
            app.state().trial = None;
            ok()
        },
        "/api/wled/test" => {
            let report = wled::test(&parse::<Host>(body)?.checked()?).map_err(bad_request)?;
            Ok(Reply::json(json!({
                "name": report.name,
                "version": report.version,
                "leds": report.leds,
                "main_segment_only": report.main_segment_only,
                "realtime": report.realtime,
            })))
        },
        "/api/wled/fix" => {
            wled::use_whole_strip(&parse::<Host>(body)?.checked()?).map_err(bad_request)?;
            ok()
        },
        _ => match path.strip_prefix("/api/calibration/") {
            Some(action) => calibrate(app, action, body),
            None => Err(Reply::error(404, "not found")),
        },
    }
}

fn needs_segment(state: &State) -> Result<(), Reply> {
    if state.config.segments.iter().any(|s| s.enabled) {
        Ok(())
    } else {
        Err(bad_request("the layout needs at least one enabled segment"))
    }
}

fn calibrate(app: &App, action: &str, body: &str) -> Outcome {
    #[derive(Deserialize)]
    struct Adjust {
        rgb: [u8; 3],
    }
    #[derive(Deserialize)]
    struct Go {
        step: usize,
        keep: bool,
    }
    #[derive(Deserialize)]
    struct Keep {
        keep: bool,
    }
    #[derive(Deserialize)]
    struct Compare {
        corrected: bool,
    }

    let mut state = app.state();
    if action == "start" {
        needs_segment(&state)?;
        state.draft = None;
        state.trial = None;
        state.calibration = Some(Calibration::new());
        return Ok(Reply::json(calibration_json(
            state.calibration.as_ref().expect("just set"),
        )));
    }
    if action == "cancel" {
        state.calibration = None;
        return ok();
    }
    let Some(calibration) = &mut state.calibration else {
        return Err(Reply::error(409, "the calibration has ended"));
    };
    calibration.seen = Instant::now();
    match action {
        "adjust" => calibration.adjust(parse::<Adjust>(body)?.rgb),
        "go" => {
            let Go { step, keep } = parse(body)?;
            calibration.go(step, keep).map_err(bad_request)?;
        },
        "review" => calibration
            .start_review(parse::<Keep>(body)?.keep)
            .map_err(bad_request)?,
        "back" => calibration.back_to_colors(),
        "compare" => {
            let corrected = parse::<Compare>(body)?.corrected;
            if let Some(review) = &mut calibration.review {
                review.corrected = corrected;
            }
        },
        "save" => {
            let Some(review) = calibration.review.clone() else {
                return Err(bad_request("review the result first"));
            };
            state.reload();
            let mut config = state.config.clone();
            config.correction = review.correction;
            config.correction.saved_at = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()
                .map(|d| d.as_secs());
            config.light.saturation = 1.0;
            config.light.gamma = 1.0;
            config.light.saturation_hdr = 1.0;
            config.light.gamma_hdr = 1.0;
            state.save(config).map_err(bad_request)?;
            state.calibration = None;
            return Ok(Reply::json(state_json(&state)));
        },
        _ => return Err(Reply::error(404, "not found")),
    }
    Ok(Reply::json(calibration_json(calibration)))
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{app::tests::app, wled::tests::fake_wled},
        std::path::PathBuf,
    };

    struct Client {
        app: Arc<App>,
        path: PathBuf,
        base: String,
        agent: ureq::Agent,
    }

    fn client(tag: &str, config: &str) -> Client {
        let (app, path) = app(&format!("http-{tag}"), Some(config));
        let app = Arc::new(app);
        let server = Server::http("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.server_addr());
        serve(&app, Arc::new(server));
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        Client {
            app,
            path,
            base,
            agent,
        }
    }

    impl Client {
        fn get(&self, path: &str) -> (u16, String) {
            let mut r = self
                .agent
                .get(format!("{}{path}", self.base))
                .call()
                .unwrap();
            (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
        }

        fn post(&self, path: &str, body: Value) -> (u16, Value) {
            let mut r = self
                .agent
                .post(format!("{}{path}", self.base))
                .header("Content-Type", "application/json")
                .send(body.to_string())
                .unwrap();
            let text = r.body_mut().read_to_string().unwrap();
            (r.status().as_u16(), serde_json::from_str(&text).unwrap())
        }
    }

    const ONE_SEGMENT: &str = "[[segment]]\nname = \"a\"\nfirst_led = 0\nleds = 2\nstart = [0, 0]\ndirection = \"right\"\n";

    #[test]
    fn a_patch_changes_only_its_keys_and_reaches_the_file() {
        let c = client("patch", "[wled]\nhost = \"tv\"\n[light]\ngamma = 1.5\n");
        let (status, state) = c.post("/api/config", json!({ "light": { "brightness": 0.5 } }));
        assert_eq!(status, 200, "{state}");
        let saved = Config::load(&c.path).unwrap();
        assert_eq!(saved.light.brightness, 0.5);
        assert_eq!(saved.light.gamma, 1.5);
        assert_eq!(saved.wled.host.as_deref(), Some("tv"));
        // A hand edit made in between survives.
        std::fs::write(&c.path, "[wled]\nhost = \"edited\"\n").unwrap();
        c.post("/api/config", json!({ "light": { "brightness": 0.4 } }));
        assert_eq!(
            Config::load(&c.path).unwrap().wled.host.as_deref(),
            Some("edited")
        );
    }

    #[test]
    fn invalid_patches_are_explained_and_not_saved() {
        let c = client("invalid", "");
        for (patch, word) in [
            (json!({ "light": { "brightness": 2 } }), "brightness"),
            (json!({ "light": { "nope": 2 } }), "nope"),
            (json!({ "web": { "password_hash": "x" } }), "cannot"),
            (json!([]), "cannot"),
        ] {
            let (status, reply) = c.post("/api/config", patch);
            assert_eq!(status, 400);
            assert!(reply["error"].as_str().unwrap().contains(word), "{reply}");
        }
        assert_eq!(std::fs::read_to_string(&c.path).unwrap(), "");
    }

    #[test]
    fn a_draft_is_shown_but_saved_only_on_request() {
        let c = client("draft", "");
        let segment = json!({
            "name": "a", "first_led": 0, "leds": 4, "start": [0.5, 0],
            "direction": "left", "thickness": 8, "length": 100,
        });
        let (status, reply) = c.post(
            "/api/draft",
            json!({ "segments": [segment], "live": false }),
        );
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["cells"][0]["cells"][3][0], 0.0);
        assert!(c.app.state().draft.is_some());
        assert!(c.app.state().config.segments.is_empty());
        let (status, reply) = c.post(
            "/api/draft",
            json!({ "segments": [segment, segment], "live": false }),
        );
        assert_eq!(status, 400, "{reply}");
        assert!(reply["fix"].is_null() && reply["no_fix"].is_null());
        let mut next = segment.clone();
        next["name"] = json!("b");
        next["first_led"] = json!(2);
        let (status, reply) = c.post(
            "/api/draft",
            json!({ "segments": [segment, next], "live": false, "edited": 0 }),
        );
        assert_eq!(status, 400, "{reply}");
        assert!(reply["error"].as_str().unwrap().contains("both use LED 2"));
        assert_eq!(
            reply["fix"],
            json!({ "segment": 1, "first_led": 4, "leds": 2 })
        );
        c.post("/api/config", json!({ "segment": [segment] }));
        assert!(c.app.state().draft.is_none());
        assert_eq!(Config::load(&c.path).unwrap().segments.len(), 1);
    }

    #[test]
    fn password_protects_other_machines_only() {
        let c = client("password", "");
        let (status, _) = c.post("/api/password", json!({ "password": "sésame" }));
        assert_eq!(status, 200);
        let hash = c.app.state().config.web.password_hash.clone().unwrap();
        assert!(hash.starts_with("$argon2id$") && !hash.contains("sésame"));
        // The tests run on the machine itself, hence without a password.
        let (status, state) = c.get("/api/state");
        assert_eq!(status, 200);
        assert!(!state.contains("argon2"), "the hash never leaves");
        assert_eq!(c.post("/api/login", json!({ "password": "x" })).0, 401);
        assert_eq!(c.post("/api/login", json!({ "password": "sésame" })).0, 200);
        assert_eq!(c.post("/api/password", json!({ "password": "" })).0, 200);
        assert!(c.app.state().config.web.password_hash.is_none());
    }

    #[test]
    fn remote_requests_need_a_session() {
        let (app, _) = app("http-remote", Some("[web]\npassword_hash = \"$x\"\n"));
        let remote = |cookie: Option<&str>| -> Request {
            let mut r = tiny_http::TestRequest::new()
                .with_remote_addr("192.168.1.9:5000".parse().unwrap())
                .with_path("/api/state")
                .with_header(Header::from_bytes("Host", "192.168.1.2:8787").unwrap());
            if let Some(cookie) = cookie {
                r = r.with_header(Header::from_bytes("Cookie", cookie).unwrap());
            }
            r.into()
        };
        let status = |cookie: Option<&str>| match handle(&app, &mut remote(cookie)) {
            Ok(r) | Err(r) => r.status,
        };
        assert_eq!(status(None), 401);
        assert_eq!(status(Some("gls_session=guess")), 401);
        let cookie = new_session(&app).unwrap_or_else(|_| panic!());
        let pair = cookie.split(';').next().unwrap();
        assert_eq!(status(Some(&format!("other=1; {pair}"))), 200);
    }

    #[test]
    fn forged_requests_are_refused() {
        let c = client("forged", "");
        let url = format!("{}/api/capture", c.base);
        let simple = c
            .agent
            .post(&url)
            .header("Content-Type", "text/plain")
            .send("{\"paused\":true}")
            .unwrap();
        assert_eq!(simple.status().as_u16(), 415);
        let rebound = c
            .agent
            .get(format!("{}/api/state", c.base))
            .header("Host", "evil.example:8787")
            .call()
            .unwrap();
        assert_eq!(rebound.status().as_u16(), 403);
        assert!(!c.app.state().paused);
    }

    #[test]
    fn host_names() {
        for good in ["192.168.1.2:8787", "localhost", "[::1]:8787", "LOCALHOST:1"] {
            assert!(host_allowed(good), "{good}");
        }
        for bad in ["evil.com", "192.168.1.2.evil.com", "", "[evil]"] {
            assert!(!host_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn calibration_from_start_to_save() {
        let c = client(
            "calibration",
            &format!(
                "[light]\nsaturation = 2.3\ngamma_hdr = 1.4\nbrightness = 0.75\n{ONE_SEGMENT}"
            ),
        );
        assert_eq!(c.get("/api/screen").1, "{\"screen\":null}");
        assert_eq!(
            c.post("/api/calibration/adjust", json!({"rgb": [1, 2, 3]}))
                .0,
            409
        );
        assert_eq!(c.post("/api/calibration/start", json!({})).0, 200);
        assert_eq!(
            c.get("/api/screen").1,
            "{\"screen\":{\"color\":[255,255,255]}}"
        );
        for step in 1..=8 {
            c.post("/api/calibration/adjust", json!({ "rgb": [200, 150, 100] }));
            c.post("/api/calibration/go", json!({ "step": step, "keep": true }));
        }
        assert_eq!(c.post("/api/calibration/save", json!({})).0, 400);
        let (status, reply) = c.post("/api/calibration/review", json!({ "keep": false }));
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["review"]["nominal"], 8, "no capture in this test");
        let (status, _) = c.post("/api/calibration/save", json!({}));
        assert_eq!(status, 200);
        let saved = Config::load(&c.path).unwrap();
        assert!(saved.correction.enabled);
        assert!(saved.correction.saved_at.is_some());
        assert_eq!(saved.light.saturation, 1.0);
        assert_eq!(saved.light.gamma_hdr, 1.0);
        assert_eq!(saved.light.brightness, 0.75);
        assert!(c.app.state().calibration.is_none());
    }

    #[test]
    fn cancelled_calibration_changes_nothing() {
        let c = client(
            "cancel",
            &format!("[light]\nsaturation = 2.3\n{ONE_SEGMENT}"),
        );
        let before = std::fs::read_to_string(&c.path).unwrap();
        c.post("/api/calibration/start", json!({}));
        c.post("/api/calibration/cancel", json!({}));
        assert_eq!(std::fs::read_to_string(&c.path).unwrap(), before);
        assert!(c.app.state().calibration.is_none());
    }

    #[test]
    fn a_trial_shows_an_image_of_the_chosen_folder() {
        let c = client("trial", ONE_SEGMENT);
        let json = |path: &str| serde_json::from_str::<Value>(&c.get(path).1).unwrap();
        let shots = c.app.home.join("Captures d'écran");
        std::fs::create_dir(&shots).unwrap();
        std::fs::write(shots.join("100% (1).png"), "pixels").unwrap();

        // Nothing chosen yet: the home directory.
        let home = json("/api/folder");
        assert!(home["parent"].is_null());
        assert_eq!(home["folders"], json!(["Captures d'écran"]));
        c.post("/api/config", json!({ "trial": { "folder": shots } }));
        let folder = json("/api/folder");
        assert_eq!(folder["images"], json!(["100% (1).png"]));

        let image = format!("{}/100% (1).png", folder["path"].as_str().unwrap());
        assert_eq!(c.post("/api/trial", json!({ "image": image })).0, 200);
        assert_eq!(json("/api/live?editor&trial")["trial"], image);
        let path = json("/api/screen")["screen"]["image"].clone();
        assert_eq!(c.get(path.as_str().unwrap()), (200, "pixels".into()));
        assert_eq!(c.post("/api/trial/close", json!({})).0, 200);
        assert!(json("/api/screen")["screen"].is_null());

        let outside = json!({ "image": "/usr/share/x.png" });
        assert_eq!(c.post("/api/trial", outside).0, 400);
        assert_eq!(c.get("/api/folder?path=%2Fetc").0, 400);
        assert_eq!(c.get("/api/folder/image?path=%2Fetc%2Fpasswd").0, 404);

        // The calibration needs the screen for itself.
        c.post("/api/trial", json!({ "image": image }));
        c.post("/api/calibration/start", json!({}));
        assert!(c.app.state().trial.is_none());
        assert_eq!(c.post("/api/trial", json!({ "image": image })).0, 409);

        std::fs::remove_dir_all(&shots).unwrap();
        assert!(json("/api/folder")["parent"].is_null(), "back to the home");
    }

    #[test]
    fn wled_test_goes_through_the_api() {
        let (host, _) = fake_wled(json!({ "if": { "live": { "mso": true } } }));
        let c = client("wled", "");
        let (status, reply) = c.post("/api/wled/test", json!({ "host": host }));
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["main_segment_only"], true);
        assert_eq!(c.post("/api/wled/test", json!({ "host": "a/b?c" })).0, 400);
    }

    #[test]
    fn the_captured_image_is_served_while_there_is_one() {
        let c = client("image", "");
        let live = |c: &Client| serde_json::from_str::<Value>(&c.get("/api/live").1).unwrap();
        assert!(live(&c)["image"].is_null());
        assert_eq!(c.get("/api/image").0, 404);
        *c.app.frame() = crate::app::FrameSlot {
            frame: Some(layout::Frame {
                data: vec![0; 640 * 360 * 4],
                width: 640,
                height: 360,
                stride: 640 * 4,
            }),
            number: 7,
        };
        assert_eq!(live(&c)["image"], 7);
        let url = format!("{}/api/image?7", c.base);
        let mut r = c.agent.get(url).call().unwrap();
        assert_eq!(r.headers()["content-type"], "image/bmp");
        let image = r.body_mut().read_to_vec().unwrap();
        assert_eq!(image.len(), 54 + 320 * 180 * 3);
    }

    #[test]
    fn pages_and_qr_code_are_served() {
        let c = client("pages", "");
        for path in [
            "/",
            "/app.js",
            "/style.css",
            "/screen",
            "/screen.js",
            "/api/qr",
        ] {
            assert_eq!(c.get(path).0, 200, "{path}");
        }
        assert_eq!(c.get("/api/nope").0, 404);
        assert_eq!(c.get("/../Cargo.toml").0, 404);
    }
}
