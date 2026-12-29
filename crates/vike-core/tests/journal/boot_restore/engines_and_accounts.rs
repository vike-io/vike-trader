//! Engines and accounts across a restart: two engines, a stopped and restarted account or primary, a late joiner, a placeholder.

use super::*;
use vike_core::NoteCoreRestoreId;
use vike_execution::testing::param_text;
use vike_execution::testing::said_note_in;
use vike_order_sessions::OrderSessions;

/// Whether the snapshot carries a restore note under `id` whose `key` is the `user` account's (the one that is down).
fn said_of_user(s: &CoreSnapshot, id: NoteCoreRestoreId) -> bool {
    said_note_in(s, id.word())
        .iter()
        .any(|code| param_text(code, "key").is_some_and(|k| k.starts_with("user")))
}

/// THE MULTI-ENGINE RESTART: two engines (the live node always runs one per wired market), a mount
/// resting one quote and a position on each engine, a clean stop. The refold runs across both
/// engines (Full), every engine snapshot comes back, the resting quote is an ownership candidate of
/// the mount that placed it (with its price), and the next core assembled over the restore holds
/// both positions on the right engines.
#[test]
fn a_restart_with_resting_orders_across_two_engines_restores_each_engine_and_its_candidates() {
    let dir = Scratch::reserved("boot-restore-two-engines");
    let tmp = Scratch::created("boot-restore-two-engines-tmp");
    let config = |done: &Arc<AtomicBool>, journal: Option<JournalConfig>| CoreConfig {
        seed_cash: 1_000.0,
        clock: counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        strategy: Some(mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1m",
            Box::new(RestOnce { done: Arc::clone(done) }),
        )),
        journal_fence_waits_out_stalls: true,
        journal,
        ..CoreConfig::default()
    };
    let engines = || {
        (
            sim_engine(),
            vec![(
                500.0,
                engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default()),
            )],
        )
    };

    // ---- run 1: a resting quote on `sim`, a position on each engine, a clean stop.
    let done = Arc::<AtomicBool>::default();
    let (primary, extras) = engines();
    let handle =
        spawn_core_multi(primary, extras, config(&done, Some(journal_at(&dir, 1 << 20, 1_000))));
    handle.tick_sender().quote(sim_quote(100.0, 1)).unwrap();
    let events = handle.event_sender();
    events.blocking_send(sim_bare_fill("t-sim", 1.0, 100.0)).unwrap();
    events.blocking_send(bare_fill_on("user", "ETHUSDT", "t-sim2", 2.0, 50.0)).unwrap();
    let snap = wait_for(&handle, "the quote and both positions", |s| {
        s.orders.len() == 1 && every_position(s).len() == 2
    });
    let order_client_id = snap.order_sessions.render(snap.orders[0].order_client_id);
    handle.shutdown_and_join();

    // ---- the boot restore.
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&dir, 1 << 20, 1_000)), &tmp, 42, &[])
            .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    assert_eq!(restore.restored_engines().len(), 2, "both engines' snapshots");
    assert_eq!(restore.order_client_id_session().map(|s| s.0.as_str()), Some("cafef00d"));
    let candidates = restore.journal_orders();
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    assert_eq!(restore.render(candidates[0].order_client_id), order_client_id);
    assert_eq!(candidates[0].mount_id.name(), mount_id_with(None, "sim", "BTCUSDT", "1m"));
    assert_eq!(candidates[0].price, Some(100.0));
    let line = restore.startup_note().expect("a journal is on");
    assert!(
        matches!(
            line,
            NoteCoreJournalRestore::StartedCounted {
                outcome: NoteCoreJournalOutcome::Full,
                counts: NoteCoreJournalCounts::Plain { engines: 2, orders: 1, .. },
                ..
            }
        ),
        "{line:?}"
    );

    // ---- run 2: a fresh core over the restore (no journal of its own; the restore is the subject).
    let done2 = Arc::new(AtomicBool::new(true));
    let mut config2 = config(&done2, None);
    restore.apply_to(&mut config2);
    let (primary, extras) = engines();
    let handle = spawn_core_multi(primary, extras, config2);
    handle.tick_sender().quote(sim_quote(100.0, 2)).unwrap();
    let snap = wait_for(&handle, "the restored positions", |s| every_position(s).len() == 2);
    let size_of = |venue: &str| {
        every_position(&snap)
            .into_iter()
            .find(|p| p.venue == venue)
            .map(|p| p.size)
            .unwrap_or_default()
    };
    assert_eq!(size_of("sim"), 1.0, "sim's position came back onto sim");
    assert_eq!(size_of("user"), 2.0, "sim2's onto sim2");
    assert_eq!(
        vike_execution::testing::said_note_in(
            &snap,
            NoteCoreJournalRestoreId::StartedCounted.word()
        ),
        [line.error_code()],
        "the restore says so on the ring: {:?}",
        snap.recent_events
    );
    handle.shutdown_and_join();
}

