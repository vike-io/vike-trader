//! `vike-trader strategy sdk-pins` — which SDK each strategy file of THIS box pins, and which SDKs the box builds
//! (`docs/decisions/0296-a-rust-strategy-file-builds-against-a-numbered-frozen-sdk-it-may-pin.md`, verdicts 5 and 6).
//!
//! The deploy's one reader of pins (`deploy/docker/vikectl`'s `sdk_pin_report` and `retire_sdks` run the NEW build's
//! copy of this verb), so a header is read by `vike_strategy::file`'s parser and the window is
//! `vike_rust_strategy::sdk::SDK_SUPPORT_WINDOW`, with no second reader or copy of the number in the script.
//! Read-only, it dials nothing. It prints lines a shell reads with no JSON tool (decision 0260):
//!
//! ```text
//! window 3 5
//! pin 1 older strategies/trend/pinned.rs
//! pin 4 inside strategies/trend/inside.rs
//! ```
//!
//! `window LO HI` is what this box builds: its newest SDK installed under `vendor/vike-strategy-source` and the
//! `SDK_SUPPORT_WINDOW` before it, absent when none is installed. One `pin N PLACE PATH` line per `.rs` file of
//! `<project>/strategies` whose header pins an SDK, by path (from the project root), where PLACE is
//! - `older`: below the window. The builder refuses it, so the file is NOT RUNNING until `strategy migrate` moves it;
//!   the deploy names it, and keeps that snapshot for it;
//! - `inside`: an SDK the box holds, inside the window;
//! - `missing`: an SDK the box does not hold.
//!
//! Then one `pin N PLACE PATH (held by a live mount)` line per SDK a LIVE mount whose file pins none is HELD to
//! (`vike_secrets::mount_sdk`, read from the settings store: the owner's ruling of 2026-12-10, a deploy never moves a
//! live mount to a newer SDK), by line and each once, so the deploy keeps that SDK and names it below the window too.
//!
//! A file whose header does not parse pins nothing here: the builder refuses it whatever it names. Only the box's
//! OWN strategy folder is read, never a cloud user's files, so no other user's pin keeps a snapshot past the window.
//! A folder or a settings store that cannot be read fails the verb with the reader's own words: a deploy then keeps
//! every snapshot rather than retire one that a file it could not read may pin. With no project above the working
//! directory there is no folder and no SDK to read: it prints nothing, and says why on stderr.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use vike_paths::state_path::{LOCAL_USER_ID, PROJECT_STRATEGIES_DIR, user_home};
use vike_rust_strategy::sdk::{SDK_SOURCE_DIR, SDK_SUPPORT_WINDOW, installed};
use vike_secrets::mount_sdk::{MountSdkRow, read_mount_sdks};
use vike_strategy::file::scan::{StrategyFileLanguage, scan};

use crate::exit::{CliError, CommandResult};

/// The verb: the module doc's lines on stdout. `settings` is the resolved settings directory (`None`: no held row).
pub(super) fn run(project: Option<&Path>, settings: Option<&Path>) -> CommandResult<()> {
    match project {
        Some(project) => {
            let held = match settings {
                Some(dir) => read_mount_sdks(dir).map_err(|e| CliError::failed(e.to_string()))?,
                None => Vec::new(),
            };
            print!("{}", pins(project, &held)?);
        }
        None => {
            eprintln!("no project above the working directory: no strategy file and no SDK to list")
        }
    }
    Ok(())
}

