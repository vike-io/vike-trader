//! An order the core HOLDS for its release survives a restart (`crates/vike-core/src/runtime/cold/held_release.rs`):
//! the real core journals it in every `Snapshot` (`Snapshot.held_releases`), the restore hands it back, and a new core
//! holds it again and lists it; a journaled RELEASE (`Command::OrderOn` of the request, its release taken off)
//! re-folds through the replay core into a registered order and an empty table, with no timer and no clock. A restart
//! inside the restart window (an account owing its first reconcile pass) holds it, and a restored opening arm, again.

use crate::scratch::Scratch;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_core::replay::restore_from_journal;
use vike_core::{CoreConfig, JournalConfig, spawn_core};
use vike_execution::testing::{RecordingClient, engine_on};
use vike_execution::{Command, Ingest, RoutedOrder};
use vike_journal::{Journal, JournalFileConfig, JournalSnapshotParts, OrderHeldRelease};
use vike_model::OrderIntent;
use vike_model::{OrderRelease, OrderReleasePrice, OrderReleasePriceSide, OrderRequest, OrderType};

use crate::kit::handle::{CoreJoinGuard, wait_for_snapshot};

/// A `gtd`-free release far after any clock a test core reads (2100-01-01).
const FAR: i64 = 4_102_444_800_000;

/// A HELD row's words: its wait (typed, `OrderHeldView::waiting_says`) put into words through the generated table, what
/// a screen runs.
fn words_of(h: &vike_execution::OrderHeldView) -> Option<String> {
    h.waiting_says.as_deref().map(|k| vike_execution::testing::said(Some(&k.code()), "?"))
}

fn config(dir: &Scratch, held: Vec<OrderHeldRelease>) -> CoreConfig {
    CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        held_releases: held,
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        ..CoreConfig::default()
    }
}

fn held_limit(order_client_id: &str, release: i64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        release: Some(OrderRelease { at: release, price: None }),
        ..Default::default()
    }
}

/// **Held, journaled, restored, held again.** A held order rides the exit `Snapshot`; the restore hands it back
/// whole; a new core given it holds it again (its timer armed, nothing sent) and lists it as a held row.
#[test]
fn a_held_order_survives_a_restart_and_is_listed_held() {
    let dir = Scratch::reserved("held-release-restart");
    {
        let handle = CoreJoinGuard::new(spawn_core(
            engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
            config(&dir, Vec::new()),
        ));
        handle.send_command(Command::Order(OrderIntent::Submit(Box::new(held_limit("", FAR)))));
        let cell = handle.snapshot_cell();
        wait_for_snapshot(&cell, 5, "the held row", |s| {
            s.held_exits.iter().any(|h| h.release.is_some()) && s.orders.is_empty()
        });
    } // the guard's drop shuts the core down: the exit `Snapshot` is written
    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("a Snapshot was written");
    let [held] = state.held_releases.as_slice() else {
        panic!("one held order restored: {:?}", state.held_releases)
    };
    assert_eq!(held.route_key, vike_execution::testing::account_key("sim"));
    assert_eq!(held.request.release, Some(OrderRelease { at: FAR, price: None }));
    assert!(state.engines.iter().all(|e| e.registry.is_empty()), "a held order is in no registry");

    let again = Scratch::reserved("held-release-restart-2");
    let handle = CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        config(&again, state.held_releases.clone()),
    ));
    let cell = handle.snapshot_cell();
    wait_for_snapshot(&cell, 5, "held again and listed", |s| {
        s.held_exits.iter().any(|h| {
            h.order_client_id == held.request.order_client_id
                && h.release == Some(OrderRelease { at: FAR, price: None })
        })
    });
}

