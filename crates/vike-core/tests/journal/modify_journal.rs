//! A cancel-then-new modify through a REAL core with a journal (decision record on the unified modify): it
//! needs NO record kind of its own. The Modify command is journaled as it always was, the replacement is
//! journaled by the standard minted-submit record (and its lifecycle is the venue's own events), the
//! segment is not raised above the base format (but by a cancel that states the venue's final filled quantity:
//! format 47), and the replay fence holds: the journal alone re-derives the state the live run held, the
//! replacement included, wherever the replay's own batches end.

use crate::scratch::Scratch;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_core::replay::replay_offline;
use vike_core::{CoreConfig, JournalConfig, spawn_core};
use vike_execution::Command;
use vike_execution::testing::RecordingClient;
use vike_journal::{Journal, JournalFileConfig, JournalRecord};
use vike_model::OrderIntent;
use vike_model::events::{
    CancelCause, Event, FillEvent, OrderAccepted, OrderCanceled, OrderPartiallyFilled,
    OrderSubmitted, PositionSide, TradeId,
};
use vike_model::{
    Clock, OrderBroker, OrderClientId, OrderPlacement, OrderRequest, OrderStatus, OrderStrategyId,
};

use crate::kit::events::ohlc_bar;
use crate::kit::handle::{CoreJoinGuard, close_binance_bar, settle, wait_for_snapshot};
use crate::kit::journal::{records, rewrite_journal};
use crate::kit::requests::{binance_perp_reduce_only_stop, limit_on};
use vike_core::LiveBroker;
use vike_core::Mount;
use vike_core::replay::restore_from_journal;
use vike_core::testkit::mount_of;
use vike_execution::testing::engine_on;
use vike_execution::{BarUpdate, EngineSnapshot};
use vike_marketdata::Bar;
use vike_model::Strategy;
use vike_model::SymbolId;
use vike_model::orders::client_id::{
    OrderClientIdReading, OrderClientIdSource, OrderClientIdStrategyCode, parse_order_client_id,
};

fn config(dir: &Path) -> CoreConfig {
    // Message `k` dispatches at `now_ms == k`: no wall-clock wait, a distinct stamp per record.
    let t = Arc::new(AtomicI64::new(0));
    let clock: Box<dyn Clock + Send> = Box::new(move || t.fetch_add(1, Ordering::Relaxed));
    CoreConfig {
        seed_cash: 10_000.0,
        clock,
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            // the 4th journaled message trips a cadence `Snapshot`: the replay's BASE
            snapshot_every: 4,
        }),
        ..CoreConfig::default()
    }
}

/// A bare external buy on the binance perpetual: opens the long the reduce-only stop below protects.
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

/// The text of `snap`'s first order.
fn first_order(snap: &vike_execution::CoreSnapshot) -> String {
    snap.order_sessions.render(snap.orders[0].order_client_id).as_str().to_owned()
}

/// The text of the one order of `snap` that is not `old`: a modify's replacement.
fn replacement_of(snap: &vike_execution::CoreSnapshot, old: &str) -> String {
    let order = snap.orders.iter().find(|o| o.order_client_id != key(old)).expect("a replacement");
    snap.order_sessions.render(order.order_client_id).as_str().to_owned()
}

fn answered(order_client_id: &str) -> [Event; 2] {
    [
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: key(order_client_id),
            timestamp: 1,
        }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key(order_client_id),
            venue_order_id: Some(format!("v-{order_client_id}").into()),
            timestamp: 1,
        }),
    ]
}

