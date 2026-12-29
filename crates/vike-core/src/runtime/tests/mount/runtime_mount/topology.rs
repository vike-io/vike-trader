//! Mount topology as state: a runtime mount's record survives a restart, and only unmount forgets it.
//!
//! The core asks `CoreConfig::mount_topology` to record and forget; the file the hook writes is
//! `vike_tradehub_core::mount_topology`'s, whose own tests pin its bytes. Here the hook is the recording
//! double `crate::runtime::test_support::MountTopologyCalls`.

use super::*;
use crate::runtime::test_support::MountTopologyCalls;

// ---------------------------------------------------------------------------------------------
// Mount TOPOLOGY as state (B5 residual closed): runtime mounts survive a restart
// ---------------------------------------------------------------------------------------------

/// The topology lifecycle at the arms: a successful mount RECORDS its spec, a refused mount records
/// NOTHING, and unmount is the one verb that FORGETS the record — while a core drop without teardown
/// (the kill shape) forgets nothing, which is the whole point.
#[test]
fn mount_records_topology_and_only_unmount_forgets_it() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let topology = MountTopologyCalls::default();
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        mount_topology: topology.hook(),
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });

    // A REFUSED mount records nothing (unknown venue — the arm returns before step (7)).
    core.dispatch(mount_command(MountSpec { venue: vike_model::Venue::Okx, ..spec("rt-a") }));
    assert!(topology.said().is_empty(), "a refusal records no topology");

    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(topology.said(), ["upsert rt_a"], "a successful mount records its spec");
    assert_eq!(topology.upserted()[0].name.as_deref(), Some("test_quoter"));

    core.dispatch(unmount_command("rt-a"));
    assert_eq!(topology.said(), ["upsert rt_a", "remove rt_a"], "unmount removes the record");

    // Re-mount and DROP the core without teardown — the kill shape (`run()`'s teardown never ran
    // here at all; a white-box `CoreThread` drop runs no save/cancel/remove logic). The record
    // must survive the drop: only the explicit unmount verb forgets a runtime mount.
    core.dispatch(mount_command(spec("rt-a")));
    drop(core);
    assert_eq!(
        topology.said(),
        ["upsert rt_a", "remove rt_a", "upsert rt_a"],
        "a dropped-without-teardown core forgets nothing, leaving the record for the restart to resurrect"
    );
}

/// A record the hook FAILS to write warns and leaves the mount standing: the write is best-effort, after the
/// mount already landed, and a failed forget at unmount still unmounts.
#[test]
fn a_failed_topology_write_keeps_the_mount_and_the_unmount() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let topology = MountTopologyCalls::failing();
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        mount_topology: topology.hook(),
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });

    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(topology.said(), ["upsert rt_a"]);
    assert!(core.hot.mounts[0].is_some(), "the mount stands though its record was not written");
    assert_eq!(said_mounts(&core, NoteCoreMountId::Mounted), ["rt_a"]);

    core.dispatch(unmount_command("rt-a"));
    assert_eq!(topology.said(), ["upsert rt_a", "remove rt_a"]);
    assert!(core.hot.mounts[0].is_none(), "the unmount lands though its record was not removed");
}

/// **The residual, closed.** Mount at runtime → periodic state save → KILL (drop without
/// teardown) → a restart-shaped rebuild replays the recorded specs through the SAME
/// `Command::MountStrategy` dispatch a wire mount takes — and the resurrected mount loads the
/// state sidecar through the mount arm's existing step (4), pinning the resurrect-then-load
/// ordering the daemon relies on.
#[test]
fn restart_shaped_rebuild_resurrects_the_mount_and_loads_its_state() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let dir = state_dir();
    let topology = MountTopologyCalls::default();
    let saved = serde_json::json!({"acc": 7});
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        state_dir: Some(dir.to_path_buf()),
        mount_topology: topology.hook(),
        strategy_factory: Some(quoter_factory("A", &step, &fills, Some(saved.clone()), &loaded)),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-a")));
    // The periodic save (`state_save`'s timer body — the same call `run()`'s teardown makes)
    // wrote the state sidecar sometime before the crash.
    core.save_all_strategy_state();
    assert!(
        vike_journal::strategy_state::read_state(&dir, "rt_a").is_some(),
        "the state sidecar exists before the kill"
    );
    drop(core); // the kill: no teardown, no unmount — the topology record stays.

    // The restart-shaped rebuild: a FRESH core (same state_dir, same factory), zero mounts —
    // then the daemon-side replay: every recorded spec re-sent through the SAME dispatch path.
    let loaded2 = Arc::new(TestMutex::new(Vec::new()));
    let mut rebuilt = core_with(CoreConfig {
        seed_cash: 10_000.0,
        state_dir: Some(dir.to_path_buf()),
        strategy_factory: Some(quoter_factory("A2", &step, &fills, None, &loaded2)),
        ..CoreConfig::default()
    });
    assert!(rebuilt.hot.mounts.is_empty(), "spawned mount-less, exactly like the daemon's core");
    for spec in topology.upserted() {
        rebuilt.dispatch(mount_command(spec));
    }

    assert_eq!(rebuilt.hot.mounts.len(), 1, "the runtime mount survived the restart");
    assert!(rebuilt.hot.mounts[0].is_some());
    assert_eq!(
        rebuilt.hot.mount_ids.slot_name(0),
        "rt_a",
        "same identity — sidecars and provenance line up"
    );
    assert_eq!(
        said_mounts(&rebuilt, NoteCoreMountId::Mounted),
        ["rt_a"],
        "recent: {:?}",
        rebuilt.hot.recent
    );
    assert_eq!(
        loaded2.lock().unwrap().clone(),
        vec![saved],
        "the resurrected mount loaded its saved state through the mount arm's existing load path"
    );
}

/// A STALE record — one whose spec the factory no longer resolves — refuses with a note and
/// skips, exactly like any other bad mount command; the good record beside it still mounts and
/// the core keeps working. Never a startup failure.
#[test]
fn a_stale_topology_record_refuses_and_the_rest_still_resurrect() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    // The recorded specs, as the root replays them: a good record plus a stale one (the test factory
    // refuses a spec naming neither `name` nor `rhai` — the shape of "this strategy no longer exists").
    let recorded = [spec("rt-good"), MountSpec { name: None, rhai: None, ..spec("rt-stale") }];

    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    for spec in recorded {
        core.dispatch(mount_command(spec));
    }

    assert_eq!(core.hot.mounts.len(), 1, "the good record mounted; the stale one skipped");
    assert_eq!(core.hot.mount_ids.slot_name(0), "rt_good");
    assert_eq!(
        mount_refusals(&core, "rt_stale").len(),
        1,
        "the stale record's refusal is a note, never a failure: {:?}",
        core.hot.recent
    );
    // ...and the core is still fully operational: a fresh mount lands.
    core.dispatch(mount_command(spec("rt-b")));
    assert_eq!(core.hot.mounts.len(), 2);
}