/// Decision 0169: an account STOPPED and STARTED again in one process leaves two engines under one route key
/// (the tombstone and the new one). The next boot must still restore the account: the journal's `Snapshot`
/// carries ONE engine for the key (the newest), or the restore sees "two carriers" and applies neither.
#[test]
fn a_stopped_then_restarted_account_is_restored_by_the_next_boot() {
    let dir = Scratch::reserved("boot-restore-stop-start");
    let tmp = Scratch::created("boot-restore-stop-start-tmp");
    let config = |journal: Option<JournalConfig>| CoreConfig {
        seed_cash: 1_000.0,
        clock: counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal,
        ..CoreConfig::default()
    };
    let second = || engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());

    // ---- run 1: sim2 joins, is stopped, starts again as a NEW engine, and takes a position.
    let handle =
        spawn_core_multi(sim_engine(), Vec::new(), config(Some(journal_at(&dir, 1 << 20, 1_000))));
    let events = handle.event_sender();
    events.add_account_engine(500.0, second()).unwrap();
    wait_for(&handle, "the first sim2 engine", |s| s.portfolio.venues.len() == 2);
    events
        .stop_account_engine(vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                "user",
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: None,
            reason: "account inactive".to_string(),
            block: Some(vike_model::ArmingBlock::AccountInactive),
            refusal_id: None,
        })
        .unwrap();
    wait_for(&handle, "the stop", |s| {
        let stopped = [
            vike_core::NoteCoreAccountId::Stopped,
            vike_core::NoteCoreAccountId::StoppedReconcileDropped,
        ];
        !vike_execution::testing::said_notes_in(s, &stopped.map(|id| id.word())).is_empty()
    });
    events.detach_account_engine(vike_execution::testing::account_key("user")).unwrap();
    events.add_account_engine(500.0, second()).unwrap();
    wait_for(&handle, "the second sim2 engine", |s| s.portfolio.venues.len() == 3);
    events
        .routed(vike_execution::testing::account_key("user"))
        .blocking_send(bare_fill_on("user", "ETHUSDT", "t-again", 2.0, 50.0))
        .unwrap();
    wait_for(&handle, "the new engine's position", |s| every_position(s).len() == 1);
    handle.shutdown_and_join();

    // ---- the boot restore: ONE snapshot for sim2.
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&dir, 1 << 20, 1_000)), &tmp, 42, &[])
            .expect("readable");
    let for_sim2 =
        restore.restored_engines().iter().filter(|e| e.venue == vike_model::Venue::User).count();
    assert_eq!(for_sim2, 1, "the tombstone is not journaled beside the engine that replaced it");

    // ---- run 2: the account's position comes back onto it.
    let mut config2 = config(None);
    restore.apply_to(&mut config2);
    let handle = spawn_core_multi(sim_engine(), vec![(500.0, second())], config2);
    handle.tick_sender().quote(sim_quote(100.0, 2)).unwrap(); // a publish
    let snap = wait_for(&handle, "the restored position", |s| every_position(s).len() == 1);
    assert_eq!(every_position(&snap)[0].size, 2.0, "sim2's position was restored onto sim2");
    handle.shutdown_and_join();
}