/// **A condition read on ANOTHER venue stamps the journal 24, survives the restart, and waits for that
/// venue's price** (decision 0267's 2.13). The held order's release names binance: the exit `Snapshot` and the
/// write-ahead submit carry the key a v23 reader cannot parse, so the segment is stamped 24; the restore
/// hands the condition back whole; a restarted core past the release time, with no binance account, holds
/// it and its HELD row says why, never releasing it on no price.
#[test]
fn a_cross_venue_condition_stamps_24_and_waits_for_its_venues_price_after_a_restart() {
    let dir = Scratch::reserved("held-release-venue");
    let condition = OrderReleasePrice {
        symbol: "BTCUSDT".into(),
        level: 100_000.0,
        side: OrderReleasePriceSide::Above,
        venue: Some(vike_model::Venue::Binance),
    };
    let release = OrderRelease { at: 2_000, price: Some(condition) };
    {
        let handle = CoreJoinGuard::new(spawn_core(
            engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
            config(&dir, Vec::new()),
        ));
        let req = OrderRequest { release: Some(release), ..held_limit("", 2_000) };
        handle.send_command(Command::Order(OrderIntent::Submit(Box::new(req))));
        let cell = handle.snapshot_cell();
        wait_for_snapshot(&cell, 5, "the held row", |s| {
            s.held_exits.iter().any(|h| h.release.is_some())
        });
    }
    assert_eq!(
        Journal::latest_segment_version(&dir).unwrap(),
        Some(50),
        "stamped 50: every new segment is typed and stamped the base (format 50)"
    );
    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("a Snapshot was written");
    let [held] = state.held_releases.as_slice() else {
        panic!("one held order restored: {:?}", state.held_releases)
    };
    assert_eq!(held.request.release, Some(release), "the condition and its venue come back whole");

    let again = Scratch::reserved("held-release-venue-2");
    let config_value = CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(5_000)),
        ..config(&again, state.held_releases.clone())
    };
    let handle = CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        config_value,
    ));
    // any message brings the core to its timer boundary, where the passed release is judged
    handle.send_command(Command::Order(OrderIntent::Cancel(
        vike_order_sessions::test_support::key("none"),
    )));
    let why = "no binance account runs on this node now, so its BTCUSDT price is not read";
    let cell = handle.snapshot_cell();
    wait_for_snapshot(&cell, 5, "held, saying why", |s| {
        s.held_exits.iter().any(|h| words_of(h).as_deref() == Some(why)) && s.orders.is_empty()
    });
}

/// **A journaled release re-folds**: a `Snapshot` holding one order, then the `OrderOn` the release timer
/// journaled. The restore's replay core (no timer: `CoreConfig::release_timer` is false there) re-applies it
/// through `lower_submit`: the order is registered and nothing is held any more.
#[test]
fn a_journaled_release_refolds_into_a_registered_order_and_an_empty_table() {
    let dir = Scratch::reserved("held-release-refold");
    let engine = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let held = vec![OrderHeldRelease {
        route_key: vike_execution::testing::account_key("sim"),
        request: held_limit("hr1", 2_000),
    }];
    let mut j = Journal::open(&dir, JournalFileConfig::default()).unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    let books = JournalSnapshotParts { held_releases: &held, ..JournalSnapshotParts::default() };
    let engines = vec![engine.snapshot_state()];
    j.append_snap(
        1_000,
        &engines,
        "W00000000abcd",
        1,
        0,
        books,
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&engines)),
    )
    .unwrap();
    let mut released = held_limit("hr1", 2_000);
    released.release = None;
    let release = Ingest::Command(Command::OrderOn(Box::new(RoutedOrder {
        route_key: vike_execution::RoutedOrderRoute::Account(
            vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Sim),
        ),
        intent: OrderIntent::Submit(Box::new(released)),
    })));
    j.append_command(2_000, &release).unwrap();
    vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    drop(j);

    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("a Snapshot to restore from");
    assert!(state.held_releases.is_empty(), "released in the tail: {:?}", state.held_releases);
    assert!(
        state.engines[0].registry.iter().any(|(order_client_id, _)| order_client_id == "hr1"),
        "the release registered the order: {:?}",
        state.engines[0].registry
    );
}

/// One delivered, empty reconcile pass of the sim account, whose balance read did not fail: it ends the first-pass wait.
fn first_pass() -> Command {
    Command::ReconcileReports(Box::new(vike_execution::ReconcileReports {
        venue: Venue::Sim,
        since: 0,
        orders: Vec::new(),
        fills: Vec::new(),
        positions: Vec::new(),
        policy: vike_execution::recon::ReconcilePolicy {
            default: vike_execution::recon::ReconcileMode::Quarantine,
            ..Default::default()
        },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }))
}