#[test]
fn a_new_first_modify_is_journaled_by_the_existing_records_and_the_replay_fence_holds() {
    let dir = Scratch::reserved("modify-journal-new-first");
    let handle = CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default()),
        config(&dir),
    ));
    let cell = handle.snapshot_cell();
    let events = handle.event_sender();
    for tid in ["t0", "t1", "t2"] {
        events.blocking_send(bare_buy(tid)).unwrap();
    }
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(
        binance_perp_reduce_only_stop("s1", 90.0),
    ))));
    for event in answered("s1") {
        events.blocking_send(event).unwrap();
    }
    wait_for_snapshot(&cell, 5, "s1 resting", |s| {
        s.orders.iter().any(|o| o.order_client_id == key("s1") && o.status == OrderStatus::Accepted)
    });

    handle.send_command(Command::Order(OrderIntent::Modify {
        order_client_id: vike_order_sessions::test_support::key("s1"),
        new_qty: None,
        new_price: Some(91.0),
        new_trigger_price: None,
    }));
    wait_for_snapshot(&cell, 5, "the replacement is in the book", |s| {
        s.orders.iter().any(|o| o.order_client_id != key("s1"))
    });
    let new = replacement_of(&cell.load_full(), "s1");
    for event in answered(&new) {
        events.blocking_send(event).unwrap();
    }
    events
        .blocking_send(Event::OrderCanceled(OrderCanceled {
            order_client_id: key("s1"),
            timestamp: 2,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }))
        .unwrap();
    wait_for_snapshot(&cell, 5, "the old stop is gone and the new one rests", |s| {
        s.orders.iter().any(|o| o.order_client_id == key("s1") && o.status == OrderStatus::Canceled)
            && s.orders
                .iter()
                .any(|o| o.order_client_id == key(&new) && o.status == OrderStatus::Accepted)
    });
    handle.shutdown_and_join();

    // the replacement is journaled by the standard minted-submit record, with its new trigger
    let recs = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let minted: Vec<_> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::MintedSubmit { request: req, .. } => Some(req.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(minted.len(), 1, "one minted submit: the replacement ({minted:?})");
    assert_eq!(minted[0].order_client_id, vike_order_sessions::test_support::key(new.as_str()));
    assert_eq!(minted[0].trigger_price, Some(91.0));
    // ...the Modify command is a journaled command, as it always was...
    assert!(
        recs.iter().any(|r| matches!(
            r,
            JournalRecord::Command {
                message: vike_execution::Ingest::Command(Command::Order(
                    OrderIntent::Modify { .. }
                )),
                ..
            }
        )),
        "the Modify is journaled"
    );
    // ...a Snapshot writes the chain row (`s1` is a text id, not a minted one, so it has no generation and its
    // replacement is a fresh mint: journal format 49's chain members), below the base the segment is stamped (50)...
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(50));
    // ...and the journal ALONE re-derives the state the live run held.
    let out = replay_offline::<OrderSessions>(&dir).expect("the replay fence holds");
    assert!(out.records > 0 && out.snaps_compared >= 1);
    let status = |order_client_id: &str| {
        out.engines[0].registry.iter().find(|(c, _)| c == order_client_id).map(|(_, mo)| mo.status)
    };
    assert_eq!(status("s1"), Some(OrderStatus::Canceled));
    assert_eq!(status(&new), Some(OrderStatus::Accepted));
}

/// Rests a reduce-only stop on its first bar (labelled `stop`) and moves it, by the id its place returned, to 91 on
/// its second.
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
                self.stop = Some(broker.place(SymbolId::OWN, "stop", -1, 1.0, stop, true));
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

/// `(order client id, status)` of the first engine's registry, sorted.
fn orders(engines: &[EngineSnapshot]) -> Vec<(OrderClientId, OrderStatus)> {
    let mut v: Vec<_> = engines[0].registry.iter().map(|(c, mo)| (c.clone(), mo.status)).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// **A MOUNT'S modify replays to ONE replacement.** A mounted strategy moves its reduce-only stop on binance's
/// perpetual (cancel-then-new, new first). The replay re-derives the replacement from the journaled Modify, as
/// it does an operator's; a re-applied record of the replacement beside it would place it a second time.
#[test]
fn a_mounts_new_first_modify_replays_and_restores_one_replacement() {
    let dir = Scratch::reserved("modify-journal-mount");
    let strategy = Box::new(StopThenMove { bars: 0, stop: None });
    let mount = mount_of(vike_model::Venue::Binance, "BTCUSDT.P", "1m", strategy);
    let handle = CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default()),
        CoreConfig { strategy: Some(mount), ..config(&dir) },
    ));
    let cell = handle.snapshot_cell();
    let events = handle.event_sender();
    // the 4th buy trips the cadence `Snapshot`, the replay's BASE, before the strategy acts
    for tid in ["t0", "t1", "t2", "t3"] {
        events.blocking_send(bare_buy(tid)).unwrap();
    }
    wait_for_snapshot(&cell, 5, "the long of 4", |s| {
        s.portfolio.venues.iter().flat_map(|v| v.positions.iter()).any(|p| p.size == 4.0)
    });
    close_binance_bar(&handle, "BTCUSDT.P", ohlc_bar(60_000, 100.0, 101.0, 99.0, 100.0));
    wait_for_snapshot(&cell, 5, "the strategy's stop", |s| !s.orders.is_empty());
    let old = first_order(&cell.load_full());
    for event in answered(&old) {
        events.blocking_send(event).unwrap();
    }
    wait_for_snapshot(&cell, 5, "the stop rests", |s| {
        s.orders.iter().any(|o| o.order_client_id == key(&old) && o.status == OrderStatus::Accepted)
    });

    close_binance_bar(&handle, "BTCUSDT.P", ohlc_bar(120_000, 100.0, 101.0, 99.0, 100.0));
    wait_for_snapshot(&cell, 5, "the replacement is in the book", |s| {
        s.orders.iter().any(|o| o.order_client_id != key(&old))
    });
    let new = replacement_of(&cell.load_full(), &old);
    for event in answered(&new) {
        events.blocking_send(event).unwrap();
    }
    events
        .blocking_send(Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(old.as_str()),
            timestamp: 2,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }))
        .unwrap();
    wait_for_snapshot(&cell, 5, "the old stop is gone and the new one rests", |s| {
        s.orders.iter().any(|o| o.order_client_id == key(&old) && o.status == OrderStatus::Canceled)
            && s.orders
                .iter()
                .any(|o| o.order_client_id == key(&new) && o.status == OrderStatus::Accepted)
    });
    handle.shutdown_and_join();
    assert_one_replacement(&dir, &old, &new);
}

