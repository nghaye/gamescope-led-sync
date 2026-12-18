//! Contract of the command line. None of these starts the daemon.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_steam-ambient-sync"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn version_is_one_line() {
    let out = run(&["--version"]);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("steam-ambient-sync {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn a_named_config_file_must_exist_and_be_valid() {
    assert_eq!(
        run(&["--config", "/nonexistent.toml"]).status.code(),
        Some(2)
    );
    let path = std::env::temp_dir().join(format!("gls-cli-{}.toml", std::process::id()));
    std::fs::write(&path, "[light]\nbrightness = 3\n").unwrap();
    let out = run(&["--config", path.to_str().unwrap()]);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("light.brightness"));
}

#[test]
fn removed_options_are_refused() {
    for option in ["--setup", "--calibrate", "--preview-strip", "--top=3"] {
        assert_eq!(run(&[option]).status.code(), Some(2), "{option}");
    }
}
