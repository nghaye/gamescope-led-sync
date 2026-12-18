//! Command line. Everything else is set on the configuration page.

use {clap::Parser, std::path::PathBuf};

/// Ambient LED lighting for gamescope sessions, through a WLED controller.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    /// Config file, instead of ~/.config/steam-ambient-sync/config.toml
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Compute everything but never send anything to WLED
    #[arg(long)]
    pub dry_run: bool,

    /// Capture one image, print the colors of each segment, and exit
    #[arg(long)]
    pub once: bool,

    /// With --once, also save the captured image
    #[arg(long, value_name = "PNG", requires = "once")]
    pub dump: Option<String>,
}
