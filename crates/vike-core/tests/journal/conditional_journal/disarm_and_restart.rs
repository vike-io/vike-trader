//! Arm ids across a restart, the journaled DISARM, and armed or disarmed books across a restart.

use vike_core::replay::{replay_offline, restore_from_journal};
use vike_core::{CoreConfig, spawn_core};
use vike_execution::recon::{ReconcileBalanceTolerance, ReconcilePolicy};
use vike_execution::testing::RecordingClient;
use vike_execution::{Command, Engine, ReconcileReports};
use vike_journal::JournalRecord;
use vike_model::Venue;
use vike_model::events::Event;
use vike_model::{ConditionalIntent, OrderIntent};
use vike_model::{OrderRequest, OrderType};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use super::support::{core_config, unique_dir};
use crate::kit::engines::sim_engine;
use crate::kit::events::{sim_bare_fill, sim_quote};
use crate::kit::journal::{key_text, records};
use vike_execution::testing::engine_on;

/// Arm one conditional, restart the core the way a real crash-restart does (restore the engine +
/// the ORDER CLIENT ID SESSION from the journal, then keep APPENDING to the same journal directory), arm
/// another — the two arm ids must differ.
///
/// This is the collision the arm-id doc used to deny: `arm_id` is `{order_client_id_session}a{arm_sequence}`, the
/// session is deliberately restored, and both runs write into ONE log — so a counter that restarts
/// at 0 re-emits `<same-session>a0`. Harmless while the id is diagnostic, NOT harmless in PR-2,
/// where `arm_id` is the disarm key and `ConditionalArms::disarm` drops EVERY match. The fix is
/// resuming the counter from `RestoredState::arm_sequence`; the second half of this test pins the
/// documented failure mode (restore the session but NOT the counter ⇒ ids collide), so the
/// "restore both or neither" contract is test-backed in both directions.
#[test]
fn arm_ids_do_not_collide_across_a_restart() {
    let ids_for = |resume_arm_sequence: bool| -> Vec<String> {
        let dir =
            unique_dir(if resume_arm_sequence { "arm-restart" } else { "arm-restart-noresume" });
        // Run 1: arm a stop that never fires, then shut down (the exit Snapshot is the restore base).
        let handle = spawn_core(sim_engine(), core_config(&dir));
        handle.event_sender().blocking_send(sim_bare_fill("t0", 1.0, 100.0)).unwrap();
        handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        })));
        handle.shutdown_and_join();

        // Restart: restore engine + order client id session (+ optionally the arm counter) onto the SAME dir.
        let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
            .unwrap()
            .expect("run 1 wrote a Snapshot");
        let config = CoreConfig {
            seed_cash: state.engines[0].equity_seed,
            order_client_id_session: Some((
                state.order_client_id_session.clone(),
                state.order_client_id_sequence,
            )),
            arm_sequence: if resume_arm_sequence { state.arm_sequence } else { 0 },
            ..core_config(&dir)
        };
        let engine2 = Engine::from_snapshot(
            &state.engines[0],
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        let handle = spawn_core(engine2, config);
        handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 2.0,
            price: Some(90.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        })));
        handle.shutdown_and_join();

        let ids: Vec<String> = records(&dir)
            .into_iter()
            .filter_map(|r| match r {
                JournalRecord::OrderEmulationArmed { arm_id, .. } => Some(key_text(arm_id)),
                _ => None,
            })
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        ids
    };

    let resumed = ids_for(true);
    assert_eq!(resumed.len(), 2, "one arm per run, both in the one appended-to journal");
    assert_ne!(
        resumed[0], resumed[1],
        "a restored order client id session + a resumed arm counter still yields DISTINCT arm ids"
    );

    let not_resumed = ids_for(false);
    assert_eq!(not_resumed.len(), 2);
    assert_eq!(
        not_resumed[0], not_resumed[1],
        "and this is WHY the counter must be resumed: restoring the session alone re-emits the id"
    );
}

