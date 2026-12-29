//! A refused leg, request or verb, the journaled steps, a cancel of the ask, a restart between waves.

use super::*;
use crate::runtime::core_thread::RARE_FILED_REBALANCE;

/// **A leg the mount did not declare refuses the WHOLE rebalance** (spec row 14), heard as one `Denied` in
/// `BrokenRebalance`'s word under its id; nothing is sent and the book holds nothing. The door gives XRPUSDT, a
/// symbol the mount does not trade, its own id outside the universe (`OrderBroker::symbol`), named by its text.
#[test]
fn an_undeclared_leg_refuses_the_whole_rebalance() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.01), ("XRPUSDT", 0.02)]);
    assert!(d.c.cold.rebalances.is_empty());
    d.boundary();
    assert_eq!(
        d.heard("rb"),
        vec![Desk::broken(vike_execution::rebalance::RebalanceBroken::Undeclared {
            leg: vike_marketdata::Symbol::new("XRPUSDT"),
        })]
    );
    assert_eq!(d.sent().len(), before);
}

/// **A request the law's plan refuses is refused at the DRAIN** (spec §3.1: before anything is minted or journaled),
/// so only a request the law takes reaches the journal and the book: a leg named twice is one `Denied` in
/// `BrokenRebalance`'s word, heard before any boundary.
#[test]
fn a_broken_request_is_refused_at_the_drain_and_never_reaches_the_book() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.rebalance("rb", &[(BTC, 0.1), (BTC, 0.2)]);
    assert!(d.c.cold.rebalances.is_empty(), "nothing filed");
    assert_eq!(
        d.heard("rb"),
        vec![Desk::broken(vike_execution::rebalance::RebalanceBroken::DuplicateLeg {
            leg: vike_marketdata::Symbol::new(BTC),
        })]
    );
    d.boundary();
    assert_eq!(d.heard("rb").len(), 1, "and nothing more");
}

/// **A rebalance a command carries is refused** (v1 builds no door verb for one), and a `Pending` mount's is
/// dropped with the rest of its output (spec row 22): neither reaches the book.
#[test]
fn a_commanded_rebalance_is_refused_and_a_pending_mounts_is_dropped() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    let _ = d.c.apply_intent(OrderIntent::Rebalance(Box::new(request("rb", &[(BTC, 0.5)]))), 0);
    assert!(d.c.cold.rebalances.is_empty());
    d.boundary();
    // a command's rebalance carries no strategy's id: nothing is heard at all
    assert!(d.heard.lock().unwrap().is_empty() && d.sent().is_empty());

    let mut d = desk(10_000.0, false, CoreConfig { readiness_gate: true, ..CoreConfig::default() });
    assert_eq!(d.c.hot.mount_states[0], MountState::Pending);
    d.rebalance("rb", &[(BTC, 0.5)]);
    assert!(d.c.cold.rebalances.is_empty(), "the drain dropped it");
    d.boundary();
    assert!(d.heard.lock().unwrap().is_empty() && d.sent().is_empty());
}

