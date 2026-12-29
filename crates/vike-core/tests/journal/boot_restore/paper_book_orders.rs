//! A paper book's resting orders across a restart (decision 0127's amendment of 2026-12-09, the owner's rule of
//! 2026-10-20: a restart never cancels a resting order, on any venue): back in the book, and they still protect.

use super::*;
use vike_execution::testing::said_note_in;
use vike_paper::ExecutionClientPaper;

/// A `paper` engine on `sim`/`BTCUSDT` over the real paper exchange.
fn paper_engine() -> vike_execution::Engine<ExecutionClientPaper> {
    let mut e = engine_on(
        Venue::Sim,
        "BTCUSDT",
        ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0),
    );
    e.set_tier(AccountTier::Paper);
    e
}

/// **A PAPER BOOK'S PROTECTIVE STOP SURVIVES A RESTART AND STILL CLOSES THE POSITION.** Run 1: long 1 at 100 on a paper
/// account, an operator's reduce-only sell stop at 95 resting in the paper book, a clean stop. Run 2: the stop is back,
/// resting, beside the position, and a quote through 95 fills it and closes the position, as a venue's native stop
/// would. Before, the restart emptied the book and the position kept falling with no floor.
#[test]
fn a_paper_books_stop_survives_a_restart_and_closes_the_position() {
    let dir = Scratch::reserved("boot-restore-paper-stop");
    let tmp = Scratch::created("boot-restore-paper-stop-tmp");
    let config = || CoreConfig {
        seed_cash: 10_000.0,
        clock: counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(&dir, 1 << 20, 1_000)),
        restored_paper_orders_gone: true,
        ..CoreConfig::default()
    };
    let stop = OrderRequest {
        order_client_id: key("stop"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        order_type: OrderType::Stop,
        trigger_price: Some(95.0),
        reduce_only: true,
        timestamp: 3,
        ..OrderRequest::default()
    };
    let resting = |s: &CoreSnapshot| {
        s.orders
            .iter()
            .any(|o| o.order_client_id == key("stop") && o.status == OrderStatus::Accepted)
    };
    let long = |s: &CoreSnapshot| s.positions.iter().map(|p| p.size).sum::<f64>();

    // ---- run 1: long 1, the stop resting in the paper book, a clean stop.
    let handle = spawn_core_multi(paper_engine(), Vec::new(), config());
    handle.tick_sender().quote(sim_quote(100.0, 1)).unwrap();
    handle.event_sender().blocking_send(sim_bare_fill("t-long", 1.0, 100.0)).unwrap();
    wait_for(&handle, "long 1", |s| long(s) == 1.0);
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(stop))));
    wait_for(&handle, "the stop rests", resting);
    handle.shutdown_and_join();

    // ---- run 2: the stop is back beside the position, and it still protects it.
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(&dir, 1 << 20, 1_000)),
        &tmp,
        42,
        &[],
    )
    .expect("readable");
    let mut config2 = config();
    restore.apply_to(&mut config2);
    let handle = spawn_core_multi(paper_engine(), Vec::new(), config2);
    handle.tick_sender().quote(sim_quote(100.0, 10)).unwrap();
    let snap = wait_for(&handle, "the stop is back", |s| resting(s) && long(s) == 1.0);
    let gone = said_note_in(&snap, vike_core::NoteCoreRestoreId::PaperBookGone.word());
    assert!(gone.is_empty(), "nothing is reported gone: {gone:?}");
    handle.tick_sender().quote(sim_quote(94.0, 11)).unwrap();
    wait_for(&handle, "the stop filled and the position is closed", |s| {
        long(s) == 0.0 && !resting(s)
    });
    handle.shutdown_and_join();

    // ---- the journal run 2 wrote restores whole: flat, nothing resting.
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(&dir, 1 << 20, 1_000)),
        &tmp,
        43,
        &[],
    )
    .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let engine = &restore.restored_engines()[0];
    assert!(
        engine.registry.iter().all(|(_, o)| !o.status.is_modifiable()),
        "nothing rests: {:?}",
        engine.registry
    );
}

/// A Friday, 20:00 UTC.
const FRIDAY_20H: i64 = 20_651 * 86_400_000 + 20 * 3_600_000;

