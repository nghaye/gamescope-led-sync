//! The configuration file: schema, defaults, bounds, lookup and atomic write
//! (SPEC §2).

use {
    crate::{color::Correction, layout},
    serde::{Deserialize, Serialize},
    std::{
        fs,
        io::{self, Write},
        os::unix::fs::OpenOptionsExt,
        path::{Path, PathBuf},
    },
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub wled: Wled,
    pub light: Light,
    pub capture: Capture,
    pub web: Web,
    pub correction: Correction,
    pub trial: Trial,
    #[serde(rename = "segment")]
    pub segments: Vec<Segment>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Wled {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub port: u16,
    pub timeout_s: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Trial {
    /// Where the page looks for screenshots. Checked when it is opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

/// Adjustments to taste. They apply to every segment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Light {
    pub brightness: f64,
    pub saturation: f64,
    /// Exponent: above 1 darkens the midtones.
    pub gamma: f64,
    /// Used instead of the two above while the content is HDR.
    pub saturation_hdr: f64,
    pub gamma_hdr: f64,
    /// 0 follows the screen at once; higher is slower.
    pub smoothness: f64,
    /// How far a color spreads to each side along the strip, in LEDs.
    pub diffusion: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Capture {
    pub start_paused: bool,
    pub fps: f64,
    pub sample_height: u32,
    pub idle: Idle,
    pub node_name: String,
}

/// What the strip does while no gamescope session is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Idle {
    Preset,
    KeepLast,
    Black,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Web {
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub name: String,
    /// A disabled segment keeps its LEDs, but they stay off.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub first_led: usize,
    pub leds: usize,
    /// Position of the first LED: (0, 0) bottom left, (1, 1) top right.
    pub start: [f64; 2],
    pub direction: Direction,
    /// Percent of the screen height, whatever the direction.
    #[serde(default = "default_thickness")]
    pub thickness: f64,
    /// Percent of the distance between the start point and the screen limit.
    #[serde(default = "default_length")]
    pub length: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

fn default_enabled() -> bool {
    true
}

fn default_thickness() -> f64 {
    8.0
}

fn default_length() -> f64 {
    100.0
}

impl Default for Wled {
    fn default() -> Self {
        Wled {
            host: None,
            port: 21324,
            timeout_s: 2,
        }
    }
}

impl Default for Light {
    fn default() -> Self {
        Light {
            brightness: 1.0,
            saturation: 1.0,
            gamma: 1.0,
            saturation_hdr: 1.0,
            gamma_hdr: 1.0,
            smoothness: 0.5,
            diffusion: 0.0,
        }
    }
}

impl Default for Capture {
    fn default() -> Self {
        Capture {
            start_paused: false,
            fps: 30.0,
            sample_height: 240,
            idle: Idle::Preset,
            node_name: "gamescope".into(),
        }
    }
}

impl Default for Web {
    fn default() -> Self {
        Web {
            port: 8787,
            password_hash: None,
        }
    }
}

/// Messages are shown as they are on the configuration page.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot access {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("{0}")]
    Invalid(String),
}

fn check(ok: bool, message: impl FnOnce() -> String) -> Result<(), ConfigError> {
    if ok {
        Ok(())
    } else {
        Err(ConfigError::Invalid(message()))
    }
}

fn check_range(name: &str, value: f64, min: f64, max: f64) -> Result<(), ConfigError> {
    // NaN fails both comparisons, so it is rejected too.
    check(value >= min && value <= max, || {
        format!("{name} must be between {min} and {max}, got {value}")
    })
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let config: Config = toml::from_str(text).map_err(|e| {
            let old = text
                .parse::<toml::Table>()
                .is_ok_and(|t| t.contains_key("layout"));
            ConfigError::Invalid(if old {
                "it was written for a version before 1.0. Describe the strip again in Layout."
                    .into()
            } else {
                e.to_string()
            })
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text = fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.into(),
            source,
        })?;
        Config::parse(&text)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if let Some(host) = &self.wled.host {
            check(
                !host.is_empty()
                    && host
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c)),
                || format!("wled.host must be a host name or an IP address, got “{host}”"),
            )?;
        }
        check(self.wled.port > 0, || "wled.port must not be 0".into())?;
        // 255 means "forever" to WLED: the strip would never be given back.
        check_range("wled.timeout_s", self.wled.timeout_s.into(), 1.0, 254.0)?;
        check_range("light.brightness", self.light.brightness, 0.0, 1.0)?;
        check_range("light.saturation", self.light.saturation, 0.0, 4.0)?;
        check_range("light.gamma", self.light.gamma, 0.2, 4.0)?;
        check_range("light.saturation_hdr", self.light.saturation_hdr, 0.0, 4.0)?;
        check_range("light.gamma_hdr", self.light.gamma_hdr, 0.2, 4.0)?;
        check_range("light.smoothness", self.light.smoothness, 0.0, 0.95)?;
        check_range("light.diffusion", self.light.diffusion, 0.0, 10.0)?;
        check_range("capture.fps", self.capture.fps, 1.0, 120.0)?;
        check_range(
            "capture.sample_height",
            self.capture.sample_height.into(),
            60.0,
            1080.0,
        )?;
        check(!self.capture.node_name.is_empty(), || {
            "capture.node_name must not be empty".into()
        })?;
        check(self.web.port > 0, || "web.port must not be 0".into())?;
        for value in self.correction.matrix.iter().flatten() {
            check_range("correction.matrix", *value, -4.0, 4.0)?;
        }
        for value in self.correction.gamma {
            check_range("correction.gamma", value, 0.2, 5.0)?;
        }
        layout::validate(&self.segments).map_err(ConfigError::Invalid)
    }

    /// Replace the file atomically. It may hold a password hash, hence 0600.
    pub fn write(&self, path: &Path) -> Result<(), ConfigError> {
        let io_error = |source| ConfigError::Io {
            path: path.into(),
            source,
        };
        let body = toml::to_string_pretty(self).map_err(|e| ConfigError::Invalid(e.to_string()))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(io_error)?;
        }
        let tmp = path.with_extension("toml.tmp");
        let _ = fs::remove_file(&tmp);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(io_error)?;
        file.write_all(HEADER.as_bytes())
            .and_then(|()| file.write_all(body.as_bytes()))
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&tmp, path))
            .map_err(io_error)
    }
}