/// **Each step is journaled write-ahead of the children it releases, and a crash between the waves sends no
/// increase** (spec §3.2, §3.3, ruling 2): the strategy's `StrategySubmit { Rebalance }` from its drain, then the law's
/// `Command::Rebalance` state step, then the reduction's own `StrategySubmit` and `MintedSubmit`. A core restored from
/// that journal (a crash: no exit `Snapshot`) holds the law between its waves and sends no increase. With no ownership
/// line (this core keeps none) the restart files no child's id, and the law finds the reduction it restored by the
/// order client id its `Children` step named, so it waits for a reconcile pass to judge that child first
/// (`a_restart_between_the_waves_waits_for_its_reductions_by_their_ids`).
#[test]
fn each_step_is_journaled_ahead_of_its_children_and_a_restart_between_the_waves_sends_no_increase()
{
    use vike_journal::{JournalFileConfig, JournalRecord};
    let dir = crate::scratch::Scratch::reserved("rebalance-journal");
    let tmp = crate::scratch::Scratch::created("rebalance-journal-tmp");
    let journaled = CoreConfig {
        journal: Some(crate::runtime::JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        journal_fence_waits_out_stalls: true,
        ..CoreConfig::default()
    };
    let mut d = desk(10_000.0, false, journaled);
    d.c.write_snap(1);
    d.hold("", 2.0, 100.0);
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let child = d.id("BTCUSDT/rb");
    let rb = d.sid("rb");
    d.ack(&child);
    crate::testkit::waiting_out_stalls(|| d.c.cold.journal.get_mut().expect("journal").flush())
        .expect("flushed");
    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("readable");
    let at = |what: &dyn Fn(&JournalRecord) -> bool| {
        records.iter().position(what).unwrap_or_else(|| panic!("a record is missing: {records:?}"))
    };
    let asked = at(
        &|r| matches!(r, JournalRecord::StrategySubmit { intent: OrderIntent::Rebalance(q), .. } if q.id == Some(rb)),
    );
    let stepped = at(&|r| {
        matches!(r, JournalRecord::Command { message: Ingest::Command(Command::Rebalance(s)), .. }
            if matches!(s.verb, vike_execution::RebalanceVerb::State(_)))
    });
    let placed = at(
        &|r| matches!(r, JournalRecord::StrategySubmit { intent: OrderIntent::Submit(q), .. } if q.reduce_only),
    );
    let minted = at(
        &|r| matches!(r, JournalRecord::MintedSubmit { request, .. } if request.order_client_id == vike_order_sessions::test_support::key(child.as_str())),
    );
    let named = at(&|r| {
        matches!(r, JournalRecord::Command { message: Ingest::Command(Command::Rebalance(s)), .. }
            if matches!(&s.verb, vike_execution::RebalanceVerb::Children(c)
                if c.iter().any(|k| k.order_client_id == vike_order_sessions::test_support::key(child.as_str()))))
    });
    assert!(
        asked < stepped && stepped < placed && placed < minted && minted < named,
        "{asked} {stepped} {placed} {minted} {named}"
    );
    drop(d);

    let mut config = CoreConfig::default();
    let journal = crate::runtime::JournalConfig::at(dir.to_path_buf());
    crate::replay::restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal),
        &tmp,
        0,
        &[],
    )
    .expect("readable")
    .apply_to(&mut config);
    assert_eq!(config.rebalances.len(), 1, "the book the tail's steps left");
    let mut d = desk(10_000.0, false, config);
    d.name("rb", rb);
    d.boundary();
    d.boundary();
    assert!(d.heard("rb").is_empty(), "it waits for the reduction the last session left working");
    assert!(d.sent_on(SOL, 0).is_empty(), "no increase on a plan made before the restart");
}

/// **A request its boundary refuses or drops is ENDED in the journal**, so a restart never files it again, and its
/// strategy hears exactly one terminal: the drain passed it (the plan held on the book then), the book moved before
/// the boundary (a mark that leaves no equity), so the boundary refuses it (`Denied { BrokenRebalance }`, once, and an
/// end step under its id that tells nothing more); a request whose mount is unmounted before its boundary is dropped
/// the same way, heard by nobody.
#[test]
fn a_request_its_boundary_refuses_or_drops_is_ended_in_the_journal() {
    use vike_journal::{JournalFileConfig, JournalRecord};
    for unmount in [false, true] {
        let dir = crate::scratch::Scratch::reserved("rebalance-boundary-refusal");
        let tmp = crate::scratch::Scratch::created("rebalance-boundary-refusal-tmp");
        let journaled = CoreConfig {
            journal: Some(crate::runtime::JournalConfig {
                dir: dir.to_path_buf(),
                file: JournalFileConfig::default(),
                snapshot_every: u64::MAX,
            }),
            journal_fence_waits_out_stalls: true,
            ..CoreConfig::default()
        };
        let mut d = desk(100.0, false, journaled);
        d.c.write_snap(1);
        d.hold("", 2.0, 100.0);
        d.rebalance("rb", &[(BTC, 0.5)]);
        let rb = Some(d.sid("rb"));
        assert_eq!(d.c.cold.rebalances.len(), 1, "{unmount}: the drain took it");
        if unmount {
            d.c.unmount_strategy_runtime("rb", vike_model::UnmountPosition::Keep);
        } else {
            d.c.hot.engine.price_board.set_mark(vike_model::InstrumentKey::new(V, BTC), 1.0, 0);
        }
        d.boundary();
        assert!(d.c.cold.rebalances.is_empty(), "{unmount}: nothing works");
        if !unmount {
            assert_eq!(
                d.heard("rb"),
                vec![Desk::broken(vike_execution::rebalance::RebalanceBroken::NoEquity)],
                "one terminal, the refusal"
            );
        }
        crate::testkit::waiting_out_stalls(|| d.c.cold.journal.get_mut().expect("journal").flush())
            .expect("flushed");
        let records =
            vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
                .expect("readable");
        assert!(
            records.iter().any(|r| matches!(r, JournalRecord::Command {
                message: Ingest::Command(Command::Rebalance(s)), ..
            } if s.id == rb && matches!(s.verb, vike_execution::RebalanceVerb::End(
                vike_execution::rebalance::RebalanceEnd::Canceled {
                    cause: CancelCause::Node,
                    error: Some(_),
                }
            )))),
            "{unmount}: its end is journaled, the node's, with its error"
        );
        drop(d);
        let mut config = CoreConfig::default();
        let journal = crate::runtime::JournalConfig::at(dir.to_path_buf());
        crate::replay::restore_for_boot::<vike_order_sessions::OrderSessions>(
            Some(&journal),
            &tmp,
            0,
            &[],
        )
        .expect("readable")
        .apply_to(&mut config);
        assert!(config.rebalances.is_empty(), "{unmount}: the restore files nothing");
    }
}