/// Owner 2026-11-15 ("1.a"): an account whose venue is NOT CONNECTED at the boot joins later, and gets the book the
/// boot would have restored: its position and its armed conditional are held while it waits (no `Snapshot` drops them:
/// a whole stop and boot in between), and put back on its engine when it joins, never as a fresh, empty account.
#[test]
fn an_account_that_waits_for_its_venue_at_the_boot_gets_its_journaled_book_when_it_joins() {
    let dir = Scratch::reserved("boot-restore-late-join");
    let tmp = Scratch::created("boot-restore-late-join-tmp");
    let config = |not_running: Vec<vike_execution::ArmingNotRunningView>| CoreConfig {
        seed_cash: 1_000.0,
        clock: counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(&dir, 1 << 20, 1_000)),
        not_running,
        ..CoreConfig::default()
    };
    let second = || engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
    let waits = || {
        vec![vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                "user",
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: None,
            reason: "adapter failed".to_string(),
            block: Some(vike_model::ArmingBlock::AdapterFailed),
            refusal_id: None,
        }]
    };
    let sim2_quote = |px: f64, ts: i64| vike_execution::QuoteUpdate {
        venue: vike_model::Venue::User,
        symbol: "ETHUSDT".into(),
        quote: vike_marketdata::TickQuote {
            timestamp: ts,
            local_timestamp: ts,
            bid: px,
            ask: px,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: "ETHUSDT".into(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    };
    let sim2_of = |s: &CoreSnapshot| -> (f64, usize) {
        let size = every_position(s).iter().find(|p| p.venue == "user").map_or(0.0, |p| p.size);
        (
            size,
            s.emulated_orders
                .iter()
                .filter(|o| o.venue == vike_model::Named::Known(Venue::User))
                .count(),
        )
    };

    // ---- run 1: both accounts run; sim2 holds a position and an armed stop.
    let handle = spawn_core_multi(sim_engine(), vec![(500.0, second())], config(Vec::new()));
    handle.tick_sender().quote(sim2_quote(50.0, 1)).unwrap();
    handle
        .event_sender()
        .routed(vike_execution::testing::account_key("user"))
        .blocking_send(bare_fill_on("user", "ETHUSDT", "t-late", 2.0, 50.0))
        .unwrap();
    wait_for(&handle, "sim2's position", |s| sim2_of(s).0 == 2.0);
    handle.send_command(Command::Order(OrderIntent::ArmConditional(
        vike_model::ConditionalIntent {
            venue: vike_model::Venue::User,
            symbol: "ETHUSDT".into(),
            side: -1,
            qty: 2.0,
            price: Some(40.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        },
    )));
    wait_for(&handle, "sim2's armed stop", |s| sim2_of(s) == (2.0, 1));
    handle.shutdown_and_join();

    // ---- run 2: sim2's venue is not connected; its book waits, and the stop is armed nowhere.
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&dir, 1 << 20, 1_000)), &tmp, 42, &[])
            .expect("readable");
    let mut config2 = config(waits());
    restore.apply_to(&mut config2);
    let handle = spawn_core_multi(sim_engine(), Vec::new(), config2);
    handle.tick_sender().quote(sim_quote(100.0, 2)).unwrap(); // a publish
    let snap = wait_for(&handle, "the boot's notes", |s| {
        said_of_user(s, NoteCoreRestoreId::EngineAwaitsAccount)
    });
    assert_eq!(sim2_of(&snap), (0.0, 0), "nothing of sim2 runs while it waits");
    handle.shutdown_and_join();

    // ---- run 3: still waiting at the boot (the Snapshot run 2 wrote kept the book), then it joins.
    // The composition root's restore steps run over sim2's book at its join, against its engine, as the assembly runs
    // them over a booted engine's (`CoreConfig::restored_engine_steps`: one path).
    static STEPS_OVER_SIM2: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn count_steps_over_sim2(
        snaps: &mut [vike_execution::EngineSnapshot],
        engines: &[&vike_execution::Engine<RecordingClient<OrderSessions>>],
    ) {
        if snaps.iter().any(|s| s.venue == vike_model::Venue::User)
            && engines.iter().any(|e| e.venue.word() == "user")
        {
            STEPS_OVER_SIM2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&dir, 1 << 20, 1_000)), &tmp, 43, &[])
            .expect("readable");
    let mut config3 = config(waits());
    restore.apply_to(&mut config3);
    config3.restored_engine_steps = Some(Box::new(
        count_steps_over_sim2
            as fn(
                &mut [vike_execution::EngineSnapshot],
                &[&vike_execution::Engine<RecordingClient<OrderSessions>>],
            ),
    ));
    let handle = spawn_core_multi(sim_engine(), Vec::new(), config3);
    handle.event_sender().add_account_engine(500.0, second()).unwrap();
    handle.tick_sender().quote(sim2_quote(50.0, 3)).unwrap(); // a publish
    let snap = wait_for(&handle, "sim2's book back on its engine", |s| sim2_of(s) == (2.0, 1));
    assert!(
        said_of_user(&snap, NoteCoreRestoreId::RestoredOnJoin),
        "the join says so: {:?}",
        snap.recent_notes
    );
    assert_eq!(
        STEPS_OVER_SIM2.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the steps ran once over sim2's book: at its join, not at the boot it was not booted at"
    );
    handle.shutdown_and_join();
}