/// Emulator PR-2 gate, disarm half: the `DisarmConditional` verb drops the arm live (the quote
/// that would have crossed it releases nothing), journals a `OrderEmulationDisarmed` record naming
/// the arm — and ONLY for the actual disarm, the unknown-id refusal writes nothing — and the
/// session still replays to a bit-identical `state_hash` (the disarm rides its own write-ahead
/// `Command`, so the replay core's book drops the same arm).
#[test]
fn the_disarm_is_journaled_and_the_session_replays() {
    let dir = unique_dir("disarm");
    let handle = spawn_core(sim_engine(), core_config(&dir));
    let sender = handle.event_sender();
    sender.blocking_send(sim_bare_fill("t0", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t1", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t2", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t3", 1.0, 100.0)).unwrap(); // 4th record -> cadence Snapshot (BASE)

    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: Some(95.0),
        trail: None,
        trigger_by: None,
        kind_terms: None,
        account: None,
    })));
    // an unknown id first: a loud no-op that must journal NOTHING
    handle.send_command(Command::Order(OrderIntent::DisarmConditional {
        arm_id: vike_order_sessions::test_support::key("cafef00da999"),
    }));
    // the real disarm: the session is pinned ("cafef00d") and this is its first arm -> a0
    handle.send_command(Command::Order(OrderIntent::DisarmConditional {
        arm_id: vike_order_sessions::test_support::key("cafef00da0"),
    }));
    handle.tick_sender().quote(sim_quote(94.0, 7)).unwrap(); // would have crossed the 95 stop
    handle.shutdown_and_join();

    let recs = records(&dir);
    let disarmed: Vec<_> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationDisarmed { arm_id, .. } => Some(key_text(*arm_id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        disarmed,
        vec!["cafef00da0"],
        "exactly ONE OrderEmulationDisarmed — the real disarm; the unknown-id refusal wrote nothing"
    );
    assert!(
        !recs.iter().any(|r| matches!(r, JournalRecord::OrderEmulationFire { .. })),
        "the disarmed conditional must NOT have fired on the crossing quote"
    );

    replay_offline::<OrderSessions>(&dir).expect("a disarm session must replay deterministically");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The restart sentinel, #460 half: a conditional disarmed before the crash/shutdown STAYS
/// disarmed after a crash-restart onto the same journal — re-feeding the crossing price into the
/// restored core releases nothing and appends no `OrderEmulationFire`. Since emulator PR-3 the
/// restart SEEDS the restored books (`RestoredState::order_emulation_arms` -> `CoreConfig::order_emulation_arms`),
/// so this now proves the restore fold consumed the `OrderEmulationDisarmed` record rather than
/// resurrecting the arm from its `OrderEmulationArmed` — and the restore-side assertion pins the
/// books coming back EMPTY.
#[test]
fn a_disarmed_conditional_stays_disarmed_across_a_restart() {
    let dir = unique_dir("disarm-restart");
    // Run 1: arm, then DISARM. (Quote first so the mark exists; fixed stops don't need it, but
    // the scenario mirrors the live shape.)
    let handle = spawn_core(sim_engine(), core_config(&dir));
    handle.tick_sender().quote(sim_quote(100.0, 1)).unwrap();
    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: Some(95.0),
        trail: None,
        trigger_by: None,
        kind_terms: None,
        account: None,
    })));
    handle.send_command(Command::Order(OrderIntent::DisarmConditional {
        arm_id: vike_order_sessions::test_support::key("cafef00da0"),
    }));
    handle.shutdown_and_join();

    // Restart the way a real crash-restart does: restore engine + order client id session + arm counter +
    // the conditional books, then keep APPENDING to the same journal directory.
    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("run 1 wrote a Snapshot");
    assert!(
        state.order_emulation_arms.is_empty(),
        "the disarmed arm must NOT come back in the restored books"
    );
    let config = CoreConfig {
        seed_cash: state.engines[0].equity_seed,
        order_client_id_session: Some((
            state.order_client_id_session.clone(),
            state.order_client_id_sequence,
        )),
        arm_sequence: state.arm_sequence,
        order_emulation_arms: state.order_emulation_arms.clone(),
        ..core_config(&dir)
    };
    let engine2 = Engine::from_snapshot(
        &state.engines[0],
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    let handle = spawn_core(engine2, config);
    handle.tick_sender().quote(sim_quote(94.0, 10)).unwrap(); // the price that would cross the stop
    handle.shutdown_and_join();

    let recs = records(&dir);
    assert!(
        recs.iter().any(|r| matches!(r, JournalRecord::OrderEmulationDisarmed { .. })),
        "precondition: run 1 really did disarm"
    );
    assert!(
        !recs.iter().any(|r| matches!(r, JournalRecord::OrderEmulationFire { .. })),
        "the disarmed conditional must stay disarmed across the restart — no fire, ever"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// THE emulator PR-3 gate — the sentinel above's other half, flipped from documenting the drop to
/// proving the restore: an armed fixed stop AND an armed trailing stop (whose extreme has MOVED
/// off its seed) survive a restart onto the same journal — both come back armed under their
/// original ids, the trailing extreme is the RATCHETED value (not the arm-time seed, and not
/// re-seeded from any post-restart mark), and the fires behave identically post-restore.
///
/// Discriminating price ladder: mark 100 -> arm trailing (seed 100, trail 5) -> quote 110
/// ratchets the extreme to 110 (trigger 105). After the restart, quote 106: NO fire under the
/// preserved extreme (106 > 105) — but a restore that re-seeded the extreme from the first
/// post-restart mark (106 -> trigger 101) or from the arm-time seed (100 -> trigger 95) would
/// ALSO not fire at the next quote 104, which the preserved extreme DOES (104 < 105). The fixed
/// stop then fires at 94, proving the whole book (not just one arm) re-armed.
#[test]
fn armed_conditionals_survive_a_restart_with_the_trailing_extreme_preserved() {
    let dir = unique_dir("rearm-restart");
    // Run 1: mark, arm a fixed sell-stop @95 (a0) + a trailing sell-stop trail 5 (a1, seed 100),
    // ratchet the trailing extreme to 110, shut down (the exit Snapshot captures the books).
    let handle = spawn_core(sim_engine(), core_config(&dir));
    handle.tick_sender().quote(sim_quote(100.0, 1)).unwrap();
    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: Some(95.0),
        trail: None,
        trigger_by: None,
        kind_terms: None,
        account: None,
    })));
    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 2.0,
        price: None,
        trail: Some(5.0),
        trigger_by: None,
        kind_terms: None,
        account: None,
    })));
    handle.tick_sender().quote(sim_quote(110.0, 2)).unwrap(); // ratchets a1's extreme 100 -> 110
    handle.shutdown_and_join();

    // Restore: BOTH arms come back, ids intact, the trailing extreme is the RATCHETED 110.
    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("run 1 wrote a Snapshot");
    assert_eq!(state.order_emulation_arms.len(), 2, "both arms restored");
    assert_eq!(key_text(state.order_emulation_arms[0].arm_id), "cafef00da0");
    assert_eq!(state.order_emulation_arms[0].terms.price, Some(95.0));
    assert_eq!(key_text(state.order_emulation_arms[1].arm_id), "cafef00da1");
    assert_eq!(state.order_emulation_arms[1].terms.trail, Some(5.0));
    assert_eq!(
        state.order_emulation_arms[1].terms.extreme,
        Some(110.0),
        "the Snapshot captured the RATCHETED extreme, not the arm-time seed (100)"
    );
    assert_eq!(state.arm_sequence, 2, "the counter resumes above both restored ids");

    // Run 2: restart with the restored books. 106 must NOT fire (preserved trigger 105); 104
    // fires the trailing arm; 94 fires the fixed stop.
    let config = CoreConfig {
        seed_cash: state.engines[0].equity_seed,
        order_client_id_session: Some((
            state.order_client_id_session.clone(),
            state.order_client_id_sequence,
        )),
        arm_sequence: state.arm_sequence,
        order_emulation_arms: state.order_emulation_arms.clone(),
        ..core_config(&dir)
    };
    let engine2 = Engine::from_snapshot(
        &state.engines[0],
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    let handle = spawn_core(engine2, config);
    handle.tick_sender().quote(sim_quote(106.0, 10)).unwrap(); // above trigger 105: must NOT fire
    handle.tick_sender().quote(sim_quote(104.0, 11)).unwrap(); // crosses 105: trailing (a1) fires
    handle.tick_sender().quote(sim_quote(94.0, 12)).unwrap(); // crosses 95: fixed (a0) fires
    handle.shutdown_and_join();

    let fired: Vec<_> = records(&dir)
        .into_iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationFire {
                arm_id,
                trigger_price: trigger_px,
                request: req,
                ..
            } => Some((arm_id, trigger_px, req.qty)),
            _ => None,
        })
        .collect();
    assert_eq!(fired.len(), 2, "both restored arms fired exactly once, nothing doubled");
    assert_eq!(
        key_text(fired[0].0),
        "cafef00da1",
        "the trailing arm fired FIRST — under its original id"
    );
    assert_eq!(
        fired[0].1, 104.0,
        "it fired on the 104 tick — only the preserved extreme (110 -> trigger 105) crosses \
         there; a re-seeded extreme (106 -> 101, or the seed 100 -> 95) would not have"
    );
    assert_eq!(fired[0].2, 2.0, "with its original qty");
    assert_eq!(key_text(fired[1].0), "cafef00da0", "the fixed stop fired under its original id");
    assert_eq!(fired[1].2, 1.0);
    let _ = std::fs::remove_dir_all(&dir);
}