/// **A modify of a rebalance's child is refused, by its id and by its order client id, and the child keeps its terms**
/// (the owner's ruling of 2026-11-30, (а)): the strategy's modify of a working reduction by its id, and an operator's
/// of the same order by its order client id, are each heard as ONE `ModifyDenied` in `RefusalOrderDenial::RebalanceChild`'s
/// words under the child's id; nothing reaches the venue, and the rebalance goes on: the reduction fills and the
/// increase leaves. A modify of the strategy's own order beside it is the venue's, as ever.
#[test]
fn a_modify_of_a_child_is_refused_by_its_id_and_by_its_order_client_id() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let child = d.id("BTCUSDT/rb");
    d.ack(&child);
    let child_id = d.sid("BTCUSDT/rb");
    d.hook(move |b| OrderBroker::modify(b, child_id, Some(0.5), None, None));
    let id = child.clone();
    let operator = OrderIntent::Modify {
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        new_qty: Some(0.25),
        new_price: None,
        new_trigger_price: None,
    };
    let _ = d.c.handle(Ingest::Command(Command::Order(operator)));
    d.c.dispatch_applied_fills();
    let denial = RefusalOrderDenial::RebalanceChild;
    let refused = OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    let heard = d.heard("BTCUSDT/rb");
    assert_eq!(heard.iter().filter(|k| **k == refused).count(), 2, "{heard:?}");
    let reached = |d: &Desk| d.c.hot.engine.client.modifies.len() + d.c.cold.modifies.len();
    assert_eq!(reached(&d), 0, "nothing reached the venue");
    // the child kept its terms: it fills whole, and the increase follows at the next boundary
    let before = d.sent().len();
    d.fill(&child, (BTC, -1, 1.0, 100.0), true);
    d.boundary();
    assert_eq!(d.sent_on(SOL, before).len(), 1, "the increase left: {:?}", d.sent());
    // the strategy's own order is no child: its modify reaches the venue
    d.hold(ETH, 1.0, 10.0);
    d.placing("own", |b| {
        let eth = OrderBroker::symbol(b, ETH).expect("a declared leg");
        OrderBroker::place(b, eth, "own", -1, 1.0, OrderPlacement::Limit { price: 50.0 }, false)
    });
    let own = d.id("own");
    d.ack(&own);
    let own_id = d.sid("own");
    d.hook(move |b| OrderBroker::modify(b, own_id, Some(0.5), None, None));
    assert_eq!(reached(&d), 1, "the strategy's own order took the modify path");
}