/// The live run at `dir` ended on `old` Canceled and its one replacement `new` Accepted. A crash refold of
/// the same records (the first `Snapshot` the only one, so the restore refolds the modify) and the replay fence
/// reach the same registry, `order_client_id_sequence` and state hash, and the restore gives `new` the owner of `old`.
fn assert_one_replacement(dir: &Path, old: &str, new: &str) {
    let recs = records(dir);
    let (live, live_sequence, live_hash) = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { engines, order_client_id_sequence, hash, .. } => {
                Some((orders(engines), *order_client_id_sequence, *hash))
            }
            _ => None,
        })
        .expect("the exit Snapshot");
    let mut want: Vec<(OrderClientId, _)> =
        vec![(old.into(), OrderStatus::Canceled), (new.into(), OrderStatus::Accepted)];
    want.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(live, want, "PREMISE: the live run ends on the old order and its one replacement");

    let crash = Scratch::reserved("modify-journal-crash");
    let mut snaps = 0;
    rewrite_journal(
        &crash,
        recs.into_iter()
            .filter(|r| {
                !matches!(r, JournalRecord::Snapshot { .. }) || {
                    snaps += 1;
                    snaps == 1
                }
            })
            .collect(),
    );
    let restored = restore_from_journal(&crash, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("a Snapshot");
    assert_eq!(orders(&restored.engines), live, "the refold places the replacement ONCE");
    assert_eq!(
        restored.order_client_id_sequence, live_sequence,
        "and mints no order client id the live run did not"
    );
    let owner = |c: &str| {
        let c = vike_order_sessions::test_support::key(c);
        restored.order_client_id_mounts.iter().find(|&&(x, _)| x == c).map(|&(_, m)| m)
    };
    assert!(owner(old).is_some(), "PREMISE: the strategy's order is the strategy's");
    assert_eq!(owner(new), owner(old), "the replacement keeps its owner with no record of its own");

    let out = replay_offline::<OrderSessions>(dir).expect("the replay fence holds");
    assert_eq!(orders(&out.engines), live);
    assert_eq!(out.final_hash, live_hash);
}

/// Rests a limit buy on its first bar (labelled `q`) and moves it, by the id its place returned, to 0.45 on its
/// second.
struct LimitThenMove {
    bars: u32,
    limit: Option<OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for LimitThenMove {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        self.bars += 1;
        match self.bars {
            1 => {
                let limit = OrderPlacement::Limit { price: 0.40 };
                self.limit = Some(broker.place(SymbolId::OWN, "q", 1, 2.0, limit, false));
            }
            2 => {
                if let Some(limit) = self.limit {
                    broker.modify(limit, None, Some(0.45), None);
                }
            }
            _ => {}
        }
    }
}

/// A buy fill on polymarket's `TOKEN` at 0.40.
fn polymarket_buy(tid: &str) -> Event {
    let mut event = bare_buy(tid);
    if let Event::Fill(f) = &mut event {
        f.venue = vike_model::Venue::Polymarket;
        f.symbol = "TOKEN".into();
        f.last_price = 0.40;
        f.mark_price = Some(0.40);
    }
    event
}

/// Who rests the order and moves it.
#[derive(Clone, Copy, Debug)]
enum Mover {
    /// A mounted strategy ([`LimitThenMove`], [`TakeProfitThenMove`]): its Modify is its `StrategySubmit`.
    Mount,
    /// The operator: a `Command::Order` submit and a `Modify` of the order client id it was given.
    Operator,
}