/// A boot over `state` (none: the first) journaling into `dir` at the clock `now`, its account owing its first pass
/// unless it is the first boot; plain arms judged on ticks.
fn boot_over(
    dir: &Scratch,
    state: Option<&vike_core::replay::RestoredState>,
    now: &std::sync::Arc<std::sync::atomic::AtomicI64>,
) -> CoreJoinGuard {
    let mut config = CoreConfig {
        clock: crate::kit::journal::clock(now),
        conditionals_on_ticks: true,
        ..config(dir, Vec::new())
    };
    if let Some(state) = state {
        config.held_releases = state.held_releases.clone();
        config.order_emulation_arms = state.order_emulation_arms.clone();
        config.arm_sequence = state.arm_sequence;
        config.order_client_id_session =
            Some((state.order_client_id_session.clone(), state.order_client_id_sequence));
        config.first_pass_owed = vec![vike_execution::testing::account_key("sim")];
    }
    CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        config,
    ))
}

/// **A restart during the restart window holds the restored entries again** (decision 0246's amendment of 2026-12-20).
/// Boot 1 leaves an operator's BUY stop armed (a single-account box journals it with no route key) and a BUY limit held
/// for a release at 2 000. Boot 2 comes up at 5 000 owing its first pass: a price through the stop and the release's
/// boundary send nothing, the HELD row says why, and its journal records no fire and no release, so its exit `Snapshot`
/// still holds both. Boot 3 over that journal holds them again and sends both on its own first pass: the stop's kept
/// crossing at the pass, the release at the first poll after it.
#[test]
fn a_restart_during_the_wait_holds_the_restored_entries_again() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};
    use vike_journal::JournalRecord;
    let now = Arc::new(AtomicI64::new(1_000));
    let first = Scratch::reserved("restart-window-1");
    {
        let handle = boot_over(&first, None, &now);
        handle.send_command(Command::Order(OrderIntent::ArmConditional(
            vike_model::ConditionalIntent {
                venue: Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: 1,
                qty: 1.0,
                price: Some(105.0),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            },
        )));
        handle.send_command(Command::Order(OrderIntent::Submit(Box::new(held_limit("", 2_000)))));
        let cell = handle.snapshot_cell();
        wait_for_snapshot(&cell, 5, "the held row", |s| {
            s.held_exits.iter().any(|h| h.release.is_some())
        });
    }
    let table = vike_order_sessions::test_support::table();
    let restored = restore_from_journal(&first, &table).unwrap().expect("boot 1 wrote a Snapshot");
    assert_eq!((restored.order_emulation_arms.len(), restored.held_releases.len()), (1, 1));

    let waits = |s: &vike_execution::CoreSnapshot| {
        s.orders.is_empty()
            && s.held_exits
                .iter()
                .any(|h| words_of(h).is_some_and(|w| w.contains("first reconcile pass")))
    };
    now.store(5_000, Ordering::Relaxed);
    let second = Scratch::reserved("restart-window-2");
    {
        let handle = boot_over(&second, Some(&restored), &now);
        handle.tick_sender().quote(crate::kit::events::sim_quote(106.0, 5_000)).unwrap();
        let cell = handle.snapshot_cell();
        wait_for_snapshot(&cell, 5, "both held, the row saying why", waits);
    }
    let fires = crate::kit::journal::records(&second)
        .into_iter()
        .filter(|r| matches!(r, JournalRecord::OrderEmulationFire { .. }))
        .count();
    assert_eq!(fires, 0, "no fire journaled while the pass was owed");
    let again = restore_from_journal(&second, &table).unwrap().expect("boot 2 wrote a Snapshot");
    assert_eq!(
        (again.order_emulation_arms.len(), again.held_releases.len()),
        (1, 1),
        "both still restored: nothing fired and nothing released"
    );
    assert!(again.engines.iter().all(|e| e.registry.is_empty()), "nothing reached a registry");

    let third = Scratch::reserved("restart-window-3");
    let handle = boot_over(&third, Some(&again), &now);
    handle.tick_sender().quote(crate::kit::events::sim_quote(106.0, 5_001)).unwrap();
    let cell = handle.snapshot_cell();
    wait_for_snapshot(&cell, 5, "held again", waits);
    handle.send_command(first_pass());
    now.store(7_000, Ordering::Relaxed);
    handle.send_command(Command::Order(OrderIntent::Cancel(key("none"))));
    wait_for_snapshot(&cell, 5, "both sent on the third boot's first pass", |s| {
        s.orders.len() == 2 && s.held_exits.is_empty()
    });
}
