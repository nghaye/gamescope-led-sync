//! State shared by the capture, the engine and the HTTP workers, and the only
//! code that writes the configuration file.

use {
    crate::{
        calibration::Calibration,
        config::{Config, ConfigError, Segment},
        layout::Frame,
        trial::Trial,
    },
    std::{
        collections::HashSet,
        fs,
        os::unix::fs::MetadataExt,
        path::{Path, PathBuf},
        sync::{
            Mutex, MutexGuard,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    },
};

/// Without news from its page, a draft is dropped after this delay.
const DRAFT_TIMEOUT: Duration = Duration::from_secs(10);
/// Same for a calibration or a trial.
const CALIBRATION_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureState {
    /// Nobody wants the capture.
    Off,
    /// No gamescope session to capture.
    Waiting,
    Running,
}

impl CaptureState {
    pub fn name(self) -> &'static str {
        match self {
            CaptureState::Off => "off",
            CaptureState::Waiting => "waiting",
            CaptureState::Running => "running",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Draft {
    pub segments: Vec<Segment>,
    /// Show the capture instead of one color per segment.
    pub live: bool,
    pub seen: Instant,
}

/// Identifies a version of the file: modification time, inode and size.
type Signature = (i64, i64, u64, u64);

pub struct State {
    pub config: Config,
    /// Changes with the config, so an open page knows when to read it again.
    pub revision: u64,
    /// Why the file on disk is not the active config.
    pub config_error: Option<String>,
    path: PathBuf,
    signature: Option<Signature>,
    pub paused: bool,
    pub capture: CaptureState,
    pub frames_per_second: f64,
    /// Whether the captured content is HDR.
    pub hdr: bool,
    pub draft: Option<Draft>,
    pub calibration: Option<Calibration>,
    pub trial: Option<Trial>,
    /// Last colors computed for the strip.
    pub colors: Vec<[u8; 3]>,
    /// Whether the daemon currently drives the strip.
    pub sending: bool,
    pub wled_error: Option<String>,
}

#[derive(Default)]
pub struct FrameSlot {
    pub frame: Option<Frame>,
    /// Incremented with every frame.
    pub number: u64,
}

pub struct App {
    state: Mutex<State>,
    frame: Mutex<FrameSlot>,
    pub sessions: Mutex<HashSet<String>>,
    /// The screenshots of a trial can only come from there.
    pub home: PathBuf,
    pub dry_run: bool,
    quit: AtomicBool,
}

/// A panic in an HTTP worker must not take the daemon down with it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn signature(path: &Path) -> Option<Signature> {
    let m = fs::metadata(path).ok()?;
    Some((m.mtime(), m.mtime_nsec(), m.ino(), m.len()))
}

impl App {
    pub fn new(path: PathBuf, dry_run: bool) -> App {
        let signature = signature(&path);
        let (config, config_error) = match signature {
            None => {
                tracing::info!("no config file yet, using the defaults");
                (Config::default(), None)
            },
            Some(_) => match Config::load(&path) {
                Ok(config) => (config, None),
                Err(e) => {
                    tracing::warn!("{} ignored, using the defaults: {e}", path.display());
                    (Config::default(), Some(e.to_string()))
                },
            },
        };
        App {
            state: Mutex::new(State {
                paused: config.capture.start_paused,
                config,
                revision: 0,
                config_error,
                path,
                signature,
                capture: CaptureState::Off,
                frames_per_second: 0.0,
                hdr: false,
                draft: None,
                calibration: None,
                trial: None,
                colors: Vec::new(),
                sending: false,
                wled_error: None,
            }),
            frame: Mutex::default(),
            sessions: Mutex::default(),
            home: std::env::home_dir().unwrap_or_default(),
            dry_run,
            quit: AtomicBool::new(false),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    pub fn frame(&self) -> MutexGuard<'_, FrameSlot> {
        lock(&self.frame)
    }

    pub fn quit(&self) {
        self.quit.store(true, Ordering::SeqCst);
    }

    pub fn quitting(&self) -> bool {
        self.quit.load(Ordering::SeqCst) || crate::capture::interrupted()
    }
}

impl State {
    /// Whether someone needs the image: the strip, a live draft, a trial, or
    /// the calibration, which measures the screen.
    pub fn capture_wanted(&self) -> bool {
        !self.paused
            || self.calibration.is_some()
            || self.trial.is_some()
            || self.draft.as_ref().is_some_and(|d| d.live)
    }

    /// Pick up a hand edit of the file.
    pub fn reload(&mut self) {
        let now = signature(&self.path);
        if now == self.signature {
            return;
        }
        self.signature = now;
        self.revision += 1;
        if now.is_none() {
            return; // deleted: keep going with the current config
        }
        match Config::load(&self.path) {
            Ok(config) => {
                tracing::info!("config file reloaded");
                self.config = config;
                self.config_error = None;
            },
            Err(e) => {
                tracing::warn!("config file ignored: {e}");
                self.config_error = Some(e.to_string());
            },
        }
    }

    /// Validate, write and activate a new config.
    pub fn save(&mut self, config: Config) -> Result<(), ConfigError> {
        config.validate()?;
        if self.config_error.is_some() && self.path.exists() {
            let backup = self.path.with_extension("toml.bak");
            fs::rename(&self.path, &backup).map_err(|source| ConfigError::Io {
                path: backup.clone(),
                source,
            })?;
            tracing::info!("rejected config file kept as {}", backup.display());
        }
        config.write(&self.path)?;
        self.signature = signature(&self.path);
        self.revision += 1;
        self.config = config;
        self.config_error = None;
        Ok(())
    }

    /// Drop the draft, the calibration and the trial of pages that went away.
    pub fn expire(&mut self, now: Instant) {
        let gone = |seen: Instant, timeout| now.saturating_duration_since(seen) > timeout;
        if self
            .draft
            .as_ref()
            .is_some_and(|d| gone(d.seen, DRAFT_TIMEOUT))
        {
            tracing::info!("layout editor gone, draft dropped");
            self.draft = None;
        }
        if self
            .calibration
            .as_ref()
            .is_some_and(|c| gone(c.seen, CALIBRATION_TIMEOUT))
        {
            tracing::info!("calibration page gone, calibration cancelled");
            self.calibration = None;
        }
        if self
            .trial
            .as_ref()
            .is_some_and(|t| gone(t.seen, CALIBRATION_TIMEOUT))
        {
            tracing::info!("configuration page gone, trial closed");
            self.trial = None;
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An app on a config file of its own.
    pub fn app(tag: &str, text: Option<&str>) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("gls-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        if let Some(text) = text {
            fs::write(&path, text).unwrap();
        }
        let mut app = App::new(path.clone(), true);
        app.home = dir;
        (app, path)
    }

    #[test]
    fn hand_edits_are_picked_up_and_bad_ones_keep_the_config() {
        let (app, path) = app("reload", Some("[light]\nbrightness = 0.5\n"));
        let mut s = app.state();
        fs::write(&path, "[light]\nbrightness = 0.25\n").unwrap();
        s.reload();
        assert_eq!(s.config.light.brightness, 0.25);
        fs::write(&path, "[light]\nbrightness = 7\n").unwrap();
        s.reload();
        assert_eq!(s.config.light.brightness, 0.25);
        assert!(s.config_error.as_ref().unwrap().contains("brightness"));
        fs::remove_file(&path).unwrap();
        s.reload();
        assert_eq!(s.config.light.brightness, 0.25);
    }

    #[test]
    fn an_old_file_does_not_stop_the_daemon_and_is_kept_aside() {
        let old = "[layout]\ntop = 84\n";
        let (app, path) = app("old", Some(old));
        let mut s = app.state();
        assert_eq!(s.config, Config::default());
        assert!(s.config_error.as_ref().unwrap().contains("before 1.0"));
        let mut config = s.config.clone();
        config.light.gamma = 1.5;
        s.save(config.clone()).unwrap();
        assert!(s.config_error.is_none());
        assert_eq!(Config::load(&path).unwrap(), config);
        assert_eq!(
            fs::read_to_string(path.with_extension("toml.bak")).unwrap(),
            old
        );
    }

    #[test]
    fn an_invalid_config_is_never_written() {
        let (app, path) = app("invalid", None);
        let mut s = app.state();
        let mut config = s.config.clone();
        config.light.gamma = 99.0;
        assert!(s.save(config).is_err());
        assert!(!path.exists());
        assert_eq!(s.config, Config::default());
    }

    #[test]
    fn abandoned_pages_give_the_strip_back() {
        let (app, _) = app("expire", Some("[capture]\nstart_paused = true\n"));
        let mut s = app.state();
        assert!(!s.capture_wanted());
        let now = Instant::now();
        s.draft = Some(Draft {
            segments: vec![],
            live: true,
            seen: now,
        });
        s.calibration = Some(Calibration::new());
        s.trial = Some(Trial {
            image: String::new(),
            seen: now,
        });
        assert!(s.capture_wanted());
        s.expire(now + Duration::from_secs(9));
        assert!(s.draft.is_some());
        s.expire(now + Duration::from_secs(11));
        assert!(s.draft.is_none() && s.calibration.is_some());
        s.expire(now + Duration::from_secs(32));
        assert!(s.calibration.is_none() && s.trial.is_none());
        assert!(!s.capture_wanted());
    }
}
