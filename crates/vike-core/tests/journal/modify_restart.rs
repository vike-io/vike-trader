//! A CANCEL-FIRST modify cut by a restart: the old order's cancel is out and its replacement is not placed yet, so the
//! restarted node must place the replacement once it knows the old order is gone. A boot that forgot the modify left
//! the old order cancelled and placed nothing: a strategy's stop could vanish.

use crate::scratch::Scratch;
use std::path::Path;
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_core::replay::restore_for_boot;
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, JournalConfig, LiveBroker, Mount, spawn_core};
use vike_execution::recon::{
    RESTORE_QUIET_PASSES, ReconcileBalanceTolerance, ReconcileMode, ReconcilePolicy,
};
use vike_execution::testing::{RecordingClient, engine_on};
use vike_execution::{Command, CoreSnapshot, Engine, ReconcileReports};
use vike_journal::JournalRecord;
use vike_marketdata::Bar;
use vike_model::events::{
    CancelCause, Event, FillEvent, OrderAccepted, OrderCanceled, OrderSubmitted, PositionSide,
    TradeId,
};
use vike_model::{
    AccountTier, OrderBroker, OrderPlacement, OrderStatus, OrderStatusReport, OrderStrategyId,
    OrderType, Strategy, SymbolId,
};

use crate::kit::events::ohlc_bar;
use crate::kit::handle::{CoreJoinGuard, close_binance_bar, settle, wait_for_snapshot};
use crate::kit::journal::{counter_clock, journal_at, records, rewrite_journal};

/// The journal both runs read: a cadence `Snapshot` every 4th journaled message, so one falls before the strategy acts.
fn journal(dir: &Path) -> JournalConfig {
    journal_at(dir, 1 << 20, 4)
}

/// A core whose one mount is [`StopThenMove`] on binance's perpetual.
fn config(journal: Option<JournalConfig>) -> CoreConfig {
    CoreConfig {
        seed_cash: 10_000.0,
        clock: counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        strategy: Some(mount()),
        restore_venue_gate: |_| true,
        journal_fence_waits_out_stalls: true,
        journal,
        ..CoreConfig::default()
    }
}

fn mount() -> Mount {
    mount_of(Venue::Binance, "BTCUSDT.P", "1m", Box::new(StopThenMove { bars: 0, stop: None }))
}

/// The binance perpetual's demo account: a venue book, which a restart fills again from its first pass.
fn engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default());
    e.set_tier(AccountTier::Demo);
    e
}

/// Rests a sell stop of 1 at 90 on its first bar, NOT flagged reduce-only (so binance's perpetual moves it by
/// cancel-then-new, CANCEL FIRST), and moves it to 91 on its second.
struct StopThenMove {
    bars: u32,
    stop: Option<OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for StopThenMove {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        self.bars += 1;
        match self.bars {
            1 => {
                let stop = OrderPlacement::Stop { trigger: 90.0 };
                self.stop = Some(broker.place(SymbolId::OWN, "stop", -1, 1.0, stop, false));
            }
            2 => {
                if let Some(stop) = self.stop {
                    broker.modify(stop, None, Some(91.0), None);
                }
            }
            _ => {}
        }
    }
}

/// A bare external buy of 1 at 100: the long the stop sells from.
fn bare_buy(tid: &str) -> Event {
    Event::Fill(FillEvent {
        trade_id: TradeId::new(tid).expect("non-empty"),
        order_client_id: Default::default(),
        venue: Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(100.0),
        position_side: PositionSide::Both,
    })
}