/// Decision 0305's ruling 3: an account that did NOT START at the boot for a cause of its own (no credentials), with a
/// strategy mounted on it. The mount is bound to the account's PLACEHOLDER, whose EMPTY book is never journaled: every
/// `Snapshot` a boot that is still down writes keeps the account's REAL book as its restore base (in
/// `awaiting_engines`, never a placeholder in `engines`), a second such boot repeats the first, and once the account
/// starts its real book comes back on its engine and the mount follows it, never the placeholder's empty book.
#[test]
fn a_placeholder_never_replaces_the_restore_base_of_an_account_that_did_not_start() {
    struct Idle;
    impl vike_model::Strategy<vike_core::LiveBroker<'_>> for Idle {}

    let dir = Scratch::reserved("boot-restore-placeholder");
    let tmp = Scratch::created("boot-restore-placeholder-tmp");
    let config = |not_running: Vec<vike_execution::ArmingNotRunningView>| CoreConfig {
        seed_cash: 1_000.0,
        clock: counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(&dir, 1 << 20, 1_000)),
        strategy: Some(mount_of(vike_model::Venue::User, "ETHUSDT", "1m", Box::new(Idle))),
        not_running,
        ..CoreConfig::default()
    };
    let second = || engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
    let placeholder = || {
        vike_core::not_running_placeholder(
            RecordingClient::<OrderSessions>::default(),
            vike_execution::testing::account_key("user"),
            "ETHUSDT",
        )
    };
    let down = || {
        vec![vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                "user",
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: None,
            reason: "no credentials".to_string(),
            block: Some(vike_model::ArmingBlock::NoCredentials),
            refusal_id: None,
        }]
    };
    let sim2_size = |s: &CoreSnapshot| -> f64 {
        every_position(s).iter().find(|p| p.venue == "user").map_or(0.0, |p| p.size)
    };
    let book_size = |e: &vike_execution::EngineSnapshot| -> f64 {
        e.account.positions.iter().map(|(_, p)| p.size).sum()
    };

    // ---- run 1: both accounts run; sim2 holds a position.
    let handle = spawn_core_multi(sim_engine(), vec![(500.0, second())], config(Vec::new()));
    handle
        .event_sender()
        .routed(vike_execution::testing::account_key("user"))
        .blocking_send(bare_fill_on("user", "ETHUSDT", "t-own", 2.0, 50.0))
        .unwrap();
    wait_for(&handle, "sim2's position", |s| sim2_size(s) == 2.0);
    handle.shutdown_and_join();

    // ---- runs 2 and 3: sim2 does not start; its mount runs halted on the placeholder; the restore base holds.
    for seq in [42, 43] {
        let restore = restore_for_boot::<OrderSessions>(
            Some(&journal_at(&dir, 1 << 20, 1_000)),
            &tmp,
            seq,
            &[],
        )
        .expect("readable");
        let mut cfg = config(down());
        restore.apply_to(&mut cfg);
        let handle = spawn_core_multi(sim_engine(), vec![(0.0, placeholder())], cfg);
        handle.tick_sender().quote(sim_quote(100.0, 2)).unwrap(); // a publish
        let snap = wait_for(&handle, "the boot's notes", |s| {
            said_of_user(s, NoteCoreRestoreId::EngineAwaitsAccount)
        });
        assert_eq!(sim2_size(&snap), 0.0, "nothing of sim2 runs while it is down");
        let held =
            snap.portfolio.venues.iter().find(|v| {
                v.route_key == vike_execution::testing::account_key("user") && v.stand_in
            });
        let said = held.and_then(|v| v.trading_status).map(|t| (t.state(), t.cause()));
        let no_credentials =
            vike_model::TradingStatusCause::of_arming(vike_model::ArmingBlock::NoCredentials);
        assert!(no_credentials.is_some(), "the control: no credentials is a not-running reason");
        assert_eq!(
            said,
            Some((vike_model::TradingState::Halted, no_credentials)),
            "the mount's engine says why at once"
        );
        handle.shutdown_and_join();

        let recs = records(&dir);
        let (engines, awaiting) = recs
            .iter()
            .rev()
            .find_map(|r| match r {
                vike_journal::JournalRecord::Snapshot { engines, awaiting_engines, .. } => {
                    Some((engines.clone(), awaiting_engines.clone()))
                }
                _ => None,
            })
            .expect("the run wrote a Snapshot");
        assert!(
            engines.iter().all(|e| e.venue != vike_model::Venue::User),
            "no placeholder and no empty sim2 book is journaled as an engine: {:?}",
            engines.iter().map(|e| &e.route_key).collect::<Vec<_>>()
        );
        let base: Vec<f64> =
            awaiting.iter().filter(|e| e.venue == vike_model::Venue::User).map(book_size).collect();
        assert_eq!(base, [2.0], "run {seq}: sim2's restore base is its real book");
    }

    // ---- run 4: still down at the boot, then it starts: its real book is back, and the mount follows it.
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&dir, 1 << 20, 1_000)), &tmp, 44, &[])
            .expect("readable");
    let mut cfg = config(down());
    restore.apply_to(&mut cfg);
    let handle = spawn_core_multi(sim_engine(), vec![(0.0, placeholder())], cfg);
    handle.event_sender().add_account_engine(500.0, second()).unwrap();
    handle.tick_sender().quote(sim_quote(100.0, 3)).unwrap(); // a publish
    let snap = wait_for(&handle, "sim2's book back on its engine", |s| sim2_size(s) == 2.0);
    assert!(said_of_user(&snap, NoteCoreRestoreId::RestoredOnJoin), "{:?}", snap.recent_notes);
    let started = said_note_in(&snap, vike_core::NoteCoreAccountId::Started.word());
    let follow: Vec<_> = started.iter().filter_map(|n| param_text(n, "mounts")).collect();
    assert!(follow.iter().any(|m| m == "1"), "1 mount(s) follow it: {:?}", snap.recent_events);
    handle.shutdown_and_join();
}

