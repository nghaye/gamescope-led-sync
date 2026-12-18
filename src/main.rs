//! Ambient LED lighting for gamescope sessions. See SPEC.md for the overview.

mod app;
mod bars;
mod calibration;
mod capture;
mod cli;
mod color;
mod config;
mod engine;
mod hdr;
mod http;
mod layout;
mod output;
mod trial;
mod wled;

use {
    crate::{app::App, config::Config},
    clap::Parser,
    std::{process::ExitCode, sync::Arc, thread},
};

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_writer(std::io::stderr)
        .init();

    // A file named on the command line must be there and valid.
    if let Some(path) = &cli.config
        && let Err(e) = Config::load(path)
    {
        eprintln!("error: {}: {e}", path.display());
        return ExitCode::from(2);
    }
    let path = cli.config.unwrap_or_else(config::default_path);
    tracing::info!("config file: {}", path.display());
    let app = Arc::new(App::new(path, cli.dry_run));

    capture::install_signal_handler();
    pipewire::init();
    if cli.once {
        return once(&app, cli.dump.as_deref());
    }

    let engine = thread::spawn({
        let app = app.clone();
        move || {
            // Without the engine the daemon is useless: stop, cleanly, and let
            // systemd restart it.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine::run(&app)));
            app.quit();
        }
    });
    http::spawn(&app);
    hdr::spawn(&app);
    capture::run(&app);
    let interrupted = capture::interrupted();
    let _ = engine.join();
    if interrupted {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn once(app: &Arc<App>, dump: Option<&str>) -> ExitCode {
    let frame = match capture::once(app) {
        Ok(frame) => frame,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        },
    };
    let config = app.state().config.clone();
    println!("image {}x{}", frame.width, frame.height);
    for segment in &config.segments {
        let cells = layout::cells(segment, frame.aspect());
        let color = |cell| {
            color::grade(
                frame.mean(cell, 1),
                &config.light,
                false,
                &config.correction,
            )
        };
        println!(
            "{}: first LED {:?}, last LED {:?}",
            segment.name,
            color(&cells[0]),
            color(&cells[cells.len() - 1]),
        );
    }
    if let Some(path) = dump {
        let rgb: Vec<u8> = (0..frame.height)
            .flat_map(|y| (0..frame.width).map(move |x| (x, y)))
            .flat_map(|(x, y)| color::to_u8(frame.pixel(x, y)))
            .collect();
        if let Err(e) = output::write_png(path, frame.width, frame.height, &rgb) {
            eprintln!("error: cannot write {path}: {e}");
            return ExitCode::FAILURE;
        }
        println!("image saved to {path}");
    }
    ExitCode::SUCCESS
}