// ── an operator's CORE-HELD reduce-only stop (a venue whose row refuses a reduce-only stop) ─────
// The venues below: polymarket (its row has no `stop` kind) and ig (`stop` is an entry kind only,
// `reduce_only_kinds: ["market"]`), the two rows the capability map sends down this path.

/// A bare fill on `venue` (the sim fill, re-addressed): +1 at 100.
fn held_venue_fill(venue: &str, tid: &str) -> Event {
    let mut event = sim_bare_fill(tid, 1.0, 100.0);
    if let Event::Fill(f) = &mut event {
        f.venue = vike_model::Venue::from_word(venue).expect("a venue word");
    }
    event
}

/// A `venue`/BTCUSDT quote at `px`.
fn held_venue_quote(venue: &str, px: f64, ts: i64) -> vike_execution::QuoteUpdate {
    let mut q = sim_quote(px, ts);
    q.venue = vike_model::Venue::from_word(venue).expect("a venue word");
    q
}

/// `submit <venue> BTCUSDT sell 5 --type stop --trigger 95 --reduce-only`, as the node receives it.
fn core_held_stop_submit(venue: &str) -> Command {
    Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 5.0,
        order_type: OrderType::Stop,
        trigger_price: Some(95.0),
        reduce_only: true,
        ..Default::default()
    })))
}

