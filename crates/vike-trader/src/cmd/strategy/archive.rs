//! `vike-trader strategy archive-library-copies [--apply] [--into DIR]` — MOVE the library COPIES out of the
//! user's strategies folder (the owner's decision of 2026-12-10; decision 0281's amendment of that day).
//!
//! Until 2026-12-10 every install copied the whole strategy library into its strategies folder, so a box holds
//! hundreds of files nobody wrote, each hiding the library's newer version of itself. A copy is a file of
//! `<project>/users/local/strategies` byte-identical to its twin in the library
//! (`vike_paths::state_path::library_strategies_dir`) or in `vendor/vike-strategies-seeded`, the old seed's
//! record of what it copied (`vike_strategy::library_copies`). This verb moves every such copy that NO MOUNT
//! names into an archive folder in the user's home, same relative names, with a `MANIFEST`
//! (`vike_strategy::ARCHIVE_MANIFEST`), deleting nothing; the name then opens the library's file. Kept where it
//! is: a copy a mount names (every mount row of every stored profile, and every runtime mount the tradehub
//! recorded, `vike_paths::state_path::RUNTIME_MOUNTS_FILE`), because a mount trades only the user's own copy; an
//! edited copy; a file of the user's own.
//!
//! Without `--apply` it lists what it would move and moves nothing. A server's deploy runs it with `--apply`
//! in its stop window, right after the folders moved into the home (`deploy/docker/vikectl`'s `match_layout`),
//! and its rollback moves the archived files back; an own install runs it by hand, with the tradehub stopped.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::Context;
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliStrategyPlane;

/// `archive-library-copies`' command line.
#[derive(clap::Args, Debug)]
pub(crate) struct ArchiveCommand {
    #[arg(long, help = "Move the copies; without it the list is printed and nothing moves")]
    pub(super) apply: bool,
    #[arg(
        long,
        value_name = "DIR",
        help = "The archive folder. Absent: <project>/users/local/archive/library-copies-<unix seconds>"
    )]
    pub(super) into: Option<PathBuf>,
}

/// The verb: the module doc's rule.
pub(super) fn run(cmd: &ArchiveCommand, ctx: &Context<'_>) -> CommandResult<()> {
    let project = ctx.project_root.ok_or_else(|| {
        CliError::usage(RefusalCliStrategyPlane::ArchiveWithoutProject.rendered())
    })?;
    let roots = vike_strategy::file::scan::StrategyRoots::of_project(project);
    let library = roots.library.clone().unwrap_or_default();
    let seeded = vike_paths::state_path::SEEDED_STRATEGIES_DIR
        .split('/')
        .fold(project.to_path_buf(), |p, c| p.join(c));
    let copies = vike_strategy::library_copies(&[library.as_path(), seeded.as_path()], &roots.mine)
        .map_err(|e| CliError::failed(e.to_string()))?;
    let mounted = mounted_files(ctx.settings_dir).map_err(CliError::failed)?;
    let (kept, moved): (Vec<PathBuf>, Vec<PathBuf>) =
        copies.into_iter().partition(|copy| mounted.contains(copy));
    let into = cmd.into.clone().unwrap_or_else(|| {
        // `strategies/`' parent is the user's home (`StrategyRoots::of_project`).
        roots.mine.with_file_name("archive").join(format!("library-copies-{}", ctx.now_ms / 1_000))
    });
    let verb = if cmd.apply { "moved" } else { "would move" };
    for copy in &moved {
        println!("  {verb} {}", copy.display());
    }
    for copy in &kept {
        println!("  kept   {} (a mount names it)", copy.display());
    }
    if cmd.apply && !moved.is_empty() {
        vike_strategy::archive(&roots.mine, &into, &moved)
            .map_err(|e| CliError::failed(e.to_string()))?;
    }
    println!(
        "{} library copies {verb} from {} into {}; {} kept because a mount names them{}",
        moved.len(),
        roots.mine.display(),
        into.display(),
        kept.len(),
        if cmd.apply { "" } else { " (nothing moved: --apply moves them)" }
    );
    Ok(())
}