/// An operator's `day` buy limit of 1 at 90 on `sim`/`BTCUSDT` under `day`, unstamped, as the node's wire hands it.
fn day_limit() -> OrderRequest {
    OrderRequest {
        order_client_id: key("day"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(90.0),
        time_in_force: vike_model::TimeInForce::Day,
        ..OrderRequest::default()
    }
}

/// The `day` order's status in `s`, when it is listed.
fn day_status(s: &CoreSnapshot) -> Option<OrderStatus> {
    s.orders.iter().find(|o| o.order_client_id == key("day")).map(|o| o.status)
}

/// **A `day` order keeps the day it was born on across a restart, through the `Snapshot` and through a crash tail**
/// (T2: the boot restore stays as it was). An operator's day limit entered Friday at 20:00 rests in the paper book: the
/// live core stamps it at its entry and the `Snapshot` holds the stamp, or (a crash) the refold stamps its journaled
/// record at the record's clock. The node restarts over the night, and the first quote on Saturday expires it: its day
/// counts from its entry, never from the boot.
#[test]
fn a_day_order_keeps_its_day_across_a_restart() {
    use std::sync::atomic::{AtomicI64, Ordering};
    for crash in [false, true] {
        let label = if crash { "crash tail" } else { "snapshot" };
        let name = if crash { "boot-restore-day-crash" } else { "boot-restore-day-snapshot" };
        let dir = Scratch::reserved(name);
        let tmp = Scratch::created(&format!("{name}-tmp"));
        let now = Arc::new(AtomicI64::new(FRIDAY_20H));
        let config = |now: &Arc<AtomicI64>| CoreConfig {
            seed_cash: 10_000.0,
            clock: crate::kit::journal::clock(now),
            order_client_id_session: Some(("cafef00d".into(), 0)),
            journal_fence_waits_out_stalls: true,
            journal: Some(journal_at(&dir, 1 << 20, 1_000)),
            restored_paper_orders_gone: true,
            ..CoreConfig::default()
        };
        if crash {
            // the base `Snapshot`, then the order and its book's answers, and no `Snapshot` after them
            let mut j = Journal::open(&dir, small_file()).unwrap();
            j.share_order_sessions(vike_order_sessions::test_support::table());
            let engines = vec![paper_engine().snapshot_state()];
            let hash = vike_order_sessions::test_support::in_table(|| {
                vike_execution::state_hash(&engines)
            });
            let parts = JournalSnapshotParts::default();
            j.append_snap(FRIDAY_20H - 1, &engines, "cafef00d", 0, 0, parts, hash).unwrap();
            let order = Command::Order(OrderIntent::Submit(Box::new(day_limit())));
            j.append_command(FRIDAY_20H, &Ingest::Command(order)).unwrap();
            let id = key("day");
            let submitted = OrderSubmitted { order_client_id: id, timestamp: FRIDAY_20H };
            let accepted =
                OrderAccepted { order_client_id: id, venue_order_id: None, timestamp: FRIDAY_20H };
            for event in [Event::OrderSubmitted(submitted), Event::OrderAccepted(accepted)] {
                j.append_command(FRIDAY_20H + 1, &Ingest::Event(event)).unwrap();
            }
        } else {
            let handle = spawn_core_multi(paper_engine(), Vec::new(), config(&now));
            handle.tick_sender().quote(sim_quote(100.0, FRIDAY_20H)).unwrap();
            handle.send_command(Command::Order(OrderIntent::Submit(Box::new(day_limit()))));
            wait_for(&handle, "the day order rests", |s| {
                day_status(s) == Some(OrderStatus::Accepted)
            });
            handle.shutdown_and_join();
        }

        let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
            Some(&journal_at(&dir, 1 << 20, 1_000)),
            &tmp,
            42,
            &[],
        )
        .expect("readable");
        let stamp = restore.restored_engines()[0]
            .registry
            .iter()
            .find(|(_, o)| o.request.order_client_id == key("day"))
            .map(|(_, o)| (o.status, o.request.timestamp));
        assert_eq!(stamp, Some((OrderStatus::Accepted, FRIDAY_20H)), "{label}: born at its entry");
        // Saturday, 00:30
        let saturday = FRIDAY_20H + 4 * 3_600_000 + 30 * 60_000;
        now.store(saturday, Ordering::Relaxed);
        let mut config2 = config(&now);
        restore.apply_to(&mut config2);
        let handle = spawn_core_multi(paper_engine(), Vec::new(), config2);
        handle.tick_sender().quote(sim_quote(100.0, saturday)).unwrap();
        let snap = wait_for(&handle, "Saturday's first quote expires it", |s| {
            day_status(s) == Some(OrderStatus::Expired)
        });
        let gone = said_note_in(&snap, vike_core::NoteCoreRestoreId::PaperBookGone.word());
        assert!(gone.is_empty(), "{label}: it was back in the book: {gone:?}");
        handle.shutdown_and_join();
    }
}