/// The profile's `guards.conditionals_on_ticks` is OFF here, on purpose: a core-held stop switches the
/// tick lane on for itself, and that must hold through the journal and a restart too.
fn core_held_config(dir: &std::path::Path) -> CoreConfig {
    CoreConfig { conditionals_on_ticks: false, ..core_config(dir) }
}

/// The first reconcile pass of `venue`'s one account: an empty report under `quarantine`, which is all the
/// hold on a restored core-held stop asks of a pass (that it LANDED).
fn first_pass(venue: &str) -> Command {
    Command::ReconcileReports(Box::new(ReconcileReports {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        since: 0,
        orders: Vec::new(),
        fills: Vec::new(),
        positions: Vec::new(),
        policy: ReconcilePolicy::default(),
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }))
}

/// **ARMED, JOURNALED, REPLAYED, RESTORED, FIRED CAPPED.** Four warm-up fills (the 4th trips the cadence
/// `Snapshot` = the replay BASE) leave +4; the operator's reduce-only stop for 5 is HELD (a
/// `OrderEmulationArmed` carrying the flag, no `MintedSubmit`: nothing was minted or refused) and the
/// session replays to a bit-identical fence. A restart from the `Snapshot` puts the arm back WITH its flag
/// (a single-account box: no route key, no mount), and the crossing quote fires a market of the 4 the
/// book holds, not the 5 it was armed for, `reduce_only`, under the arm's own id. Run for each row the
/// capability map sends here: polymarket (no `stop` kind) and ig (`stop` is an entry kind only).
fn core_held_stop_replays_restarts_and_fires_capped(venue: Venue) {
    let dir = unique_dir(&format!("core-held-restart-{venue}"));
    let held_venue = || engine_on(venue, "BTCUSDT", RecordingClient::<OrderSessions>::default());

    let handle = spawn_core(held_venue(), core_held_config(&dir));
    let sender = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(held_venue_fill(venue.word(), tid)).unwrap();
    }
    handle.send_command(core_held_stop_submit(venue.word()));
    handle.shutdown_and_join();

    let recs = records(&dir);
    let armed: Vec<_> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationArmed { arm_id, resolved, .. } => Some((arm_id, resolved)),
            _ => None,
        })
        .collect();
    assert_eq!(armed.len(), 1, "the submit was ARMED, once");
    assert!(armed[0].1.reduce_only, "…as a reduce-only arm");
    assert_eq!((armed[0].1.side, armed[0].1.qty, armed[0].1.price), (-1, 5.0, Some(95.0)));
    assert!(
        !recs.iter().any(|r| matches!(r, JournalRecord::MintedSubmit { .. })),
        "nothing was minted: it was held, not refused"
    );
    replay_offline::<OrderSessions>(&dir)
        .expect("the session replays: the arm is a function of the journaled submit");

    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("the exit Snapshot");
    assert_eq!(state.order_emulation_arms.len(), 1, "the arm is in the restored books");
    assert!(
        state.order_emulation_arms[0].terms.reduce_only,
        "…with its flag: the Snapshot carries it"
    );

    let config = CoreConfig {
        seed_cash: state.engines[0].equity_seed,
        order_client_id_session: Some((
            state.order_client_id_session.clone(),
            state.order_client_id_sequence,
        )),
        arm_sequence: state.arm_sequence,
        order_emulation_arms: state.order_emulation_arms.clone(),
        ..core_held_config(&dir)
    };
    let engine2 = Engine::from_snapshot(
        &state.engines[0],
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    let handle = spawn_core(engine2, config);
    // A restored core-held stop is HELD until its account's first reconcile pass (`held_until_the_first_pass`
    // pins the hold): the pass goes in first, so the crossing below fires.
    handle.send_command(first_pass(venue.word()));
    handle.tick_sender().quote(held_venue_quote(venue.word(), 96.0, 30)).unwrap(); // above: nothing
    handle.tick_sender().quote(held_venue_quote(venue.word(), 94.0, 31)).unwrap(); // crosses it
    handle.shutdown_and_join();

    let fired: Vec<_> = records(&dir)
        .into_iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationFire { arm_id, request: req, .. } => Some((arm_id, req)),
            _ => None,
        })
        .collect();
    assert_eq!(fired.len(), 1, "the restored stop fired exactly once");
    assert_eq!(fired[0].0, *armed[0].0, "under its original id");
    let req = &fired[0].1;
    assert_eq!(
        (req.side, req.qty, req.reduce_only, &req.order_type),
        (-1, 4.0, true, &OrderType::Market),
        "capped to the restored +4 position, reduce-only"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A RESTORED core-held stop is HELD until its account's first reconcile pass, through a real restart.** Run 1
/// arms it over +4 and shuts down. Run 2 restores it and is crossed by a quote with NO pass: no
/// `OrderEmulationFire` is journaled and the exit `Snapshot` still carries the stop (a held stop is not a dropped one).
/// Run 3 restores that `Snapshot`, hears the account's first pass and the same crossing: it fires once, capped.
#[test]
fn a_restored_core_held_stop_is_held_until_its_accounts_first_pass() {
    let venue = "polymarket";
    let dir = unique_dir("core-held-held");
    let held_venue = || {
        engine_on(
            vike_model::Venue::from_word(venue).expect("a venue word"),
            "BTCUSDT",
            RecordingClient::<OrderSessions>::default(),
        )
    };

    let handle = spawn_core(held_venue(), core_held_config(&dir));
    let sender = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(held_venue_fill(venue, tid)).unwrap();
    }
    handle.send_command(core_held_stop_submit(venue));
    handle.shutdown_and_join();

    // One restart: restore the books from the journal and run `drive` on the new core.
    let restart = |drive: &dyn Fn(&vike_core::CoreHandle)| {
        let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
            .unwrap()
            .expect("the exit Snapshot");
        let config = CoreConfig {
            seed_cash: state.engines[0].equity_seed,
            order_client_id_session: Some((
                state.order_client_id_session.clone(),
                state.order_client_id_sequence,
            )),
            arm_sequence: state.arm_sequence,
            order_emulation_arms: state.order_emulation_arms.clone(),
            ..core_held_config(&dir)
        };
        let engine = Engine::from_snapshot(
            &state.engines[0],
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        let handle = spawn_core(engine, config);
        drive(&handle);
        handle.shutdown_and_join();
    };
    let fires = || {
        records(&dir)
            .into_iter()
            .filter(|r| matches!(r, JournalRecord::OrderEmulationFire { .. }))
            .count()
    };

    restart(&|h| h.tick_sender().quote(held_venue_quote(venue, 94.0, 31)).unwrap());
    assert_eq!(fires(), 0, "crossed before the account's first pass: HELD, nothing fired");
    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("the exit Snapshot");
    assert_eq!(state.order_emulation_arms.len(), 1, "…and the stop is still armed in the Snapshot");
    assert!(state.order_emulation_arms[0].terms.reduce_only);

    restart(&|h| {
        h.send_command(first_pass(venue));
        h.tick_sender().quote(held_venue_quote(venue, 94.0, 32)).unwrap();
    });
    assert_eq!(fires(), 1, "after the pass the same crossing fires, once");
    let _ = std::fs::remove_dir_all(&dir);
}

/// **The operator's explicit id stays beside a core-held stop's arm through the journal** (decision 0207's
/// amendment of 2026-11-26, option Б). Run 1 arms the stop under `opstop1` and retries the same command: the retry is
/// refused, so ONE `OrderEmulationArmed` carries the id, the session replays (the refusal is a function of the
/// journal) and the exit `Snapshot` carries the id too. Run 2 restores it: a repeat is refused again and
/// `cancel opstop1` disarms the stop.
#[test]
fn a_core_held_stops_operator_id_survives_the_journal_and_a_restart() {
    let venue = "polymarket";
    let dir = unique_dir("core-held-named");
    let named = || {
        let Command::Order(OrderIntent::Submit(mut req)) = core_held_stop_submit(venue) else {
            unreachable!("a submit")
        };
        req.order_client_id = key("opstop1");
        Command::Order(OrderIntent::Submit(req))
    };
    let armed = || -> Vec<Option<vike_model::orders::client_id::OrderIdKey>> {
        records(&dir)
            .into_iter()
            .filter_map(|r| match r {
                JournalRecord::OrderEmulationArmed { resolved, .. } => {
                    Some(resolved.order_client_id)
                }
                _ => None,
            })
            .collect()
    };

    let handle = spawn_core(
        engine_on(
            vike_model::Venue::from_word(venue).expect("a venue word"),
            "BTCUSDT",
            RecordingClient::<OrderSessions>::default(),
        ),
        core_held_config(&dir),
    );
    handle.send_command(named());
    handle.send_command(named());
    handle.shutdown_and_join();

    assert_eq!(armed(), vec![Some(key("opstop1"))], "one arm, the retry refused");
    replay_offline::<OrderSessions>(&dir)
        .expect("the session replays: the retry's refusal is the journal's");
    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("the exit Snapshot");
    assert_eq!(state.order_emulation_arms.len(), 1);
    assert_eq!(
        state.order_emulation_arms[0].terms.order_client_id.map(key_text).as_deref(),
        Some("opstop1"),
        "the Snapshot carries the operator's id beside the arm id"
    );

    let config = CoreConfig {
        seed_cash: state.engines[0].equity_seed,
        order_client_id_session: Some((
            state.order_client_id_session.clone(),
            state.order_client_id_sequence,
        )),
        arm_sequence: state.arm_sequence,
        order_emulation_arms: state.order_emulation_arms.clone(),
        ..core_held_config(&dir)
    };
    let handle = spawn_core(
        Engine::from_snapshot(
            &state.engines[0],
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores"),
        config,
    );
    handle.send_command(named());
    handle.send_command(Command::Order(OrderIntent::Cancel(
        vike_order_sessions::test_support::key("opstop1"),
    )));
    handle.shutdown_and_join();

    assert_eq!(armed().len(), 1, "the restored core refused the repeat too");
    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("the exit Snapshot");
    assert!(state.order_emulation_arms.is_empty(), "`cancel opstop1` disarmed the restored stop");
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A FIRED core-held stop's operator id stays spent, live and in the journal** (decision 0207's amendment of
/// 2026-11-26): the stop is armed under `opstop1` over a position and fires; a plain order under `opstop1` is then
/// refused and one under a new id placed. The session replays (`replay_offline`: the same hash, so the refold refused
/// what the live core refused and placed what it placed), the exit `Snapshot` carries the id in its late-retry memory
/// (a refold from it refuses the id too), and its book holds the new order and no order under `opstop1`.
///
/// ⚠ KILL PROOF: free the operator's id at the fire (the arm's tie alone) and the live core places the plain
/// `opstop1` while the refold, whose arm a fire record never took out, refuses it: a hash mismatch.
#[test]
fn a_fired_core_held_stops_operator_id_stays_spent_through_the_journal() {
    let venue = "polymarket";
    let dir = unique_dir("core-held-named-fired");
    let plain = |order_client_id: &str| {
        Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::from_word(venue).expect("a venue word"),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: OrderType::Limit,
            price: Some(90.0),
            ..Default::default()
        })))
    };
    let handle = spawn_core(
        engine_on(
            vike_model::Venue::from_word(venue).expect("a venue word"),
            "BTCUSDT",
            RecordingClient::<OrderSessions>::default(),
        ),
        core_held_config(&dir),
    );
    let sender = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(held_venue_fill(venue, tid)).unwrap();
    }
    let Command::Order(OrderIntent::Submit(mut stop)) = core_held_stop_submit(venue) else {
        unreachable!("a submit")
    };
    stop.order_client_id = key("opstop1");
    handle.send_command(Command::Order(OrderIntent::Submit(stop)));
    crate::kit::handle::wait_for(&handle, "the stop armed", |s| s.core_held_stops.len() == 1);
    handle.tick_sender().quote(held_venue_quote(venue, 94.0, 31)).unwrap();
    crate::kit::handle::wait_for(&handle, "the stop fired", |s| s.core_held_stops.is_empty());
    handle.send_command(plain("opstop1"));
    handle.send_command(plain("fresh1"));
    handle.shutdown_and_join();

    let recs = records(&dir);
    assert!(
        recs.iter().any(|r| matches!(r, JournalRecord::OrderEmulationFire { .. })),
        "premise: fired"
    );
    replay_offline::<OrderSessions>(&dir)
        .expect("the session replays: the refold refuses what the live core refused");
    let Some(JournalRecord::Snapshot { recent_order_client_ids, engines, .. }) =
        recs.iter().rev().find(|r| matches!(r, JournalRecord::Snapshot { .. }))
    else {
        unreachable!("an exit Snapshot")
    };
    assert!(
        recent_order_client_ids
            .iter()
            .any(|&(id, _)| id == vike_order_sessions::test_support::key("opstop1")),
        "the spent id rides the Snapshot's memory: {recent_order_client_ids:?}"
    );
    let ids: Vec<&str> = engines[0].registry.iter().map(|(id, _)| id.as_str()).collect();
    assert!(ids.contains(&"fresh1"), "the new order is in the book: {ids:?}");
    assert!(!ids.contains(&"opstop1"), "no order took the stop's id: {ids:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_core_held_stop_replays_survives_a_restart_and_fires_capped_to_the_position() {
    core_held_stop_replays_restarts_and_fires_capped(Venue::Polymarket);
}