/// **An operator's modify of a rebalance's ENDED child is answered once** (review round 12's M-1,
/// `CoreThread::apply_answers_ended_modify`): the reduction filled and the rebalance waits for its boundary, and the
/// ring says the modify ONCE, the apply's `OrderModifyRejected` in `RefusalOrderDenial::RebalanceChild`'s words.
/// Before, the unheld modify's report also said `ReplaceNotResting` of the ended child.
#[test]
fn an_operators_modify_of_an_ended_child_is_answered_once() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let child = d.id("BTCUSDT/rb");
    d.ack(&child);
    d.fill(&child, (BTC, -1, 1.0, 100.0), true);
    assert!(!d.c.cold.rebalances.is_empty(), "PREMISE: the rebalance waits for its boundary");
    let operator = OrderIntent::Modify {
        order_client_id: vike_order_sessions::test_support::key(child.as_str()),
        new_qty: Some(0.25),
        new_price: None,
        new_trigger_price: None,
    };
    let _ = d.c.handle(Ingest::Command(Command::Order(operator)));
    d.c.drain_delivered();
    let lines = crate::runtime::test_support::twin_errors(
        &d.c,
        vike_model::events::EventKind::OrderModifyRejected,
    );
    assert_eq!(
        lines,
        [Some(RefusalOrderDenial::RebalanceChild.error_code())],
        "said once, as the rebalance's child"
    );
}