/// A live run on polymarket's `TOKEN` under the order client id `session`. Polymarket has no modify, so the modify is
/// CANCEL-FIRST: the replacement is placed at the drain-loop boundary once the venue says the old order is
/// gone. A long of 4 (the 4th buy trips the cadence `Snapshot`, the refolds' BASE, before anything else), a buy
/// limit of 2 at 0.40 that `mover` rests and moves to 0.45, the venue's cancel, the replacement, its
/// answer. `filler` repeats of a folded buy (journaled, and the account drops each as a duplicate, so no
/// `Snapshot` grows) ride between the Modify and the venue's cancel, and again after the replacement rests.
/// Returns `(old, new)`.
fn cancel_first_run(dir: &Path, session: &str, mover: Mover, filler: usize) -> (String, String) {
    let strategy = matches!(mover, Mover::Mount).then(|| {
        let strategy = Box::new(LimitThenMove { bars: 0, limit: None });
        mount_of(vike_model::Venue::Polymarket, "TOKEN", "1m", strategy)
    });
    let handle = CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Polymarket, "TOKEN", RecordingClient::<OrderSessions>::default()),
        CoreConfig { strategy, order_client_id_session: Some((session.into(), 0)), ..config(dir) },
    ));
    let cell = handle.snapshot_cell();
    let events = handle.event_sender();
    let bar = |ts: i64| {
        handle
            .bar_sender()
            .close(BarUpdate {
                venue: vike_model::Venue::Polymarket,
                symbol: "TOKEN".into(),
                interval: vike_marketdata::test_support::bar_interval("1m"),
                bar: ohlc_bar(ts, 0.40, 0.41, 0.39, 0.40),
                sides: None,
                lane: vike_execution::SeriesLaneNo::NONE,
            })
            .unwrap();
    };
    let fill = || {
        for _ in 0..filler {
            events.blocking_send(polymarket_buy("t3")).unwrap();
        }
    };
    for tid in ["t0", "t1", "t2", "t3"] {
        events.blocking_send(polymarket_buy(tid)).unwrap();
    }
    wait_for_snapshot(&cell, 5, "the long of 4", |s| {
        s.portfolio.venues.iter().flat_map(|v| v.positions.iter()).any(|p| p.size == 4.0)
    });
    match mover {
        Mover::Mount => bar(60_000),
        Mover::Operator => {
            handle.send_command(Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
                symbol: "TOKEN".into(),
                ..limit_on("polymarket", "", 1, 2.0, 0.40)
            }))))
        }
    }
    wait_for_snapshot(&cell, 5, "the limit", |s| !s.orders.is_empty());
    let old = first_order(&cell.load_full());
    for event in answered(&old) {
        events.blocking_send(event).unwrap();
    }
    wait_for_snapshot(&cell, 5, "the limit rests", |s| {
        s.orders.iter().any(|o| o.order_client_id == key(&old) && o.status == OrderStatus::Accepted)
    });

    match mover {
        Mover::Mount => bar(120_000),
        Mover::Operator => handle.send_command(Command::Order(OrderIntent::Modify {
            order_client_id: vike_order_sessions::test_support::key(old.as_str()),
            new_qty: None,
            new_price: Some(0.45),
            new_trigger_price: None,
        })),
    }
    wait_for_snapshot(&cell, 5, "the modify began: the old limit is being cancelled", |s| {
        s.recent_events.iter().any(|l| **l == *vike_core::NoteCoreOrderId::ModifyBegunLimit.word())
    });
    fill();
    events
        .blocking_send(Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(old.as_str()),
            timestamp: 2,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }))
        .unwrap();
    wait_for_snapshot(&cell, 30, "the replacement is placed once the old one is gone", |s| {
        s.orders.iter().any(|o| o.order_client_id != key(&old))
    });
    let new = replacement_of(&cell.load_full(), &old);
    for event in answered(&new) {
        events.blocking_send(event).unwrap();
    }
    wait_for_snapshot(&cell, 5, "the new limit rests", |s| {
        s.orders.iter().any(|o| o.order_client_id == key(&new) && o.status == OrderStatus::Accepted)
    });
    fill();
    handle.shutdown_and_join();
    (old, new)
}

/// **A MOUNT'S CANCEL-FIRST modify refolds to the live run.** The replacement's one record is its
/// `MintedSubmit` (naming the order it `replaces`, no `StrategySubmit`): the refold places it there, once,
/// under the same order client id, and the restore gives it the strategy as its owner.
#[test]
fn a_mounts_cancel_first_modify_replays_and_restores_one_replacement() {
    let dir = Scratch::reserved("modify-journal-mount-cancel-first");
    let (old, new) = cancel_first_run(&dir, "cafef00d", Mover::Mount, 0);
    assert_one_replacement(&dir, &old, &new);
}

/// Rests an UNFLAGGED take-profit sell of 4 on its first bar (labelled `tp`: trigger 101, limit 100.9) and moves its
/// limit to 100.8 on its second: binance moves no take-profit in place, so the modify is CANCEL-FIRST.
struct TakeProfitThenMove {
    bars: u32,
    tp: Option<OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for TakeProfitThenMove {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        self.bars += 1;
        match self.bars {
            1 => {
                let tp = OrderPlacement::TakeProfit { trigger: 101.0, limit: Some(100.9) };
                self.tp = Some(broker.place(SymbolId::OWN, "tp", -1, 4.0, tp, false));
            }
            2 => {
                if let Some(tp) = self.tp {
                    broker.modify(tp, None, Some(100.8), None);
                }
            }
            _ => {}
        }
    }
}