/// The module doc's lines for `project`, `mounts` its held rows.
fn pins(project: &Path, mounts: &[MountSdkRow]) -> CommandResult<String> {
    let held = installed(&project.join(SDK_SOURCE_DIR)).map_err(CliError::failed)?;
    // The user's own files (row 3.2): a library file is the release's, built on its own SDKs. `LOCAL_USER_ID` is a
    // plain id, so it always has a home: the `else` is never taken.
    let Some(home) = user_home(project, LOCAL_USER_ID) else { return Ok(String::new()) };
    let files = scan(&home.join(PROJECT_STRATEGIES_DIR), None, None);
    if !files.unreadable.is_empty() {
        return Err(CliError::failed(files.unreadable.join("; ")));
    }
    let lowest = held.last().map(|newest| newest.saturating_sub(SDK_SUPPORT_WINDOW));
    let mut out = String::new();
    if let (Some(lo), Some(hi)) = (lowest, held.last()) {
        let _ = writeln!(out, "window {lo} {hi}");
    }
    let place = |n: u32| match lowest {
        Some(lo) if n < lo => "older",
        _ if held.contains(&n) => "inside",
        _ => "missing",
    };
    for file in files.files.iter().filter(|f| f.language == StrategyFileLanguage::Rust) {
        let Ok(Some(n)) = file.header.as_ref().map(|h| h.strategy.sdk) else { continue };
        let _ = writeln!(out, "pin {n} {} {PROJECT_STRATEGIES_DIR}/{}", place(n), file.path);
    }
    let held_lines: BTreeSet<String> = mounts
        .iter()
        .map(|row| {
            let (n, file) = (row.sdk, &row.strategy_file);
            format!("pin {n} {} {PROJECT_STRATEGIES_DIR}/{file} (held by a live mount)\n", place(n))
        })
        .collect();
    out.extend(held_lines);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }

    fn strategy(project: &Path, path: &str, pin: Option<u32>) {
        let pin = pin.map(|n| format!("//! sdk = {n}\n")).unwrap_or_default();
        write(
            &user_home(project, LOCAL_USER_ID)
                .expect("a plain id")
                .join(PROJECT_STRATEGIES_DIR)
                .join(path),
            &format!(
                "//! A file.\n//!\n//! ```toml\n//! [strategy]\n{pin}//! ```\npub fn build() {{}}\n"
            ),
        );
    }

    #[test]
    fn every_pin_is_placed_against_the_window_of_the_newest_installed_sdk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path();
        // SDK 2 to 5 held; a folder without its marker is no SDK.
        for n in 2..=5 {
            write(&project.join(SDK_SOURCE_DIR).join(format!("sdk-{n}/SDK")), "");
        }
        std::fs::create_dir_all(project.join(SDK_SOURCE_DIR).join("sdk-9")).expect("no marker");
        strategy(project, "trend/pinned.rs", Some(1));
        strategy(project, "trend/edge.rs", Some(5 - SDK_SUPPORT_WINDOW));
        strategy(project, "trend/inside.rs", Some(4));
        strategy(project, "trend/free.rs", None);
        strategy(project, "ahead.rs", Some(9));
        write(
            &project.join("strategies/broken.rs"),
            "//! ```toml\n//! [strategy]\n//! sdk = \"x\"\n//! ```\n",
        );
        write(&project.join("strategies/notes.txt"), "sdk = 1\n");

        let lo = 5 - SDK_SUPPORT_WINDOW;
        assert_eq!(
            pins(project, &[]).expect("read"),
            format!(
                "window {lo} 5\npin 9 missing strategies/ahead.rs\npin {lo} inside strategies/trend/edge.rs\n\
                 pin 4 inside strategies/trend/inside.rs\npin 1 older strategies/trend/pinned.rs\n"
            ),
        );
    }

    #[test]
    fn a_box_without_an_sdk_prints_no_window_and_no_files_prints_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(pins(dir.path(), &[]).expect("read"), "");
        strategy(dir.path(), "a.rs", Some(3));
        assert_eq!(pins(dir.path(), &[]).expect("read"), "pin 3 missing strategies/a.rs\n");
    }

    #[test]
    fn each_sdk_a_live_mount_is_held_to_is_a_pin_placed_against_the_window_and_listed_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path();
        for n in 2..=5 {
            write(&project.join(SDK_SOURCE_DIR).join(format!("sdk-{n}/SDK")), "");
        }
        let row = |mount: &str, file: &str, sdk| MountSdkRow {
            mount_id: mount.to_string(),
            strategy_file: file.to_string(),
            sdk,
        };
        // Two mounts of one file held to one SDK are one line.
        let held = [row("a", "trend/x.rs", 4), row("b", "trend/x.rs", 4), row("c", "old.rs", 0)];
        let lo = 5 - SDK_SUPPORT_WINDOW;
        assert_eq!(
            pins(project, &held).expect("read"),
            format!(
                "window {lo} 5\npin 0 older strategies/old.rs (held by a live mount)\n\
                 pin 4 inside strategies/trend/x.rs (held by a live mount)\n"
            ),
        );
    }
}
