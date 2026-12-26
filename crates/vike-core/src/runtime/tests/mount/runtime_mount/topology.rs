//! Mount topology as state: a runtime mount's record survives a restart, and only unmount forgets it.

use super::*;

// ---------------------------------------------------------------------------------------------
// Mount TOPOLOGY as state (B5 residual closed): runtime mounts survive a restart
// ---------------------------------------------------------------------------------------------

/// The topology lifecycle at the arms: a successful mount RECORDS its spec in the sidecar, a
/// refused mount records NOTHING, and unmount is the one verb that FORGETS the record — while a
/// core drop without teardown (the kill shape) leaves it on disk, which is the whole point.
#[test]
fn mount_records_topology_and_only_unmount_forgets_it() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let dir = state_dir();
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        state_dir: Some(dir.to_path_buf()),
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });

    // A REFUSED mount records nothing (unknown venue — the arm returns before step (7)).
    core.dispatch(mount_command(MountSpec { venue: vike_model::Venue::Okx, ..spec("rt-a") }));
    assert!(crate::mount_topology::read(&dir).is_empty(), "a refusal records no topology");

    core.dispatch(mount_command(spec("rt-a")));
    let records = crate::mount_topology::read(&dir);
    assert_eq!(records.len(), 1, "a successful mount records its spec");
    assert_eq!(records[0].mount_id(), "rt_a");
    assert_eq!(records[0].spec.name.as_deref(), Some("test_quoter"));

    core.dispatch(unmount_command("rt-a"));
    assert!(
        crate::mount_topology::read(&dir).is_empty(),
        "unmount removes the record (atomic rewrite)"
    );

    // Re-mount and DROP the core without teardown — the kill shape (`run()`'s teardown never ran
    // here at all; a white-box `CoreThread` drop runs no save/cancel/remove logic). The record
    // must survive the drop: only the explicit unmount verb forgets a runtime mount.
    core.dispatch(mount_command(spec("rt-a")));
    drop(core);
    assert_eq!(
        crate::mount_topology::read(&dir).len(),
        1,
        "a dropped-without-teardown core leaves the record for the restart to resurrect"
    );
}

/// **The residual, closed.** Mount at runtime → periodic state save → KILL (drop without
/// teardown) → a restart-shaped rebuild replays the topology sidecar through the SAME
/// `Command::MountStrategy` dispatch a wire mount takes — and the resurrected mount loads the
/// state sidecar through the mount arm's existing step (4), pinning the resurrect-then-load
/// ordering the daemon relies on.
#[test]
fn restart_shaped_rebuild_resurrects_the_mount_and_loads_its_state() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let dir = state_dir();
    let saved = serde_json::json!({"acc": 7});
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        state_dir: Some(dir.to_path_buf()),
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
    // then the daemon-side replay: every topology record re-sent through the SAME dispatch path.
    let loaded2 = Arc::new(TestMutex::new(Vec::new()));
    let mut rebuilt = core_with(CoreConfig {
        seed_cash: 10_000.0,
        state_dir: Some(dir.to_path_buf()),
        strategy_factory: Some(quoter_factory("A2", &step, &fills, None, &loaded2)),
        ..CoreConfig::default()
    });
    assert!(rebuilt.hot.mounts.is_empty(), "spawned mount-less, exactly like the daemon's core");
    for record in crate::mount_topology::read(&dir) {
        rebuilt.dispatch(mount_command(record.spec));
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
    let dir = state_dir();
    // Plant the sidecar by hand: a good record plus a stale one (the test factory refuses a spec
    // naming neither `name` nor `rhai` — the shape of "this strategy no longer exists").
    crate::mount_topology::upsert(
        &dir,
        crate::mount_topology::MountRecord::stamped(spec("rt-good"), 1_700_000_000_000),
    )
    .unwrap();
    crate::mount_topology::upsert(
        &dir,
        crate::mount_topology::MountRecord::stamped(
            MountSpec { name: None, rhai: None, ..spec("rt-stale") },
            1_700_000_000_000,
        ),
    )
    .unwrap();

    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        state_dir: Some(dir.to_path_buf()),
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    for record in crate::mount_topology::read(&dir) {
        core.dispatch(mount_command(record.spec));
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