/// A fill of `qty` of binance's take-profit sell `order_client_id` at 100.9, under the trade id `tid`.
fn tp_fill(order_client_id: &str, tid: &str, qty: f64) -> [Event; 2] {
    let Event::Fill(mut fill) = bare_buy(tid) else { unreachable!("a fill") };
    fill.order_client_id = key(order_client_id);
    fill.side = -1;
    fill.last_qty = qty;
    fill.last_price = 100.9;
    [
        Event::Fill(fill.clone()),
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: key(order_client_id),
            fill,
            timestamp: 1,
        }),
    ]
}

/// What the old take-profit does while its cancel is in flight ([`take_profit_run`]).
#[derive(Clone, Copy, Debug)]
enum InCancel {
    /// 1 more fills and is folded BEFORE the venue's `Canceled`, which states no count: placed at the 2 left.
    FoldedFill,
    /// The venue's `Canceled` states 2 filled in all (binance's REST `executedQty`), and the stream's fill of that 1
    /// lands only AFTER the replacement is placed (the registry drops it): placed at the 2 left, off the stated count.
    StatedThenLateFill,
    /// The venue's `Canceled` states all 4 filled and the stream's fill of the 3 lands after it: nothing is left, so
    /// nothing is placed (`ModifyEnd::NothingLeft`).
    StatedAllFilled,
}

/// A live run on binance's perpetual: a long of 4 (the 4th buy trips the cadence `Snapshot`, the refolds' BASE), the
/// unflagged take-profit sell of 4 that `mover` rests, 1 of it filled, then moved (the plan: the 3 left), and `shape`
/// while its cancel is in flight. `FILLER`-many repeats of a folded buy (journaled, each dropped as a duplicate)
/// ride between the Modify and the venue's cancel and again at the end, forcing replay boundaries around them. Returns
/// `(old, the replacement)`, `None` when none was placed.
fn take_profit_run(dir: &Path, mover: Mover, shape: InCancel) -> (String, Option<String>) {
    const FILLER: usize = 1_100; // > `CoreConfig::batch_max` (1024)
    let strategy = matches!(mover, Mover::Mount).then(|| {
        let strategy = Box::new(TakeProfitThenMove { bars: 0, tp: None });
        mount_of(vike_model::Venue::Binance, "BTCUSDT.P", "1m", strategy)
    });
    let handle = CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default()),
        CoreConfig {
            strategy,
            order_client_id_session: Some(("Wk3x9q2m7d1p4".into(), 0)),
            ..config(dir)
        },
    ));
    let cell = handle.snapshot_cell();
    let events = handle.event_sender();
    let send = |batch: &[Event]| {
        for event in batch {
            events.blocking_send(event.clone()).unwrap();
        }
    };
    let fill = || {
        for _ in 0..FILLER {
            events.blocking_send(bare_buy("t3")).unwrap();
        }
    };
    let canceled = |old: &str, filled_qty: Option<f64>| {
        Event::OrderCanceled(OrderCanceled {
            order_client_id: key(old),
            timestamp: 2,
            error: None,
            cause: CancelCause::Venue,
            filled_qty,
        })
    };
    let bar =
        |ts: i64| close_binance_bar(&handle, "BTCUSDT.P", ohlc_bar(ts, 100.0, 100.5, 99.0, 100.0));
    for tid in ["t0", "t1", "t2", "t3"] {
        events.blocking_send(bare_buy(tid)).unwrap();
    }
    wait_for_snapshot(&cell, 5, "the long of 4", |s| {
        s.portfolio.venues.iter().flat_map(|v| v.positions.iter()).any(|p| p.size == 4.0)
    });
    match mover {
        Mover::Mount => bar(60_000),
        Mover::Operator => {
            handle.send_command(Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
                symbol: "BTCUSDT.P".into(),
                order_type: vike_model::OrderType::TakeProfit,
                trigger_price: Some(101.0),
                ..limit_on("binance", "", -1, 4.0, 100.9)
            }))))
        }
    }
    wait_for_snapshot(&cell, 5, "the take-profit", |s| !s.orders.is_empty());
    let old = first_order(&cell.load_full());
    send(&answered(&old));
    send(&tp_fill(&old, "p1", 1.0));
    wait_for_snapshot(&cell, 5, "the take-profit filled 1", |s| {
        s.orders
            .iter()
            .any(|o| o.order_client_id == key(&old) && o.status == OrderStatus::PartiallyFilled)
    });

    match mover {
        Mover::Mount => bar(120_000),
        Mover::Operator => handle.send_command(Command::Order(OrderIntent::Modify {
            order_client_id: key(&old),
            new_qty: None,
            new_price: Some(100.8),
            new_trigger_price: None,
        })),
    }
    let begun = [
        vike_core::NoteCoreOrderId::ModifyBegunLimit,
        vike_core::NoteCoreOrderId::ModifyBegunStopLimit,
    ];
    wait_for_snapshot(&cell, 5, "the modify began: the old take-profit is being cancelled", |s| {
        s.recent_events.iter().any(|l| begun.iter().any(|w| **l == *w.word()))
    });
    fill();
    match shape {
        InCancel::FoldedFill => {
            send(&tp_fill(&old, "p2", 1.0));
            send(&[canceled(&old, None)]);
        }
        InCancel::StatedThenLateFill => send(&[canceled(&old, Some(2.0))]),
        InCancel::StatedAllFilled => {
            send(&[canceled(&old, Some(4.0))]);
            send(&tp_fill(&old, "p2", 3.0));
            // The ending dirties nothing a publish waits on (the late fill is dropped): a settle's command does. The
            // FILLER goes after: its 1,100 delivered duplicates would push the line out of the 64-line ring.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                let s = settle(&handle);
                if s.recent_events.iter().any(|l| l.starts_with("OrderModifyRejected")) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the modify ended, nothing placed: {:?}",
                    s.recent_events
                );
            }
            fill();
            handle.shutdown_and_join();
            return (old, None);
        }
    }
    wait_for_snapshot(&cell, 30, "the replacement is placed once the old one is gone", |s| {
        s.orders.iter().any(|o| o.order_client_id != key(&old))
    });
    let new = replacement_of(&cell.load_full(), &old);
    if let InCancel::StatedThenLateFill = shape {
        send(&tp_fill(&old, "p2", 1.0));
    }
    send(&answered(&new));
    wait_for_snapshot(&cell, 5, "the replacement rests", |s| {
        s.orders.iter().any(|o| o.order_client_id == key(&new) && o.status == OrderStatus::Accepted)
    });
    fill();
    handle.shutdown_and_join();
    (old, Some(new))
}

