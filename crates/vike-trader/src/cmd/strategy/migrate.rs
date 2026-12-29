//! `vike-trader strategy migrate FILE [--to N] [--dry-run] [--confirm-live]` — move a strategy file on THIS machine to a newer SDK
//! through the backtesthub's migrate, and write the result here. User-run and opt-in, it MAY rewrite the file
//! (`docs/decisions/0296-a-rust-strategy-file-builds-against-a-numbered-frozen-sdk-it-may-pin.md`, verdict 4, which
//! superseded the rulings that the tooling only hints; the `.rhai` half is the owner's word of 2026-11-19).
//!
//! **A thin call** (0296's amendment of 2026-12-10): the walk itself (step 0's carried rules, one SDK at a time,
//! each step built before it is kept, the Rhai renames) is the server's, `crates/vike-backtesthub/src/strategy_migrate.rs`'s
//! module doc, run on the box that holds the SDKs and the WHOLE rename history, the one the Studio's Migrate and MCP's
//! `migrate_strategy_file` ask too. This verb only:
//!
//! 1. **Refuses before anything is dialled** a file that is neither `.rs` nor `.rhai`, and, unless `--dry-run`, a file
//!    the strategy-file write check refuses ([`live_save_verdict`]: the library, or a file a LIVE mount trades without
//!    `--confirm-live`).
//! 2. **Sends the file's text** to the backtesthub at `--addr` → `config.backtest_addr` → the default
//!    (`Request::MigrateStrategyFile`, a Write dial: it builds each step), and prints what each step did.
//! 3. **Writes the text the walk reached**, after a numbered backup of the original ([`keep_backup`]), or with
//!    `--dry-run` prints the diff and writes nothing. A walk that stopped early still writes what built, and exits
//!    on the failed rung. ⚠ The file is read AGAIN first: a save made while the server was building (Studio's, an
//!    editor's) is refused in words and nothing is written, since writing would lose it and the backup would hold
//!    the older text.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::WireMigratedStrategyFile;
use vike_hub_protocol::auth::Scope;
use vike_strategy::file::scan::language_of;

use super::Context;
use crate::exit::{CliError, CommandResult};

/// `migrate`'s command line.
#[derive(clap::Args, Debug)]
pub(crate) struct MigrateCommand {
    #[arg(value_name = "FILE", help = "The Rust strategy file to move, a path on this machine")]
    pub(super) file: PathBuf,
    #[arg(
        long,
        value_name = "N",
        help = "The SDK to move it to. Absent: the newest the backtesthub's box holds"
    )]
    pub(super) to: Option<u32>,
    #[arg(long, help = "Print the diff of what would be written, and write nothing")]
    pub(super) dry_run: bool,
    #[arg(
        long,
        help = "Rewrite a file a LIVE strategy trades: its mount runs the new text from its next start. \
                Without it such a file is refused, nothing written"
    )]
    pub(super) confirm_live: bool,
    #[arg(
        long,
        value_name = "HOST:PORT",
        help = "The backtesthub that moves and builds it. Absent: config.backtest_addr, then the \
                default address"
    )]
    pub(super) addr: Option<String>,
}

/// The verb: the module doc's steps.
pub(super) fn run(cmd: &MigrateCommand, ctx: &Context<'_>) -> CommandResult<()> {
    let file = cmd.file.as_path();
    let name = file.display().to_string();
    if language_of(file).is_none() {
        return Err(CliError::usage(format!(
            "{name} is not a strategy file: migrate moves a Rust (`.rs`) or Rhai (`.rhai`) one"
        )));
    }
    let original = std::fs::read_to_string(file)
        .map_err(|e| CliError::failed(format!("cannot read {name}: {e}")))?;
    if !cmd.dry_run {
        live_save_verdict(file, ctx.project_root, ctx.settings_dir, cmd.confirm_live)?;
    }
    let addr = vike_client::resolved::backtesthub_dial_address(
        cmd.addr.as_deref(),
        ctx.configured_address,
    );
    // `Scope::Write`: the walk hands source to a compiler at each step, a Control verb.
    let dial = vike_client::resolved::hub_dial(&addr, ctx.hub_proxy);
    let mut client = BacktesthubClient::dial(&dial, ctx.keys, Scope::Write)?;
    let migrated = client
        .migrate_strategy_file(&built_as(file), &original, cmd.to)
        .map_err(|e| CliError::refused(e.to_string()))?;
    for line in &migrated.log {
        println!("{line}");
    }
    let key = vike_hub_protocol::conn::hub_key(vike_errors::Producer::Backtesthub, &dial.target);
    finish(key, file, &original, &migrated, cmd.dry_run)
}

