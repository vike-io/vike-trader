//! **The log file, over the shipped binary** (decision 0306, verdict 8): a run in a project writes
//! `vike-trader.<date>` under `<project>/settings/state/logs`, with the run's identity and its masked
//! command line; stdout and stderr are byte-identical to a run with no project, even under
//! `RUST_LOG=trace` (the console stays off); and a settings directory that is not on disk gets no
//! file and no directory.

use std::path::Path;
use std::process::{Command, Output, Stdio};

use crate::support::settings_project;

const BIN: &str = env!("CARGO_BIN_EXE_vike-trader");

/// Run the binary in `cwd` with `settings` as THE settings directory, an otherwise empty
/// environment and `RUST_LOG=trace`, which must reach no stream.
fn run(cwd: &Path, settings: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(crate::coverage_env::profile())
        .env("VIKE_SETTINGS_DIR", settings)
        .env("RUST_LOG", "trace")
        .stdin(Stdio::null())
        .output()
        .expect("the vike-trader binary must run")
}

/// The run's log files under `logs` (the slot locks are dotfiles and are not logs).
fn log_files(logs: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(logs) else { return Vec::new() };
    let mut files: Vec<(String, String)> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .map(|name| {
            let text = std::fs::read_to_string(logs.join(&name)).unwrap_or_default();
            (name, text)
        })
        .collect();
    files.sort();
    files
}

#[test]
fn a_run_in_a_project_writes_its_log_and_leaves_both_streams_alone() {
    let (root, settings) = settings_project("vike-trader-log-file-");
    let bare = tempfile::Builder::new().prefix("vike-trader-log-bare-").tempdir().expect("tempdir");
    let missing = bare.path().join("settings");

    let logged = run(root.path(), &settings, &["completions", "bash"]);
    let quiet = run(bare.path(), &missing, &["completions", "bash"]);
    assert!(logged.status.success(), "{}", String::from_utf8_lossy(&logged.stderr));
    assert!(!logged.stdout.is_empty(), "the verb answered nothing");
    assert_eq!(logged.stdout, quiet.stdout, "the log file changed stdout");
    assert_eq!(logged.stderr, quiet.stderr, "the log file (or RUST_LOG) reached stderr");

    let files = log_files(&settings.join("state").join("logs"));
    assert_eq!(files.len(), 1, "one run, one file: {files:?}");
    let (name, text) = &files[0];
    let date = name.strip_prefix("vike-trader.").unwrap_or_else(|| panic!("named {name}"));
    assert!(
        date.len() == 10 && date.as_bytes()[4] == b'-',
        "`vike-trader.<YYYY-MM-DD>`, not {name}"
    );
    assert!(text.contains("vike-trader "), "the identity line: {text}");
    assert!(text.contains("completions bash"), "the command line: {text}");

    assert!(!missing.exists(), "a settings directory not on disk must not be created");
    let left: Vec<_> = std::fs::read_dir(bare.path()).expect("bare dir").flatten().collect();
    assert!(left.is_empty(), "a run with no project wrote {left:?}");
}

/// A value typed onto argv by mistake reaches the file masked, and the refusal still quotes nothing.
#[test]
fn the_log_masks_a_value_typed_on_the_command_line() {
    let (root, settings) = settings_project("vike-trader-log-mask-");
    let out = run(root.path(), &settings, &["config", "set", "config.bot_token", "hunter2"]);
    assert!(!out.status.success(), "a credential-shaped key is refused");

    let text: String =
        log_files(&settings.join("state").join("logs")).into_iter().map(|(_, t)| t).collect();
    assert!(text.contains("config set config.bot_token <redacted>"), "{text}");
    assert!(!text.contains("hunter2"), "⚠ a VALUE reached the log file: {text}");
}