/// **A cancel by id of a rebalance asked but not yet accepted ENDS it** (spec row 17): in the hook that asked it, the
/// strategy cancels the id its ask answered; the boundary ends it instead of accepting it, heard ONCE as `Canceled`
/// by its user, its end journaled (`CancelCause::User`, no error), nothing of it sent. Its ask still replaced the
/// rebalance in flight, which ended first, by its user too (ruling 3, as the simulator's boundary replaces it).
#[test]
fn a_cancel_of_an_asked_rebalance_ends_it_and_sends_nothing() {
    use vike_journal::{JournalFileConfig, JournalRecord};
    let dir = crate::scratch::Scratch::reserved("rebalance-asked-cancel");
    let journaled = CoreConfig {
        journal: Some(crate::runtime::JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        journal_fence_waits_out_stalls: true,
        ..CoreConfig::default()
    };
    let mut d = desk(10_000.0, false, journaled);
    d.c.write_snap(1);
    d.hold("", 2.0, 100.0);
    d.rebalance("old", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let old_child = d.id("BTCUSDT/old");
    d.ack(&old_child);
    let before = d.sent().len();
    d.placing("rb", move |b| {
        let legs = legs_of(b, &[(BTC, 0.005)]);
        let rb = b.rebalance("rb", &legs, RebalanceOptions::default());
        OrderBroker::cancel(b, rb);
        rb
    });
    d.boundary();
    // ids: the hold 1, old 2, its reduction 3, rb 4
    let by_its_user = OrderEventKind::Canceled { cause: CancelCause::User, error: None };
    assert_eq!(d.heard("rb"), vec![by_its_user]);
    assert_eq!(d.ended_in("old"), "user", "superseded: its user's end");
    let rb = d.sid("rb");
    let at = |id: OrderStrategyId| {
        let heard = d.heard.lock().unwrap();
        heard.iter().position(|e| e.order_strategy_id == Some(id) && e.kind.is_terminal())
    };
    assert!(at(d.sid("old")) < at(rb), "the superseded one ends first");
    assert!(d.sent_on(BTC, before).is_empty() && d.sent_on(SOL, before).is_empty(), "nothing sent");
    assert!(d.c.cold.rebalances.is_empty());
    crate::testkit::waiting_out_stalls(|| d.c.cold.journal.get_mut().expect("journal").flush())
        .expect("flushed");
    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("readable");
    assert!(records.iter().any(|r| matches!(r,
        JournalRecord::Command { message: Ingest::Command(Command::Rebalance(s)), .. }
            if s.id == Some(rb) && matches!(&s.verb, vike_execution::RebalanceVerb::End(
                vike_execution::rebalance::RebalanceEnd::Canceled { cause: CancelCause::User, error: None }
            )))));
}

/// **A restart between the waves WAITS for its reductions by their ids, then ends with no increase** (spec §3.3): the
/// `Children` step journaled after the reduction names it by its id and its order client id, the restored book keeps
/// it, and the restarted core with no ownership line of it files the restored reduction back under that id (the book
/// names it) and its counter above it, so the law finds its child by its own id. The law waits while
/// no pass has judged it; once a pass judges it gone (its mount told), the next boundary ends the rebalance by the
/// node (`restart: increases not sent` its error's words), the child's end heard first, and no increase leaves.
#[test]
fn a_restart_between_the_waves_waits_for_its_reductions_by_their_ids() {
    use vike_journal::JournalFileConfig;
    let dir = crate::scratch::Scratch::reserved("rebalance-restart-ids");
    let tmp = crate::scratch::Scratch::created("rebalance-restart-ids-tmp");
    let journaled = CoreConfig {
        journal: Some(crate::runtime::JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        journal_fence_waits_out_stalls: true,
        ..CoreConfig::default()
    };
    let mut d = desk(10_000.0, false, journaled);
    d.c.write_snap(1);
    d.hold("", 2.0, 100.0);
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let child = d.id("BTCUSDT/rb");
    let (rb, child_id) = (d.sid("rb"), d.sid("BTCUSDT/rb"));
    d.ack(&child);
    crate::testkit::waiting_out_stalls(|| d.c.cold.journal.get_mut().expect("journal").flush())
        .expect("flushed");
    drop(d);

    let mut config = CoreConfig::default();
    let journal = crate::runtime::JournalConfig::at(dir.to_path_buf());
    crate::replay::restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal),
        &tmp,
        0,
        &[],
    )
    .expect("readable")
    .apply_to(&mut config);
    let [row] = config.rebalances.as_slice() else { panic!("{:?}", config.rebalances) };
    let named = vike_execution::RebalanceChildRef {
        label: "BTCUSDT/rb".into(),
        reduce_only: true,
        order_client_id: vike_order_sessions::test_support::key(child.as_str()),
        id: Some(child_id),
    };
    assert_eq!(row.children, vec![named], "the restored book names the reduction by its id");
    // a pass may judge the venue's orders (the declared table keeps `sim`'s restore closed)
    config.restore_venue_gate = |_| true;
    let mut d = desk(10_000.0, false, config);
    d.name("rb", rb);
    assert!(d.c.restored_has(&child), "PREMISE: the last session's reduction");
    // no ownership line names it: the restored book's `Children` step does, so it is filed back under its own id
    assert_eq!(d.c.id_named(0, child_id).as_deref(), Some(child.as_str()), "filed under its id");
    // as its rebalance's child, which the core's word hears of (the restore's write, `CoreOrders::file_rebalance`)
    let filed = d.c.hot.orders.id_order(0, child_id);
    assert_eq!(d.c.hot.orders.strategy_ids(filed), (Some(child_id), Some(rb)));
    assert_ne!(d.c.rare & RARE_FILED_REBALANCE, 0, "the word hears of a restored child");
    assert!(d.c.hot.mount_order_ids[0].last() >= Some(child_id), "the counter is above it");
    d.boundary();
    d.boundary();
    assert!(d.heard("rb").is_empty(), "the law waits while its reduction is not judged");
    // the venue reports the reduction closed: the pass judges it gone, and its mount hears its end
    let closed = vike_model::OrderStatusReport {
        venue: V,
        symbol: BTC.into(),
        venue_order_id: format!("v-{child}").into(),
        order_client_id: Some(vike_order_sessions::test_support::key(child.as_str())),
        side: -1,
        order_type: vike_model::OrderType::Market,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: vike_model::OrderStatus::Canceled,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    d.c.reconcile_reports(vike_execution::ReconcileReports {
        venue: V,
        since: 0,
        orders: vec![closed],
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
    });
    d.c.dispatch_applied_fills();
    d.boundary();
    assert_eq!(d.ended_in("rb"), "node", "restart: increases not sent");
    let heard = d.heard.lock().unwrap().clone();
    let gone = heard.iter().position(|e| {
        e.order_strategy_id == Some(child_id) && matches!(e.kind, OrderEventKind::Canceled { .. })
    });
    let ended = heard.iter().position(|e| e.order_strategy_id == Some(rb));
    assert!(gone.is_some() && gone < ended, "the child's end first: {heard:?}");
    assert!(d.sent_on(SOL, 0).is_empty(), "no increase leaves");
}