/// **The strategy-file write check, before a walk that may rewrite `file`** (the owner's rulings of 2026-12-10;
/// `vike_backtesthub_client::strategy_save`'s table): a file of the strategy LIBRARY (`vendor/vike-strategies`) is
/// never rewritten, whoever runs this; a file of `project`'s strategies folder a LIVE mount trades (read from the
/// store in `settings`, else `project`'s own) is rewritten only with `--confirm-live` (a person at the box's own CLI may
/// confirm). Any other file, or no project, is no mount's.
fn live_save_verdict(
    file: &Path,
    project: Option<&Path>,
    settings: Option<&Path>,
    confirm_live: bool,
) -> CommandResult<()> {
    // The confirm refusal's own words name `--confirm-live`.
    let refused =
        |refusal: vike_backtesthub_client::strategy_save::RefusalBacktesthubStrategySave| {
            CliError::refused(refusal.rendered())
        };
    let Ok(real) = file.canonicalize() else { return Ok(()) };
    let library =
        project.and_then(|p| vike_paths::state_path::library_strategies_dir(p).canonicalize().ok());
    let spelled = real.to_string_lossy().replace('\\', "/");
    let in_library = library.is_some_and(|library| real.starts_with(library))
        || spelled.contains(&format!("/{}/", vike_paths::state_path::SHIPPED_STRATEGIES_DIR));
    if in_library {
        let shown = file.display().to_string();
        return vike_backtesthub_client::strategy_save::live_save_verdict(
            &shown,
            true,
            Ok(Vec::new()),
            true,
            confirm_live,
        )
        .map_err(refused);
    }
    let Some(project) = project else { return Ok(()) };
    let Some(strategies) =
        vike_paths::state_path::user_home(project, vike_paths::state_path::LOCAL_USER_ID)
            .map(|home| home.join(vike_paths::state_path::PROJECT_STRATEGIES_DIR))
    else {
        return Ok(());
    };
    let Ok(root) = strategies.canonicalize() else { return Ok(()) };
    let Ok(relative) = real.strip_prefix(&root) else { return Ok(()) };
    let relative: Vec<String> =
        relative.iter().map(|part| part.to_string_lossy().into_owned()).collect();
    let relative = relative.join("/");
    let settings = settings.map_or_else(
        || project.join(vike_paths::state_path::PROJECT_SETTINGS_DIR),
        Path::to_path_buf,
    );
    let traded = vike_secrets::live_strategy::live_mounts_trading(&settings, &real);
    vike_backtesthub_client::strategy_save::live_save_verdict(
        &relative,
        false,
        traded,
        true,
        confirm_live,
    )
    .map_err(refused)
}