/// Every strategy file a mount names, as a path relative to the strategies folder: the mount rows of every
/// profile stored under `settings_dir` (`vike_secrets::profile_store::read_profiles`) and every runtime mount the
/// tradehub recorded there (`<settings>/state/strategy-state/mounts/runtime_mounts.json`, or one level up while no
/// tradehub of this build has moved it: this verb runs in a deploy's stop window). `Err` in the store's or the
/// operating system's words when either exists and cannot be read: nothing is moved on a guess. No settings
/// directory names no mount.
fn mounted_files(settings_dir: Option<&Path>) -> Result<BTreeSet<PathBuf>, String> {
    use vike_paths::state_path::{
        RUNTIME_MOUNTS_FILE, RUNTIME_MOUNTS_SUBDIR, STATE_SUBDIR, STRATEGY_STATE_SUBDIR,
    };
    let mut out = BTreeSet::new();
    let Some(settings) = settings_dir else { return Ok(out) };
    let profiles = vike_secrets::profile_store::read_profiles(&vike_secrets::db_path_in(settings))
        .map_err(|e| e.to_string())?;
    for mount in profiles.all().iter().flat_map(|profile| &profile.mounts) {
        out.extend(mount.strategy_file.as_deref().map(relative));
    }
    let state = settings.join(STATE_SUBDIR).join(STRATEGY_STATE_SUBDIR);
    let topology = state.join(RUNTIME_MOUNTS_SUBDIR).join(RUNTIME_MOUNTS_FILE);
    // shortcut: the old place is read until every box's tradehub has booted this build and moved the record.
    let topology = if topology.exists() { topology } else { state.join(RUNTIME_MOUNTS_FILE) };
    let records: Vec<serde_json::Value> = match std::fs::read(&topology) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    out.extend(records.iter().filter_map(|r| r.pointer("/spec/file")?.as_str()).map(relative));
    Ok(out)
}

/// A mount's `file` as the scan names a path: without `./` (`trend/./x.rs` and `trend/x.rs` are one file).
fn relative(file: &str) -> PathBuf {
    Path::new(file).components().filter(|c| !matches!(c, Component::CurDir)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, relative: &str, body: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(path, body).expect("write");
    }

    /// A project as the CI box held it on 2026-12-10: library copies (one a runtime mount names, in the record's place
    /// before it moved into `mounts/`), an edited copy and the user's own file.
    fn project() -> tempfile::TempDir {
        let p = tempfile::tempdir().expect("a project");
        let (library, mine) =
            (p.path().join("vendor/vike-strategies"), p.path().join("users/local/strategies"));
        for file in ["trend/a.rs", "trend/mounted.rs", "other/edited.rs"] {
            put(&library, file, "// as shipped\n");
            put(&mine, file, "// as shipped\n");
        }
        put(&mine, "other/edited.rs", "// edited\n");
        put(&mine, "mine/own.rs", "// mine\n");
        let state = p.path().join("settings/state/strategy-state");
        put(&state, "runtime_mounts.json", r#"[{"spec":{"file":"./trend/mounted.rs"}}]"#);
        p
    }

    fn ctx(project: &Path) -> Context<'_> {
        Context {
            project_root: Some(project),
            settings_dir: None,
            configured_address: None,
            hub_proxy: None,
            keys: None,
            now_ms: 1_000_000,
        }
    }

    #[test]
    fn an_unmounted_library_copy_is_archived_and_everything_else_stays() {
        let p = project();
        let settings = p.path().join("settings");
        let ctx = Context { settings_dir: Some(&settings), ..ctx(p.path()) };
        let into = p.path().join("users/local/archive/library-copies-1");
        run(&ArchiveCommand { apply: true, into: Some(into.clone()) }, &ctx).expect("archived");
        let mine = p.path().join("users/local/strategies");
        assert!(into.join("trend/a.rs").is_file() && !mine.join("trend/a.rs").exists(), "archived");
        assert!(mine.join("trend/mounted.rs").is_file(), "a copy a runtime mount names stays");
        assert!(mine.join("other/edited.rs").is_file(), "an edited copy stays");
        assert!(mine.join("mine/own.rs").is_file(), "the user's own file stays");
        assert!(into.join(vike_strategy::ARCHIVE_MANIFEST).is_file(), "the manifest is written");
        assert!(p.path().join("vendor/vike-strategies/trend/a.rs").is_file(), "the library stays");
    }

    #[test]
    fn without_apply_nothing_moves() {
        let p = project();
        run(&ArchiveCommand { apply: false, into: None }, &ctx(p.path())).expect("listed");
        assert!(p.path().join("users/local/strategies/trend/a.rs").is_file());
        assert!(!p.path().join("users/local/archive").exists());
    }

    /// The record in `mounts/` is the one read once it exists: unreadable there, nothing moves.
    #[test]
    fn an_unreadable_runtime_record_moves_nothing() {
        let p = project();
        let settings = p.path().join("settings");
        put(&settings, "state/strategy-state/mounts/runtime_mounts.json", "{ not json");
        let ctx = Context { settings_dir: Some(&settings), ..ctx(p.path()) };
        assert!(run(&ArchiveCommand { apply: true, into: None }, &ctx).is_err());
        assert!(p.path().join("users/local/strategies/trend/a.rs").is_file());
    }

    #[test]
    fn a_mount_name_is_read_as_the_scan_names_it() {
        assert_eq!(relative("./trend/./x.rs"), PathBuf::from("trend/x.rs"));
    }
}