/// The same, for the PRIMARY (engine 0): its snapshot is always journaled (the replay takes the first one
/// as the primary), so the journal holds two carriers of its key, both with an explicit key. The next boot
/// applies the newest.
#[test]
fn a_stopped_then_restarted_primary_is_restored_by_the_next_boot() {
    let dir = Scratch::reserved("boot-restore-primary-stop-start");
    let tmp = Scratch::created("boot-restore-primary-stop-start-tmp");
    let config = |journal: Option<JournalConfig>| CoreConfig {
        seed_cash: 1_000.0,
        clock: counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal,
        ..CoreConfig::default()
    };
    let handle =
        spawn_core_multi(sim_engine(), Vec::new(), config(Some(journal_at(&dir, 1 << 20, 1_000))));
    let events = handle.event_sender();
    events
        .stop_account_engine(vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                "sim",
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: None,
            reason: "account inactive".to_string(),
            block: Some(vike_model::ArmingBlock::AccountInactive),
            refusal_id: None,
        })
        .unwrap();
    wait_for(&handle, "the stop", |s| {
        let stopped = [
            vike_core::NoteCoreAccountId::Stopped,
            vike_core::NoteCoreAccountId::StoppedReconcileDropped,
        ];
        !vike_execution::testing::said_notes_in(s, &stopped.map(|id| id.word())).is_empty()
    });
    events.detach_account_engine(vike_execution::testing::account_key("sim")).unwrap();
    events.add_account_engine(500.0, sim_engine()).unwrap();
    wait_for(&handle, "the new engine", |s| s.portfolio.venues.len() == 2);
    events
        .routed(vike_execution::testing::account_key("sim"))
        .blocking_send(sim_bare_fill("t-again", 2.0, 100.0))
        .unwrap();
    wait_for(&handle, "the new engine's position", |s| every_position(s).len() == 1);
    handle.shutdown_and_join();

    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&dir, 1 << 20, 1_000)), &tmp, 42, &[])
            .expect("readable");
    let mut config2 = config(None);
    restore.apply_to(&mut config2);
    let handle = spawn_core_multi(sim_engine(), Vec::new(), config2);
    handle.tick_sender().quote(sim_quote(100.0, 2)).unwrap(); // a publish
    let snap = wait_for(&handle, "the restored position", |s| every_position(s).len() == 1);
    assert_eq!(every_position(&snap)[0].size, 2.0, "the primary's position was restored");
    handle.shutdown_and_join();
}