/// The name the server is handed: it takes a path only for its extension and its shape (the build is named by the
/// text), so the file's own name serves wherever it lives.
fn built_as(file: &Path) -> String {
    file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Step 3 of the module doc: the diff, then (unless `dry_run`) the backup and the write; then the failed rung when
/// the walk stopped early, its note in the words of the backtesthub's catalog `key` picks.
fn finish(
    key: vike_errors::HubKey,
    file: &Path,
    original: &str,
    migrated: &WireMigratedStrategyFile,
    dry_run: bool,
) -> CommandResult<()> {
    let name = file.display().to_string();
    // The note in the screens' words (protocol 10 carries its id): `SDK 7`, as the server said it before.
    let reached = vike_backtesthub_client::document::worded(&migrated.reached, &|note| {
        Some(vike_errors_table::words_of(key, note))
    });
    if migrated.text == original && migrated.stopped.is_none() {
        println!("{name}: nothing to change for {reached}");
    }
    if migrated.text != original {
        print!("--- {name}\n+++ {name} ({reached})\n{}", migrated.diff);
        if dry_run {
            println!("--dry-run: nothing written ({name} would move to {reached})");
        } else {
            // The walk took several remote builds: a save made meanwhile (Studio's, an editor's) would be
            // overwritten here and kept nowhere, the backup holding the older text. So the file must still be
            // what was read. shortcut: a save landing between this read and the rename below still loses; a lock
            // the editors honour would close it.
            let now = std::fs::read_to_string(file)
                .map_err(|e| CliError::failed(format!("cannot read {name} again: {e}")))?;
            if now != original {
                return Err(CliError::refused(format!(
                    "{name} changed while migrating; nothing was written. Run migrate again on the \
                     file as it is now."
                )));
            }
            let backup = keep_backup(file, original)?;
            vike_utility::atomic_file::write_atomic(file, migrated.text.as_bytes()).map_err(
                |e| {
                    CliError::failed(format!(
                        "writing {name}: {e} (the original is kept at {})",
                        backup.display()
                    ))
                },
            )?;
            println!("{name}: moved to {reached} (the original is kept at {})", backup.display());
        }
    }
    match &migrated.stopped {
        Some(why) => Err(CliError::failed(why.clone())),
        None => Ok(()),
    }
}

/// Keep `text` (the file as it was) beside `file` as `FILE.bak.K`, K the first number free. Created with
/// `create_new`, so a backup is NEVER overwritten, by a second run or by another process racing this one. No scan
/// loads it: `vike_strategy::file::scan`'s `language_of` reads `.rs` and `.rhai`.
fn keep_backup(file: &Path, text: &str) -> CommandResult<PathBuf> {
    for number in 1u32.. {
        let mut name = file.as_os_str().to_owned();
        name.push(format!(".bak.{number}"));
        let path = PathBuf::from(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut backup) => {
                backup.write_all(text.as_bytes()).and_then(|()| backup.sync_all()).map_err(
                    |e| CliError::failed(format!("writing the backup {}: {e}", path.display())),
                )?;
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => {
                return Err(CliError::failed(format!(
                    "creating the backup {}: {e}",
                    path.display()
                )));
            }
        }
    }
    Err(CliError::failed(format!("no backup name is free beside {}", file.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file pinned to SDK `sdk` that reaches `vike_indicators::OldMean`.
    fn file_on(sdk: u32) -> String {
        format!(
            "//! A strategy.\n//!\n//! ```toml\n//! [strategy]\n//! sdk = {sdk}\n//! ```\n\nuse vike_indicators::OldMean;\n"
        )
    }

    /// The server's answer moving [`file_on`] `from` to `to`, renaming `OldMean`.
    fn moved(from: u32, to: u32) -> WireMigratedStrategyFile {
        WireMigratedStrategyFile {
            text: file_on(to).replace("OldMean", "NewMean"),
            // The server's note for SDK `to` is in the screens' table; a carrier of its words prints the same.
            reached: vike_backtesthub_client::refusals::RefusalBacktesthubLegacy::carry(&format!(
                "SDK {to}"
            )),
            diff: format!("@@ line 5 @@\n-//! sdk = {from}\n+//! sdk = {to}\n"),
            log: Vec::new(),
            stopped: None,
        }
    }

    #[test]
    fn a_dry_run_writes_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("s.rs");
        std::fs::write(&file, file_on(3)).expect("plant");
        finish(vike_errors::HubKey::LOCAL, &file, &file_on(3), &moved(3, 4), true)
            .expect("finished");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), file_on(3));
        let names: Vec<_> = std::fs::read_dir(dir.path()).expect("list").flatten().collect();
        assert_eq!(names.len(), 1, "no backup, no temporary file: {names:?}");
    }

    #[test]
    fn a_second_run_never_overwrites_a_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("s.rs");
        std::fs::write(&file, file_on(3)).expect("plant");
        finish(vike_errors::HubKey::LOCAL, &file, &file_on(3), &moved(3, 4), false)
            .expect("finished");
        let second = file_on(4).replace("OldMean", "NewMean");
        finish(vike_errors::HubKey::LOCAL, &file, &second, &moved(4, 5), false).expect("finished");
        let backup = |n: u32| std::fs::read_to_string(dir.path().join(format!("s.rs.bak.{n}")));
        assert_eq!(backup(1).expect("first backup"), file_on(3), "the first run's original");
        assert_eq!(backup(2).expect("second backup"), second, "beside the first and not over it");
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            file_on(5).replace("OldMean", "NewMean")
        );
        // A backup made by hand under the next free name is skipped, never replaced.
        std::fs::write(dir.path().join("s.rs.bak.3"), "mine").expect("plant");
        assert_eq!(keep_backup(&file, "x").expect("kept"), dir.path().join("s.rs.bak.4"));
        assert_eq!(backup(3).expect("kept"), "mine");
    }

    /// **A save made while the server was building is never lost**: the file no longer holds what was read, so
    /// nothing is written and no backup is made; the save stands.
    #[test]
    fn a_file_changed_during_the_walk_is_refused_and_keeps_the_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("s.rs");
        let saved = format!("{}// saved from Studio during the build\n", file_on(3));
        std::fs::write(&file, &saved).expect("plant");
        let refused = finish(vike_errors::HubKey::LOCAL, &file, &file_on(3), &moved(3, 4), false)
            .expect_err("refused");
        assert_eq!(refused.exit, crate::exit::Exit::Refused);
        assert!(refused.message.contains("changed while migrating; nothing was written"));
        assert_eq!(std::fs::read_to_string(&file).expect("read"), saved, "the save stands");
        assert!(!dir.path().join("s.rs.bak.1").exists(), "no backup of the stale text");
    }

    /// **A walk that stopped early writes what built and exits on the failed rung.**
    #[test]
    fn a_walk_that_stopped_early_writes_what_built_and_fails() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("s.rs");
        std::fs::write(&file, file_on(3)).expect("plant");
        let stopped = WireMigratedStrategyFile {
            stopped: Some("the step to SDK 5 does not build".to_string()),
            ..moved(3, 4)
        };
        let failed = finish(vike_errors::HubKey::LOCAL, &file, &file_on(3), &stopped, false)
            .expect_err("the failed rung");
        assert_eq!(failed.exit, crate::exit::Exit::Failed);
        assert_eq!(std::fs::read_to_string(&file).expect("read"), moved(3, 4).text, "SDK 4 kept");
    }

    /// A file that is neither `.rs` nor `.rhai` is refused before anything is dialled (no address reaches a daemon).
    #[test]
    fn a_file_that_is_no_strategy_is_refused_before_the_dial() {
        let ctx = Context {
            project_root: None,
            settings_dir: None,
            configured_address: None,
            hub_proxy: None,
            keys: None,
            now_ms: 0,
        };
        let cmd = MigrateCommand {
            file: PathBuf::from("notes.txt"),
            to: None,
            dry_run: false,
            confirm_live: false,
            addr: None,
        };
        let refused = run(&cmd, &ctx).expect_err("refused");
        assert_eq!(refused.exit, crate::exit::Exit::Usage);
        assert!(refused.message.contains("is not a strategy file"), "{}", refused.message);
    }

    /// `migrate` of `file` in the project at `root`, toward an address nothing serves (port 1): a run the write check
    /// lets through fails at the dial, never against a daemon of the box.
    fn migrate_in(root: &Path, file: &Path, confirm_live: bool) -> CommandResult<()> {
        let ctx = Context {
            project_root: Some(root),
            settings_dir: None,
            configured_address: None,
            hub_proxy: None,
            keys: None,
            now_ms: 0,
        };
        let cmd = MigrateCommand {
            file: file.to_path_buf(),
            to: None,
            dry_run: false,
            confirm_live,
            addr: Some("127.0.0.1:1".to_string()),
        };
        run(&cmd, &ctx)
    }

    /// The script the write-check cases plant.
    const SCRIPT: &str = "fn on_bar(strategy) {\n    let s = old_signal(1);\n}\n";

    /// **A file a LIVE strategy trades is rewritten only with `--confirm-live`** (the owner's ruling of 2026-12-10):
    /// refused in the guard's words before anything is dialled, and left untouched, without it; with it the check
    /// passes and the walk goes to the backtesthub (here none, so the dial fails, still writing nothing).
    #[test]
    fn a_live_traded_file_is_migrated_only_when_confirmed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("users/local/strategies/trend/live.rhai");
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("mkdir");
        std::fs::write(&file, SCRIPT).expect("script");
        let settings = dir.path().join(vike_paths::state_path::PROJECT_SETTINGS_DIR);
        vike_secrets::live_strategy::plant_live_mount_for_test(&settings, "trend/live.rhai")
            .expect("a live mount of trend/live.rhai");

        let refused = migrate_in(dir.path(), &file, false).expect_err("a live file, unconfirmed");
        assert_eq!(refused.exit, crate::exit::Exit::Refused);
        assert!(
            refused.message.contains("[backtest.strategy_save.live_confirm]"),
            "{}",
            refused.message
        );
        assert!(refused.message.contains("--confirm-live"), "{}", refused.message);

        // Confirmed, the check passes and the walk dials the backtesthub, which is not there.
        let past_the_check = migrate_in(dir.path(), &file, true).expect_err("no backtesthub");
        assert!(
            past_the_check.message.contains("cannot connect to the backtest daemon at 127.0.0.1:1"),
            "{}",
            past_the_check.message
        );
        assert_eq!(std::fs::read_to_string(&file).expect("read"), SCRIPT, "nothing written");
    }

    /// **The strategy library is never rewritten** (the owner's ruling of 2026-12-10), a confirmation or not.
    #[test]
    fn a_library_file_is_never_migrated() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("vendor/vike-strategies/trend/lib.rhai");
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("mkdir");
        std::fs::write(&file, SCRIPT).expect("script");
        for confirm_live in [false, true] {
            let refused = migrate_in(dir.path(), &file, confirm_live).expect_err("the library");
            assert!(
                refused.message.contains("[backtest.strategy_save.library]"),
                "{}",
                refused.message
            );
        }
        assert_eq!(std::fs::read_to_string(&file).expect("read"), SCRIPT, "nothing written");
    }
}