/// Run 1 at `dir`: a long of 4 (the 4th buy trips the cadence `Snapshot`), the strategy's stop rests, its second bar
/// moves it, and the node stops while the stop's cancel is out (nothing replaces it yet). Returns the stop's text.
fn run_until_the_cancel_is_out(dir: &Path) -> String {
    let handle = CoreJoinGuard::new(spawn_core(engine(), config(Some(journal(dir)))));
    let cell = handle.snapshot_cell();
    let events = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        events.blocking_send(bare_buy(tid)).unwrap();
    }
    wait_for_snapshot(&cell, 5, "the long of 4", |s| {
        s.portfolio.venues.iter().flat_map(|v| v.positions.iter()).any(|p| p.size == 4.0)
    });
    close_binance_bar(&handle, "BTCUSDT.P", ohlc_bar(60_000, 100.0, 101.0, 99.0, 100.0));
    wait_for_snapshot(&cell, 5, "the strategy's stop", |s| !s.orders.is_empty());
    let s = cell.load_full();
    let old = s.order_sessions.render(s.orders[0].order_client_id).as_str().to_owned();
    events
        .blocking_send(Event::OrderSubmitted(OrderSubmitted {
            order_client_id: key(&old),
            timestamp: 1,
        }))
        .unwrap();
    events
        .blocking_send(Event::OrderAccepted(OrderAccepted {
            order_client_id: key(&old),
            venue_order_id: Some(format!("v-{old}").into()),
            timestamp: 1,
        }))
        .unwrap();
    wait_for_snapshot(&cell, 5, "the stop rests", |s| {
        s.orders.iter().any(|o| o.order_client_id == key(&old) && o.status == OrderStatus::Accepted)
    });
    close_binance_bar(&handle, "BTCUSDT.P", ohlc_bar(120_000, 100.0, 101.0, 99.0, 100.0));
    wait_for_snapshot(&cell, 5, "the modify began: the stop is being cancelled", |s| {
        s.recent_events
            .iter()
            .any(|l| **l == *vike_core::NoteCoreOrderId::ModifyBegunTrigger.word())
    });
    let s = cell.load_full();
    assert!(
        s.orders.iter().all(|o| o.order_client_id == key(&old)),
        "PREMISE: cancel-first, nothing is placed before the venue says the stop is gone: {:?}",
        s.orders
    );
    handle.shutdown_and_join();
    let kept = records(dir)
        .into_iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { modifies, .. } => Some(modifies),
            _ => None,
        })
        .expect("the exit Snapshot");
    assert_eq!(kept.len(), 1, "the exit Snapshot holds the modify: {kept:?}");
    assert_eq!((kept[0].old, kept[0].request.trigger_price), (key(&old), Some(91.0)), "{kept:?}");
    old
}

/// Wait up to 10 s for `pred` on the node's view; on a timeout, fail naming `what` with its orders and its notes.
fn wait_or_tell(
    handle: &vike_core::CoreHandle,
    what: &str,
    pred: impl Fn(&CoreSnapshot) -> bool,
) -> std::sync::Arc<CoreSnapshot> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = handle.snapshot();
        if pred(&s) {
            return s;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for: {what}\n orders: {:?}\n notes: {:?}\n state: {:?}, fault: {:?}\n mounts: {:?}",
            s.orders,
            s.recent_events,
            s.trading_state,
            s.fault,
            s.mounts
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What the restarted node's first passes say of the stop.
#[derive(Clone, Copy, Debug)]
enum Told {
    /// It still rests (the cancel had not reached the venue), and the venue's cancel lands after the pass.
    Rests,
    /// It is gone (the cancel reached the venue before the stop): the passes list it no more.
    Gone,
}

/// The venue's row of the stop `old`, resting.
fn resting(old: &str) -> OrderStatusReport {
    OrderStatusReport {
        venue: Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        venue_order_id: format!("v-{old}").into(),
        order_client_id: Some(key(old)),
        side: -1,
        order_type: OrderType::Stop,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: OrderStatus::Accepted,
        timestamp: 5,
        price: None,
        trigger_price: Some(90.0),
        trail: None,
        trail_percent: None,
    }
}

/// One pass of the restarted node's binance account listing `orders` (a lister of trigger orders, so a stop it does not
/// list is a stop it does not hold).
fn pass(orders: Vec<OrderStatusReport>) -> Command {
    Command::ReconcileReports(Box::new(ReconcileReports {
        admitted_symbols: None,
        lists_trigger_orders: true,
        venue: Venue::Binance,
        since: 0,
        orders,
        fills: Vec::new(),
        positions: Vec::new(),
        policy: ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: ReconcileBalanceTolerance::default(),
        route_key: None,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }))
}

/// Run 2, booted off the journal at `dir` (`case` names it): the passes say `told` of the stop `old` (adopted, then the
/// venue's cancel of it lands; or gone, once the silent passes prove it), and the replacement must go out. Returns the
/// node's last view.
fn boot_and_finish(dir: &Path, old: &str, told: Told, case: &str) -> std::sync::Arc<CoreSnapshot> {
    let tmp = Scratch::created(&format!("modify-restart-{case}-tmp"));
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal(dir)), &tmp, 42, &[]).expect("readable");
    let mut config2 = config(None);
    restore.apply_to(&mut config2);
    assert_eq!(config2.restored_modifies.len(), 1, "{case}: the restore hands the modify on");
    let handle = CoreJoinGuard::new(spawn_core(engine(), config2));
    let cell = handle.snapshot_cell();
    let events = handle.event_sender();
    match told {
        Told::Rests => {
            handle.send_command(pass(vec![resting(old)]));
            wait_for_snapshot(&cell, 5, &format!("{case}: the first pass adopted the stop"), |s| {
                s.orders
                    .iter()
                    .any(|o| o.order_client_id == key(old) && o.status == OrderStatus::Accepted)
            });
            events
                .blocking_send(Event::OrderCanceled(OrderCanceled {
                    order_client_id: key(old),
                    timestamp: 6,
                    error: None,
                    cause: CancelCause::Venue,
                    filled_qty: None,
                }))
                .unwrap();
        }
        // the first silent pass holds it unproven, each of the next is quiet, and the last proves it gone
        Told::Gone => {
            for _ in 0..=RESTORE_QUIET_PASSES {
                handle.send_command(pass(Vec::new()));
            }
        }
    }
    let what = format!("{case}: the replacement is placed once the stop is gone");
    let last =
        wait_or_tell(&handle, &what, |s| s.orders.iter().any(|o| o.order_client_id != key(old)));
    handle.shutdown_and_join();
    last
}

