use super::*;

use crate::profile_store::plant_daemon_mount_for_test;
use crate::{SettingRow, StoredSettings, plant_settings_rows};

/// A settings directory with the live switch row `live` (none when `None`) and, when `file` is given, an ACTIVE
/// daemon profile `p` whose one mount names it.
fn box_with(live: Option<&str>, file: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let settings = live
        .map(|value| SettingRow {
            section: "flags".to_string(),
            key: "tradehub_live".to_string(),
            value: value.to_string(),
        })
        .into_iter()
        .collect();
    plant_settings_rows(dir.path(), &StoredSettings { settings, ..Default::default() })
        .expect("plant");
    if let Some(file) = file {
        plant_daemon_mount_for_test(dir.path(), file).expect("a mount of the file");
    }
    dir
}

/// The OWNER's file `name` (the folder a mount trades from, beside `settings`), asked of [`live_mounts_trading`].
fn trading(settings: &Path, name: &str) -> Result<Vec<String>, String> {
    live_mounts_trading(settings, &owners(settings).join(name))
}

/// The owner's strategies folder beside `settings`, the one a mount trades from.
fn owners(settings: &Path) -> std::path::PathBuf {
    vike_paths::state_path::strategies_dir_beside(Some(settings)).expect("a project")
}

/// **The REAL file is compared, not its name**: a research-cloud user's own file of the traded name is no mount's;
/// the owner's traded file is, whether spelled with a `.` or (where links exist) through a link to the owner's folder.
#[test]
fn only_the_owners_real_file_is_traded_never_a_users_file_of_that_name() {
    let project = tempfile::tempdir().expect("tempdir");
    let settings = project.path().join(vike_paths::state_path::PROJECT_SETTINGS_DIR);
    let switch = SettingRow {
        section: "flags".to_string(),
        key: "tradehub_live".to_string(),
        value: "true".to_string(),
    };
    plant_settings_rows(
        &settings,
        &StoredSettings { settings: vec![switch], ..Default::default() },
    )
    .expect("plant");
    plant_daemon_mount_for_test(&settings, "trend/x.rhai").expect("a mount of trend/x.rhai");
    let users = project.path().join(vike_paths::state_path::PROJECT_USERS_DIR);
    let theirs = users.join("u42").join(vike_paths::state_path::PROJECT_STRATEGIES_DIR);

    assert!(live_mounts_trading(&settings, &theirs.join("trend/x.rhai")).expect("read").is_empty());
    assert_eq!(trading(&settings, "trend/x.rhai").expect("read").len(), 1, "the owner's own");
    assert_eq!(trading(&settings, "./trend/x.rhai").expect("read").len(), 1, "spelled with a `.`");

    #[cfg(unix)]
    {
        std::fs::create_dir_all(owners(&settings)).expect("the owner's folder");
        std::os::unix::fs::symlink(users.join("local"), users.join("alias")).expect("a link");
        let linked = users.join("alias").join(vike_paths::state_path::PROJECT_STRATEGIES_DIR);
        let mounts = live_mounts_trading(&settings, &linked.join("trend/x.rhai")).expect("read");
        assert_eq!(mounts.len(), 1, "the owner's folder through a link");
    }
}

/// A mount of the active daemon profile trades its file live only while the switch is on; another file is not
/// traded; a box with no store trades nothing.
#[test]
fn a_profile_mount_trades_its_file_live_only_under_the_switch() {
    let live = box_with(Some("true"), Some("trend/momentum.rs"));
    let mounts = trading(live.path(), "trend/momentum.rs").expect("read");
    assert_eq!(mounts.len(), 1, "{mounts:?}");
    assert!(mounts[0].contains("`p`") && mounts[0].contains("bybit BTCUSDT"), "{mounts:?}");
    assert!(trading(live.path(), "trend/other.rs").expect("read").is_empty());

    let paper = box_with(Some("false"), Some("trend/momentum.rs"));
    assert!(trading(paper.path(), "trend/momentum.rs").expect("read").is_empty());
    let unset = box_with(None, Some("trend/momentum.rs"));
    assert!(trading(unset.path(), "trend/momentum.rs").expect("read").is_empty());

    let nothing = tempfile::tempdir().expect("tempdir");
    assert!(trading(nothing.path(), "trend/momentum.rs").expect("read").is_empty());
}

/// A switch row nobody can read as a boolean counts as ON: it is never taken for "no live mount".
#[test]
fn an_unreadable_switch_counts_as_on() {
    let odd = box_with(Some("\"yes\""), Some("a.rs"));
    assert_eq!(trading(odd.path(), "a.rs").expect("read").len(), 1);
}

/// A RUNTIME mount the daemon re-mounts at every start trades its file too, read from the mounts folder, or from the
/// old place while no tradehub has moved it there; a topology that exists and does not parse is an error, never
/// "nothing trades it".
#[test]
fn a_runtime_mount_trades_its_file_and_a_broken_topology_refuses() {
    const RECORD: &str =
        r#"[{"spec":{"venue":"binance","symbol":"ETHUSDT","file":"mine.rhai"},"mounted_at_ms":1}]"#;
    let traded = vec!["the runtime mount binance ETHUSDT".to_string()];
    let live = box_with(Some("true"), None);
    let state = live
        .path()
        .join(vike_paths::state_path::STATE_SUBDIR)
        .join(vike_paths::state_path::STRATEGY_STATE_SUBDIR);
    let folder = state.join(vike_paths::state_path::RUNTIME_MOUNTS_SUBDIR);
    std::fs::create_dir_all(&folder).expect("mkdir");
    let old = state.join(vike_paths::state_path::RUNTIME_MOUNTS_FILE);
    std::fs::write(&old, RECORD).expect("write");
    assert_eq!(trading(live.path(), "mine.rhai").expect("read"), traded, "the old place");

    let topology = folder.join(vike_paths::state_path::RUNTIME_MOUNTS_FILE);
    std::fs::write(&topology, RECORD).expect("write");
    std::fs::write(&old, "not json").expect("write");
    assert_eq!(trading(live.path(), "mine.rhai").expect("read"), traded, "the folder's wins");

    std::fs::write(&topology, "not json").expect("write");
    assert!(trading(live.path(), "mine.rhai").is_err());
}