/// **A cancel-first replacement is sized from JOURNALED counts, so every refold places what the live run did**
/// (`vike_core`'s `left_to_place`). binance's unflagged take-profit sell of 4 fills 1 and is moved (the plan: the 3
/// left), and 1 more fills while its cancel is in flight: folded before the `Canceled`, or stated by the `Canceled`
/// with the stream's fill a batch after the replacement is placed (binance's shape: the registry drops it). The
/// replacement goes at the 2 left, never the planned 3, its `MintedSubmit` says 2, and the replay fence and a crash
/// restore place the same 2 (the stated count rides the journaled `Canceled`, format 47). All 4 stated filled: nothing
/// is placed, and the refolds hold that too. For a mount's modify and an operator's, replay boundaries forced around
/// the cancel.
#[test]
fn a_cancel_first_replacement_sized_by_the_fills_in_its_cancel_refolds_as_live() {
    std::thread::scope(|s| {
        for shape in [InCancel::FoldedFill, InCancel::StatedThenLateFill, InCancel::StatedAllFilled]
        {
            for mover in [Mover::Mount, Mover::Operator] {
                s.spawn(move || {
                    let case = format!("{shape:?}, {mover:?}");
                    let dir = Scratch::reserved("modify-journal-cancel-first-filled-in-cancel");
                    let (old, new) = take_profit_run(&dir, mover, shape);
                    let minted: Vec<f64> = records(&dir)
                        .iter()
                        .filter_map(|r| match r {
                            JournalRecord::MintedSubmit { request, .. }
                                if request.order_client_id != key(&old) =>
                            {
                                Some(request.qty)
                            }
                            _ => None,
                        })
                        .collect();
                    let stated = !matches!(shape, InCancel::FoldedFill);
                    let format = Journal::latest_segment_version(&dir).unwrap();
                    // the base (format 50), above the stated count's step (47): no count raises it
                    assert_eq!(format, Some(50), "{case}");
                    let live = assert_refolds_as_live(&dir, &case);
                    let sized = |c: &str| {
                        live.iter()
                            .find(|(x, _)| x == c)
                            .map(|(_, mo)| (mo.request.qty, mo.filled_qty))
                    };
                    match (shape, new) {
                        (InCancel::StatedAllFilled, None) => {
                            assert!(minted.is_empty(), "{case}: nothing placed: {minted:?}");
                            assert_eq!(live.len(), 1, "{case}: only the old order");
                            assert_eq!(
                                sized(&old),
                                Some((4.0, 1.0)),
                                "{case}: PREMISE: the late 3 dropped"
                            );
                        }
                        (_, Some(new)) => {
                            assert_eq!(minted, [2.0], "{case}: the replacement's record");
                            let folded = if stated { 1.0 } else { 2.0 };
                            assert_eq!(
                                sized(&old),
                                Some((4.0, folded)),
                                "{case}: PREMISE: the old one's fills"
                            );
                            assert_eq!(
                                sized(&new),
                                Some((2.0, 0.0)),
                                "{case}: what was left, not 3"
                            );
                        }
                        (_, new) => panic!("{case}: replacement {new:?}"),
                    }
                });
            }
        }
    });
}