/// What the last view must hold: the stop `old` cancelled (or, gone while down, in no book), and ONE replacement, a
/// sell stop of 1 at the moved trigger.
fn assert_one_replacement(s: &CoreSnapshot, old: &str, told: Told, case: &str) {
    let gone = s.orders.iter().find(|o| o.order_client_id == key(old)).map(|o| o.status);
    let want = match told {
        Told::Rests => Some(OrderStatus::Canceled),
        Told::Gone => None,
    };
    assert_eq!(gone, want, "{case}: {:?}", s.orders);
    let new: Vec<_> = s.orders.iter().filter(|o| o.order_client_id != key(old)).collect();
    assert_eq!(new.len(), 1, "{case}: one replacement: {:?}", s.orders);
    assert_eq!(
        (new[0].side, new[0].qty, new[0].order_type.clone(), new[0].trigger_price),
        (-1, 1.0, OrderType::Stop, Some(91.0)),
        "{case}: the replacement is the moved stop: {:?}",
        new[0]
    );
}

/// **A cancel-first modify a restart cut places its replacement once the restarted node knows the old order is gone**:
/// after a clean stop (its exit `Snapshot` holds the modify) and after a crash whose journal keeps only the
/// `Snapshot` before the strategy acted (the restore refolds the stop and its Modify), the stop adopted by the first
/// pass and then cancelled; and the stop gone while the node was down, which the passes prove.
#[test]
fn a_cancel_first_modify_cut_by_a_restart_places_its_replacement_after_it() {
    let dir = Scratch::reserved("modify-restart-clean");
    let old = run_until_the_cancel_is_out(&dir);
    let last = boot_and_finish(&dir, &old, Told::Rests, "clean");
    assert_one_replacement(&last, &old, Told::Rests, "a clean stop");
    let last = boot_and_finish(&dir, &old, Told::Gone, "gone");
    assert_one_replacement(&last, &old, Told::Gone, "the stop gone while down");

    let crash = Scratch::reserved("modify-restart-crash");
    let mut snaps = 0;
    rewrite_journal(
        &crash,
        records(&dir)
            .into_iter()
            .filter(|r| {
                !matches!(r, JournalRecord::Snapshot { .. }) || {
                    snaps += 1;
                    snaps == 1
                }
            })
            .collect(),
    );
    let last = boot_and_finish(&crash, &old, Told::Rests, "crash");
    assert_one_replacement(&last, &old, Told::Rests, "a crash");
}

