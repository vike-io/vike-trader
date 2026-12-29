//! **`vike-desktop --cloud-tunnel …` IS the cloud tunnel**: the built binary, run with
//! `vike_client::attach::cloud_tunnel::CLOUD_TUNNEL_MODE` first, answers with `vike_cloud_tunnel::run`'s
//! words and exits before the settings, the log and the window. The compile fence is `src/main.rs`
//! calling that entry through `cloud_tunnel_mode_args`; this holds that the dispatch is reached on the
//! binary as built (decision 0320's amendment of 2026-12-27: no separate tunnel program).
//!
//! It also holds that the mode opens no window: the child's environment is cleared, so it has no
//! display to open one on, and the tunnel still ends as the tunnel does.

use std::process::{Command, Output};

use vike_client::attach::cloud_tunnel::CLOUD_TUNNEL_MODE;

/// Run the built binary in the cloud tunnel's mode with `words`, with no environment but an empty project.
fn run(words: &[&str]) -> (tempfile::TempDir, Output) {
    let scratch = tempfile::tempdir().expect("tempdir");
    let output = Command::new(env!("CARGO_BIN_EXE_vike-desktop"))
        .arg(CLOUD_TUNNEL_MODE)
        .args(words)
        .env_clear()
        // A coverage run's profile path, else an instrumented child writes its profile in its cwd.
        .envs(std::env::var_os("LLVM_PROFILE_FILE").map(|path| ("LLVM_PROFILE_FILE", path)))
        .env("VIKE_SETTINGS_DIR", scratch.path().join("settings"))
        .current_dir(scratch.path())
        .output()
        .unwrap_or_else(|e| panic!("run vike-desktop {CLOUD_TUNNEL_MODE} {words:?}: {e}"));
    (scratch, output)
}

/// A tunnel whose record is gone ends at once with 0, the tunnel's own "nothing to carry" exit.
#[test]
fn the_cloud_tunnel_mode_runs_the_tunnel_and_ends_with_its_record() {
    let scratch = tempfile::tempdir().expect("tempdir");
    let record = scratch.path().join("none.json").display().to_string();
    let (_project, output) = run(&[
        "tunnel",
        "https://door.example.org",
        "--port",
        "0",
        "--datahub-port",
        "17878",
        "--backtesthub-port",
        "17880",
        "--record",
        &record,
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

/// A door the tunnel refuses is the tunnel's command-line refusal (2), worded by the tunnel, not the desktop.
#[test]
fn the_cloud_tunnel_mode_answers_in_the_tunnels_words() {
    let (_project, output) = run(&["check", "http://203.0.113.9:7879"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.starts_with("vike-cloud-tunnel: "), "the tunnel's refusal: {stderr}");
}