/// The live run at `dir` (its exit `Snapshot`) against both refolds of its records, the replay fence from its
/// first `Snapshot` and a crash restore of the records with only that `Snapshot` kept: the WHOLE first registry
/// (every order's status, terms, stamps and modify lineage), the `order_client_id_sequence` and the state hash. Returns the
/// live registry.
fn assert_refolds_as_live(dir: &Path, case: &str) -> Vec<(OrderClientId, vike_model::OrderRecord)> {
    let recs = records(dir);
    let (live, live_sequence, live_hash) = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { engines, order_client_id_sequence, hash, .. } => {
                Some((engines[0].registry.clone(), *order_client_id_sequence, *hash))
            }
            _ => None,
        })
        .expect("the exit Snapshot");

    let out = replay_offline::<OrderSessions>(dir)
        .unwrap_or_else(|e| panic!("{case}: the replay fence: {e:?}"));
    assert_eq!(out.engines[0].registry, live, "{case}: the replay's registry");
    assert_eq!(
        out.order_client_id_sequence, live_sequence,
        "{case}: the replay's order_client_id_sequence"
    );
    assert_eq!(out.final_hash, live_hash, "{case}: the replay's state hash");

    let crash = Scratch::reserved("modify-journal-crash");
    let mut snaps = 0;
    rewrite_journal(
        &crash,
        recs.into_iter()
            .filter(|r| {
                !matches!(r, JournalRecord::Snapshot { .. }) || {
                    snaps += 1;
                    snaps == 1
                }
            })
            .collect(),
    );
    let restored = restore_from_journal(&crash, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("a Snapshot");
    assert_eq!(restored.engines[0].registry, live, "{case}: the restore's registry");
    assert_eq!(
        restored.order_client_id_sequence, live_sequence,
        "{case}: the restore's order_client_id_sequence"
    );
    assert_eq!(
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(
            &restored.engines
        )),
        live_hash,
        "{case}: the restore's hash"
    );
    live
}

/// **A cancel-first modify refolds as the live run whatever the REPLAY core's batches are.** A replay core
/// never places a replacement at its own drain-loop boundary and reads no clock there; the journal's
/// `MintedSubmit` naming what it `replaces` places it, at that record's stamp. `FILLER` (more than the
/// replay core's `batch_max` of 1024) FORCES a replay boundary between the Modify and the venue's cancel
/// (where a clock read shifted every later stamp) and another after the replacement rests (where the
/// replay core placed it again, or placed it only after its answer had been folded). For a mount's modify
/// and an operator's, under a v1 and a v2 order client id session, three times each (the four cases of a round side
/// by side: each has its own cores and directory).
#[test]
fn a_cancel_first_modify_refolds_as_live_across_replay_batch_boundaries() {
    const FILLER: usize = 1_100; // > `CoreConfig::batch_max` (1024)
    for rep in 0..3 {
        std::thread::scope(|s| {
            for session in ["cafef00d", "Wk3x9q2m7d1p4"] {
                for mover in [Mover::Mount, Mover::Operator] {
                    s.spawn(move || {
                        let case = format!("rep {rep}, session {session}, {mover:?}");
                        let dir = Scratch::reserved("modify-journal-cancel-first-boundaries");
                        let (old, new) = cancel_first_run(&dir, session, mover, FILLER);
                        let live = assert_refolds_as_live(&dir, &case);
                        let status =
                            |c: &str| live.iter().find(|(x, _)| x == c).map(|(_, mo)| mo.status);
                        assert_eq!(
                            (live.len(), status(&old), status(&new)),
                            (2, Some(OrderStatus::Canceled), Some(OrderStatus::Accepted)),
                            "{case}: PREMISE: the old limit and its one replacement"
                        );
                    });
                }
            }
        });
    }
}

