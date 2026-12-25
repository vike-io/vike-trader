//! `strategy_state`: the sidecar round trips, the old JSON still reads, an unreadable file is set aside and held.

use super::*;
use crate::testutil::Scratch;

/// A fresh state directory for one test, removed when the returned guard drops — on a failing
/// run too, which the hand-rolled `env::temp_dir()` path this replaced never did. `reserved`,
/// so the directory does not exist yet and `write_json_atomic` is what creates it. Hold the
/// guard for the whole test: a guard that is only a temporary drops at the end of its
/// statement, deleting the root the code under test then re-creates and leaks.
fn unique_temp_dir(tag: &str) -> Scratch {
    Scratch::reserved(&format!("strategy-state-{tag}"))
}

#[test]
fn write_then_read_json_roundtrips_atomically() {
    let dir = unique_temp_dir("roundtrip");
    let p = sidecar_path(&dir, "m1");
    write_json_atomic(&p, &serde_json::json!({"k": 1})).unwrap();
    assert_eq!(read_json(&p), Some(serde_json::json!({"k": 1})));
    assert_eq!(read_json(&sidecar_path(&dir, "absent")), None);
    // no temporary file of any name left behind after a successful publish
    let left: Vec<_> = std::fs::read_dir(&*dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(
        left,
        vec![std::ffi::OsString::from("m1.json")],
        "tmp renamed away, not left behind"
    );
}

#[test]
fn write_json_atomic_creates_missing_parent_dir() {
    // ⚠ Bound, not chained: `unique_temp_dir("mkdir").join(..)` would drop the guard at the
    // end of the statement, and `write_json_atomic` would then re-create and leak the root.
    let scratch = unique_temp_dir("mkdir");
    let dir = scratch.join("nested").join("state");
    assert!(!dir.exists());
    let p = sidecar_path(&dir, "m2");
    write_json_atomic(&p, &serde_json::json!({"ok": true})).unwrap();
    assert_eq!(read_json(&p), Some(serde_json::json!({"ok": true})));
}

#[test]
fn write_json_atomic_overwrites_existing_sidecar() {
    let dir = unique_temp_dir("overwrite");
    let p = sidecar_path(&dir, "m3");
    write_json_atomic(&p, &serde_json::json!({"n": 1})).unwrap();
    write_json_atomic(&p, &serde_json::json!({"n": 2})).unwrap();
    assert_eq!(read_json(&p), Some(serde_json::json!({"n": 2})));
}

/// The state sidecar (decision 0296's ABI 15): a save writes msgpack, which a read prefers; an OLD
/// JSON sidecar alone still reads, as its msgpack encoding; a msgpack file that is not one value is
/// "no saved state", now and at the next read, and so is no file at all.
#[test]
fn the_state_sidecar_is_msgpack_and_an_old_json_one_still_reads() {
    use vike_model::StrategyState;
    let dir = unique_temp_dir("state");
    assert_eq!(read_state(&dir, "m4"), None, "nothing saved");
    let old = serde_json::json!({"n": 1, "kappa": 0.5});
    write_json_atomic(&sidecar_path(&dir, "m4"), &old).unwrap();
    assert_eq!(read_state(&dir, "m4"), Some(StrategyState::from_json_value(&old)), "the old JSON");
    let new = StrategyState::of(&serde_json::json!({"n": 2})).unwrap();
    write_state_atomic(&state_path(&dir, "m4"), &new).unwrap();
    assert_eq!(read_state(&dir, "m4"), Some(new), "the msgpack sidecar wins");
    std::fs::write(state_path(&dir, "m4"), [0xc1]).unwrap();
    assert_eq!(read_state(&dir, "m4"), None, "a corrupt msgpack sidecar is no state");
    assert_eq!(read_state(&dir, "m4"), None, "nor is the stale JSON it superseded, later");
}

/// Every entry of `dir` whose name starts with `prefix`.
fn entries_starting(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
        .collect()
}

/// **A sidecar that exists and cannot be read is set aside, and never written over** (a directory
/// stands in for an unreadable file: a lane may run as root, which reads a mode-000 file). The strategy starts with no state; the older JSON beside it goes aside
/// too, so a second read loads nothing in its place; the next save starts a new file and the set-aside
/// copy keeps what it held. The ERROR line naming where is asserted in vike-core
/// (`crates/vike-core/src/runtime/tests/mount/runtime_mount/lifecycle.rs`'s
/// `an_unreadable_state_sidecar_says_so_under_the_cores_log_target`): the lines keep the target
/// `vike_core::strategy_state`, which `#[traced_test]` in this crate filters out.
#[test]
fn an_unreadable_sidecar_is_set_aside_with_an_error_and_a_save_never_writes_over_it() {
    use vike_model::StrategyState;
    let dir = unique_temp_dir("unreadable");
    write_json_atomic(&sidecar_path(&dir, "m5"), &serde_json::json!({"n": 1})).unwrap();
    std::fs::create_dir(state_path(&dir, "m5")).unwrap();
    std::fs::write(state_path(&dir, "m5").join("held"), b"what it knew").unwrap();

    assert_eq!(read_state(&dir, "m5"), None, "the strategy starts with no saved state");
    let aside = entries_starting(&dir, "m5.msgpack.unreadable-");
    assert_eq!(aside.len(), 1, "set aside beside itself: {aside:?}");
    assert_eq!(std::fs::read(aside[0].join("held")).unwrap(), b"what it knew");
    assert_eq!(entries_starting(&dir, "m5.json.unreadable-").len(), 1, "the older JSON too");
    assert_eq!(read_state(&dir, "m5"), None, "no older state is loaded in its place");

    let new = StrategyState::of(&serde_json::json!({"n": 2})).unwrap();
    write_state_atomic(&state_path(&dir, "m5"), &new).unwrap();
    assert_eq!(read_state(&dir, "m5"), Some(new), "the next save starts a new file");
    assert_eq!(std::fs::read(aside[0].join("held")).unwrap(), b"what it knew");
}

/// A path this run could not read and could not set aside is held: no write reaches it.
#[test]
fn a_path_held_this_run_is_never_written() {
    let dir = unique_temp_dir("held");
    let path = state_path(&dir, "m6");
    hold_unread(&path);
    let state = vike_model::StrategyState::of(&serde_json::json!({"n": 1})).unwrap();
    assert!(write_state_atomic(&path, &state).is_err());
    assert!(write_json_atomic(&path, &serde_json::json!({"n": 1})).is_err());
    assert!(!dir.exists(), "nothing was created on the way to a refused write");
}