/// **A move a flatten took stays withdrawn across a crash before the next `Snapshot`** (#4677's D1): the node of
/// [`run_until_the_cancel_is_out`] restarts on the same journal holding the move again (resumed, waiting for proof its
/// stop ended), and the operator flattens the long 4. The take counts the move's replacement, takes it and journals
/// `OrderTakeClose` naming the stop, the flatten's reduce-only leg is journaled after it, and the node dies before the
/// `Snapshot` that drops the move: the leg may have filled. A boot of that journal finds the move in the last
/// `Snapshot` and the take in the tail: the move goes back withdrawn, so once a pass reads the stop cancelled nothing is
/// placed (its replacement, a sell stop of 1 at 91, would open a short on the flat book), and its end is said.
#[test]
fn a_move_a_flatten_took_stays_withdrawn_after_a_crash_before_the_next_snapshot() {
    let dir = Scratch::reserved("modify-restart-taken");
    let old = run_until_the_cancel_is_out(&dir);
    let tmp = Scratch::created("modify-restart-taken-tmp");
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal(&dir)), &tmp, 42, &[]).expect("readable");
    let mut config2 = config(Some(journal(&dir)));
    restore.apply_to(&mut config2);
    assert_eq!(config2.restored_modifies.len(), 1, "PREMISE: the restart holds the move");
    let handle = CoreJoinGuard::new(spawn_core(engine(), config2));
    handle.send_command(Command::Order(vike_model::OrderIntent::Flatten {
        venue: Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        account: None,
    }));
    wait_or_tell(&handle, "the flatten's leg", |s| {
        s.orders.iter().any(|o| o.order_type == OrderType::Market)
    });
    handle.shutdown_and_join();

    let mut recs = records(&dir);
    let take = recs.iter().rposition(|r| matches!(r, JournalRecord::OrderTakeClose { .. }));
    let take = take.expect("the flatten's take is journaled");
    let base = recs[..take].iter().rev().find_map(|r| match r {
        JournalRecord::Snapshot { modifies, .. } => Some(modifies.len()),
        _ => None,
    });
    assert_eq!(base, Some(1), "PREMISE: the last Snapshot before the take holds the move");
    // the crash: after the flatten's leg is journaled (it may have filled), before any later `Snapshot`
    let leg = recs[take..].iter().position(|r| {
        matches!(r, JournalRecord::MintedSubmit { request, .. }
            if request.reduce_only && request.order_type == OrderType::Market)
    });
    let leg = take + leg.expect("the flatten's leg is journaled after its take");
    let snapshot = recs[take..leg].iter().any(|r| matches!(r, JournalRecord::Snapshot { .. }));
    assert!(!snapshot, "PREMISE: no Snapshot between the take and its leg");
    recs.truncate(leg + 1);
    let crash = Scratch::reserved("modify-restart-taken-crash");
    rewrite_journal(&crash, recs);

    let tmp = Scratch::created("modify-restart-taken-crash-tmp");
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal(&crash)), &tmp, 42, &[]).expect("readable");
    let mut config3 = config(None);
    restore.apply_to(&mut config3);
    let kept = (config3.restored_modifies.len(), config3.takes.len());
    assert_eq!(kept, (1, 1), "PREMISE: the boot hands on the move and the take");
    let (moved, take) = (&config3.restored_modifies[0], &config3.takes[0]);
    assert!(
        take.route_key == moved.route_key && take.venue_orders.contains(&moved.old),
        "PREMISE: the take names the move's old order on its account: {take:?}\n {moved:?}"
    );
    let what = format!("the move's end, or its replacement\n take: {take:?}\n move: {moved:?}");
    let handle = CoreJoinGuard::new(spawn_core(engine(), config3));
    let cell = handle.snapshot_cell();
    // the stop's end, as a pass reads it: cancelled with nothing filled, the count a live move places its replacement
    // on (`cold/modify.rs`'s `note_modify_final_counts`)
    let ended_row = OrderStatusReport { status: OrderStatus::Canceled, ..resting(&old) };
    handle.send_command(pass(vec![ended_row]));
    let ended =
        |s: &CoreSnapshot| s.recent_events.iter().any(|l| l.starts_with("OrderModifyRejected"));
    // the move's replacement: a stop of another id (the flatten's leg, a market order, may be held again)
    let placed = |s: &CoreSnapshot| {
        s.orders.iter().any(|o| o.order_client_id != key(&old) && o.order_type == OrderType::Stop)
    };
    // the end is said at the drive's boundary and its line folded at the next message: a settle's command
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = settle(&handle);
        if ended(&s) || placed(&s) {
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for: {what}\n {:?}", s.recent_events);
    }
    handle.shutdown_and_join();
    let last = cell.load_full();
    assert!(!placed(&last), "nothing is placed after the flatten: {:?}", last.orders);
    assert!(ended(&last), "the move's end is said: {:?}", last.recent_events);
}