const HEADER: &str = "\
# steam-ambient-sync. Edits are applied live, but comments are lost when the
# configuration page saves. Every key is documented in config.toml.example.

";

/// `$XDG_CONFIG_HOME/steam-ambient-sync/config.toml`, `~/.config` by default.
pub fn default_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("steam-ambient-sync/config.toml")
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn segment(name: &str, first_led: usize, leds: usize) -> Segment {
        Segment {
            name: name.into(),
            enabled: true,
            first_led,
            leds,
            start: [0.0, 0.0],
            direction: Direction::Right,
            thickness: 8.0,
            length: 100.0,
        }
    }

    fn error(text: &str) -> String {
        Config::parse(text).unwrap_err().to_string()
    }

    #[test]
    fn empty_file_is_the_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(error("[light]\nbrigthness = 1.0\n").contains("brigthness"));
        // A 0.x file must not be half understood.
        assert!(error("[layout]\ntop = 84\n").contains("before 1.0"));
    }

    #[test]
    fn bounds_name_the_key() {
        for (text, key) in [
            ("[wled]\nhost = \"\"", "wled.host"),
            ("[wled]\nhost = \"a/b\"", "wled.host"),
            ("[wled]\ntimeout_s = 255", "wled.timeout_s"),
            ("[light]\nbrightness = 1.1", "light.brightness"),
            ("[light]\nsmoothness = 1.0", "light.smoothness"),
            ("[light]\ngamma = nan", "light.gamma"),
            ("[light]\ndiffusion = 11", "light.diffusion"),
            ("[light]\nsaturation_hdr = 5", "light.saturation_hdr"),
            ("[light]\ngamma_hdr = 0", "light.gamma_hdr"),
            ("[capture]\nfps = 0", "capture.fps"),
            ("[capture]\nsample_height = 10", "capture.sample_height"),
            ("[correction]\ngamma = [1, 1, 9]", "correction.gamma"),
        ] {
            assert!(error(text).contains(key), "{text}: {}", error(text));
        }
    }

    #[test]
    fn optional_segment_keys_have_defaults() {
        let config = Config::parse(
            "[[segment]]\nname = \"a\"\nfirst_led = 0\nleds = 3\nstart = [0, 0]\ndirection = \"up\"\n",
        )
        .unwrap();
        assert!(config.segments[0].enabled);
        assert_eq!(config.segments[0].thickness, 8.0);
        assert_eq!(config.segments[0].length, 100.0);
    }

    #[test]
    fn written_file_reads_back_identical_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gls-config-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = Config::default();
        config.wled.host = Some("wled.local".into());
        config.web.password_hash = Some("$argon2id$x".into());
        config.light.brightness = 0.8;
        config.capture.idle = Idle::KeepLast;
        config.segments = vec![segment("Left “speaker”", 0, 3), segment("b", 3, 4)];
        config.write(&path).unwrap();
        config.write(&path).unwrap(); // over an existing file
        assert_eq!(Config::load(&path).unwrap(), config);
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shipped_example_is_valid() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/config.toml.example");
        let config = Config::load(&path).unwrap();
        assert!(!config.segments.is_empty());
    }
}