/// **A mount whose only records after the base `Snapshot` are its Modify mints its replacement as live, past
/// the `R` cap too.** A v2 session on a binance perpetual whose 10-character broker code leaves the id no
/// room for `R` (`order_client_id_shape_for`'s fit): every replacement is a FRESH mint, labelled by its owner. The
/// refolds start from a `Snapshot` taken after the strategy's stop rests, every record before it gone (as a prune
/// leaves the journal), so the mount's only records after it are its Modify (an order client id, no venue) and the
/// venue's answers. The replay core holds the mount that `Snapshot` names, owns its stop, and mints the
/// replacement `S` + the mount's code, byte for byte as live (an engine's `E` + `0000` without it).
#[test]
fn a_mount_named_only_by_the_snap_mints_its_replacement_past_the_r_cap_as_live() {
    let dir = Scratch::reserved("modify-journal-snap-only-mount");
    let code = OrderClientIdStrategyCode::parse("00A3");
    let mount = Mount {
        order_client_id_code: code,
        ..mount_of(
            vike_model::Venue::Binance,
            "BTCUSDT.P",
            "1m",
            Box::new(StopThenMove { bars: 0, stop: None }),
        )
    };
    let mut engine =
        engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default());
    engine.broker_code_len = 10;
    let handle = CoreJoinGuard::new(spawn_core(
        engine,
        CoreConfig {
            strategy: Some(mount),
            order_client_id_session: Some(("Wk3x9q2m7d1p4".into(), 0)),
            ..config(&dir)
        },
    ));
    let cell = handle.snapshot_cell();
    let events = handle.event_sender();
    let long_of = |n: f64| {
        wait_for_snapshot(&cell, 5, "the long", |s| {
            s.portfolio.venues.iter().flat_map(|v| v.positions.iter()).any(|p| p.size == n)
        });
    };
    for tid in ["t0", "t1", "t2", "t3"] {
        events.blocking_send(bare_buy(tid)).unwrap();
    }
    long_of(4.0);
    close_binance_bar(&handle, "BTCUSDT.P", ohlc_bar(60_000, 100.0, 101.0, 99.0, 100.0));
    wait_for_snapshot(&cell, 5, "the strategy's stop", |s| !s.orders.is_empty());
    let old = first_order(&cell.load_full());
    for event in answered(&old) {
        events.blocking_send(event).unwrap();
    }
    // four more journaled buys: a cadence `Snapshot` falls after the stop rests and before the Modify
    for tid in ["t4", "t5", "t6", "t7"] {
        events.blocking_send(bare_buy(tid)).unwrap();
    }
    long_of(8.0);
    close_binance_bar(&handle, "BTCUSDT.P", ohlc_bar(120_000, 100.0, 101.0, 99.0, 100.0));
    wait_for_snapshot(&cell, 5, "the replacement is in the book", |s| {
        s.orders.iter().any(|o| o.order_client_id != key(&old))
    });
    let new = replacement_of(&cell.load_full(), &old);
    for event in answered(&new) {
        events.blocking_send(event).unwrap();
    }
    events
        .blocking_send(Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(old.as_str()),
            timestamp: 2,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }))
        .unwrap();
    wait_for_snapshot(&cell, 5, "the old stop is gone and the new one rests", |s| {
        s.orders.iter().any(|o| o.order_client_id == key(&old) && o.status == OrderStatus::Canceled)
            && s.orders
                .iter()
                .any(|o| o.order_client_id == key(&new) && o.status == OrderStatus::Accepted)
    });
    handle.shutdown_and_join();

    let parts = |id: &str| match parse_order_client_id(id) {
        Some(OrderClientIdReading::V2(p)) => (p.src, Some(p.strat), p.generation),
        other => panic!("{id}: not a v2 id: {other:?}"),
    };
    assert_eq!(
        parts(&new),
        (OrderClientIdSource::Strategy, code, 0),
        "PREMISE: a fresh mint, the mount's"
    );

    // The journal from the last `Snapshot` before the Modify on: the mount's other records are gone.
    let recs = records(&dir);
    let is_modify = |r: &JournalRecord| {
        matches!(r, JournalRecord::StrategySubmit { intent: OrderIntent::Modify { .. }, .. })
    };
    let modify = recs.iter().position(is_modify).expect("the mount's Modify");
    let base = recs[..modify]
        .iter()
        .rposition(|r| matches!(r, JournalRecord::Snapshot { .. }))
        .expect("a Snapshot before the Modify");
    let cut_recs: Vec<JournalRecord> = recs.into_iter().skip(base).collect();
    assert!(
        cut_recs.iter().all(|r| !matches!(r, JournalRecord::StrategySubmit { .. }) || is_modify(r)),
        "PREMISE: no record after the base names the mount's venue"
    );
    let cut = Scratch::reserved("modify-journal-snap-only-cut");
    rewrite_journal(&cut, cut_recs);
    let live = assert_refolds_as_live(&cut, "a mount named only by the Snapshot");
    assert!(live.iter().any(|(c, _)| *c == new), "the live registry holds {new}");
}