/// **IG's reduce-only stop takes the same road**: it is armed (not refused as `REDUCE_ONLY_UNSUPPORTED`),
/// journaled with the flag, replayed, restored with its flag and fired as a reduce-only market capped to
/// the restored position.
#[test]
fn an_igs_core_held_stop_replays_survives_a_restart_and_fires_capped_to_the_position() {
    core_held_stop_replays_restarts_and_fires_capped(Venue::Ig);
}

/// **A FIRED core-held stop replays deterministically**: the journaled fire carries the CAPPED request
/// and the flag, so the replay core re-applies exactly that market and never re-evaluates a trigger.
#[test]
fn a_fired_core_held_stop_replays_deterministically() {
    let dir = unique_dir("core-held-fire");
    let handle = spawn_core(
        engine_on(Venue::Polymarket, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        core_held_config(&dir),
    );
    let sender = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(held_venue_fill("polymarket", tid)).unwrap();
    }
    handle.send_command(core_held_stop_submit("polymarket"));
    handle.tick_sender().quote(held_venue_quote("polymarket", 96.0, 5)).unwrap(); // no fire
    handle.tick_sender().quote(held_venue_quote("polymarket", 94.0, 6)).unwrap(); // FIRE
    handle.shutdown_and_join();

    let fired: Vec<_> = records(&dir)
        .into_iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationFire { request: req, .. } => Some(req),
            _ => None,
        })
        .collect();
    assert_eq!(fired.len(), 1, "the 94 tick fired it once, with the tick lane OFF in the profile");
    assert_eq!((fired[0].qty, fired[0].reduce_only), (4.0, true));
    replay_offline::<OrderSessions>(&dir).expect("a fired core-held stop must replay");
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A DROPPED core-held fire replays too**: a BUY stop on a long book would ADD to it, so when the tick
/// crosses it the core sends NOTHING and journals a bare `OrderEmulationDisarmed` (no write-ahead `Command`
/// behind it, unlike a disarm the operator asked for). The record fold removes the arm, so the books the
/// fence compares are empty on both sides and a restart restores no arm; no `OrderEmulationFire` exists.
#[test]
fn a_dropped_core_held_fire_journals_a_disarm_and_the_session_replays() {
    let dir = unique_dir("core-held-drop");
    let handle = spawn_core(
        engine_on(Venue::Polymarket, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        core_held_config(&dir),
    );
    let sender = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(held_venue_fill("polymarket", tid)).unwrap();
    }
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        venue: vike_model::Venue::Polymarket,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 5.0,
        order_type: OrderType::Stop,
        trigger_price: Some(105.0),
        reduce_only: true,
        ..Default::default()
    }))));
    handle.tick_sender().quote(held_venue_quote("polymarket", 100.0, 5)).unwrap(); // below: nothing
    handle.tick_sender().quote(held_venue_quote("polymarket", 106.0, 6)).unwrap(); // DROPPED
    handle.shutdown_and_join();

    let recs = records(&dir);
    let armed: Vec<&vike_model::orders::client_id::OrderIdKey> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationArmed { arm_id, .. } => Some(arm_id),
            _ => None,
        })
        .collect();
    let disarmed: Vec<&vike_model::orders::client_id::OrderIdKey> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationDisarmed { arm_id, .. } => Some(arm_id),
            _ => None,
        })
        .collect();
    assert_eq!(armed.len(), 1, "the BUY stop was armed, once");
    assert_eq!(disarmed, armed, "the dropped fire journaled the disarm of that very arm");
    assert!(
        !recs.iter().any(|r| matches!(r, JournalRecord::OrderEmulationFire { .. })),
        "nothing was fired: no order was sent"
    );
    replay_offline::<OrderSessions>(&dir)
        .expect("a session with a dropped core-held fire must replay");
    let state = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("the exit Snapshot");
    assert!(
        state.order_emulation_arms.is_empty(),
        "a restart restores no arm: it cannot be resurrected"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
