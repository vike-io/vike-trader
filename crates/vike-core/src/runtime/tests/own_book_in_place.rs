//! A history core's own-book fold (`CoreThread::fold_own_book_in_place`) against the bus's: one scripted session of
//! a mounted strategy on a paper book (market, limit, a modify, a reduce-only stop and its cancel, a bracket whose
//! exits are an OCO pair, a `gtd` limit that expires, a reversal) folded once with the book's events folded where they
//! are handed over (a bus that drops what it folded, no journal, no execution report) and once through
//! `EventBus::publish` (a bus that keeps its log). Every hook the strategy heard, with every number it read, and the
//! engine's state hash are the same.
//!
//! **A born order** (plan D's C2, decision 0310's amendment of 2026-12-05): on a history core whose book answers
//! typed, a drain's submit is answered by return (`CoreThread::answers_by_return`) and folded where the pump after it
//! would have folded it (`CoreThread::fold_born`); its twin
//! (`CoreCold::answers_by_queue`) takes the same answers through the book's queue and the pump. Every hook, every
//! number and the engine's state are the same, verb by verb, and the births happen for exactly the verbs the table
//! names (`vike_execution::births_on_this_thread`, debug builds).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_order_sessions::test_support::key;

use crate::testkit::mount_of;
use crate::{CoreConfig, LiveBroker};
use vike_execution::{Account, BalanceMode, BarUpdate, Engine, Ingest};
use vike_marketdata::Bar;
use vike_model::SymbolId;
use vike_model::{
    Fill, OrderBroker, OrderEvent, OrderPlacement, OrderStrategyId, RiskLimits, Strategy,
    TimeInForce,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

#[path = "own_book_in_place/in_place_fold.rs"]
#[cfg(test)]
mod in_place_fold;

#[path = "own_book_in_place/born_orders.rs"]
#[cfg(test)]
mod born_orders;

#[path = "own_book_in_place/plain_modify.rs"]
#[cfg(test)]
mod plain_modify;

const HOUR: i64 = 3_600_000;
const START: i64 = 1_700_000_000_000;

/// The session's verbs, by bar, and every hook it hears with what it read; the ids of the limit it modifies and the
/// stop it cancels.
struct Tour {
    heard: Arc<Mutex<Vec<String>>>,
    limit: Option<OrderStrategyId>,
    stop: Option<OrderStrategyId>,
}

impl Tour {
    fn note(&self, line: String) {
        self.heard.lock().unwrap().push(line);
    }
}

impl Strategy<LiveBroker<'_>> for Tour {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let k = (bar.timestamp - START) / HOUR;
        let close = bar.close;
        self.note(format!(
            "bar {k} position {} equity {:#x} price {:#x}",
            broker.position_now().0.to_bits(),
            broker.equity.to_bits(),
            broker.price.to_bits()
        ));
        match k {
            2 => {
                broker.place(SymbolId::OWN, "m1", 1, 1.0, OrderPlacement::Market, false);
            }
            4 => {
                let limit = OrderPlacement::Limit { price: close * 1.05 };
                self.limit = Some(broker.place(SymbolId::OWN, "l1", -1, 0.5, limit, false));
            }
            5 => broker.modify(self.limit.expect("placed"), None, Some(close * 1.001), None),
            7 => {
                let stop = OrderPlacement::Stop { trigger: close * 0.9 };
                self.stop = Some(broker.place(SymbolId::OWN, "s1", -1, 0.5, stop, true));
            }
            9 => broker.cancel(self.stop.expect("placed")),
            11 => broker.submit_bracket(1, 1.0, None, close * 0.97, close * 1.03),
            15 => {
                broker.submit_limit_time_in_force(
                    SymbolId::OWN,
                    1,
                    1.0,
                    close * 0.5,
                    TimeInForce::Gtd,
                    Some(bar.timestamp + 2 * HOUR),
                );
                // given the mount's next id, so its expiry is heard: an inherent verb's order has no id and reports
                // no order event (decision 0313), and `place` names no lifetime
                let id = broker.ids.mint();
                if let Some(s) = broker.buffer().submissions.last_mut() {
                    s.id = Some(id);
                }
            }
            20 => {
                broker.place(SymbolId::OWN, "m2", -1, 3.0, OrderPlacement::Market, false);
            }
            _ => {}
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &Fill) {
        self.note(format!(
            "fill {} {:#x} {:#x} {:#x} {} {:?} position {:#x} equity {:#x}",
            fill.side,
            fill.size.to_bits(),
            fill.price.to_bits(),
            fill.commission.to_bits(),
            fill.timestamp,
            fill.order_strategy_id,
            broker.position_now().0.to_bits(),
            broker.equity.to_bits()
        ));
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &OrderEvent) {
        self.note(format!(
            "event {:?} {:?} equity {:#x}",
            event.order_strategy_id,
            event.kind,
            broker.equity.to_bits()
        ));
    }
}

/// The session's `k`-th 1h bar: a price that climbs, falls through the bracket's stop and climbs back.
fn bar(k: i64) -> Bar {
    let close = 100.0 + 4.0 * (((k % 16) as f64) - 8.0).abs();
    let open = 100.0 + 4.0 * ((((k + 15) % 16) as f64) - 8.0).abs();
    Bar {
        timestamp: START + k * HOUR,
        open,
        high: open.max(close) * 1.01,
        low: open.min(close) * 0.99,
        close,
        volume: 50.0,
        symbol: None,
    }
}

/// The session folded with the own books' events folded in place (`in_place`) or through the bus: what the strategy
/// heard and the engine's state hash. The core is assembled as `crate::history::CoreStepper::new` assembles one (its
/// engines prepared, the history clock, no ring, finished orders freed, the book's own trade ids trusted), with the
/// bus the only difference, and whether the book answers typed (`typed`, decision 0310).
fn session(in_place: bool, typed: bool, order_client_id_session: &str) -> (Vec<String>, u64) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let tour = Box::new(Tour { heard: Arc::clone(&heard), limit: None, stop: None });
    let ran = session_of(tour, (in_place, typed, true), order_client_id_session);
    let heard = heard.lock().unwrap().clone();
    (heard, ran.hash)
}

/// What a session left: the engine's state hash, whether its registry filed its orders by their text and whether the
/// core built its name index (a question by name, plan D's N2), the orders born at each bar (plan D's C2: none counted
/// in a release build) and the answers the engine dropped for an order it did not hold.
struct Ran {
    hash: u64,
    filed_by_key: bool,
    names_indexed: bool,
    births: Vec<u64>,
    dropped: u64,
}

/// The orders this thread's engines folded born so far (`vike_execution::births_on_this_thread`).
#[cfg(debug_assertions)]
fn births_now() -> u64 {
    vike_execution::births_on_this_thread()
}

/// A release build counts no birth.
#[cfg(not(debug_assertions))]
fn births_now() -> u64 {
    0
}

/// The orders this thread's registries registered as flat rows so far
/// (`vike_execution::execution_engine::flat_rows_on_this_thread`).
#[cfg(debug_assertions)]
fn flat_rows_now() -> u64 {
    vike_execution::execution_engine::flat_rows_on_this_thread()
}

/// A release build counts no flat row.
#[cfg(not(debug_assertions))]
fn flat_rows_now() -> u64 {
    0
}

/// The typed answers this thread's cores folded in place since the last ask, by copy of
/// `CoreThread::fold_book_in_place`: `[PLAIN][SCOPED]` (`hot/ingest.rs`'s `BOOK_FOLDS`, emptied by the ask).
fn book_folds_taken() -> [[u64; 2]; 2] {
    crate::runtime::hot::ingest::BOOK_FOLDS.with(std::cell::Cell::take)
}

/// A session's core: the strategy mounted on a paper book ([`session_core`]).
type SessionCore = crate::runtime::CoreThread<ExecutionClientPaper>;

/// [`session`]'s run of `strategy`, with `freeing` the history core's registry (`OrderRegistry::free_finished`; off,
/// its orders are kept as a live engine keeps them and its verbs lower by text).
fn session_of(
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    shape: (bool, bool, bool),
    order_client_id_session: &str,
) -> Ran {
    session_by(strategy, shape, false, order_client_id_session)
}

/// [`session_of`], on the twin whose books answer every submit through their queue when `by_queue`
/// (`CoreCold::answers_by_queue`).
fn session_by(
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    shape: (bool, bool, bool),
    by_queue: bool,
    order_client_id_session: &str,
) -> Ran {
    let (mut core, now) = session_core(strategy, shape, by_queue, false, order_client_id_session);
    let mut births = Vec::new();
    for k in 0..40 {
        let before = births_now();
        now.store(START + (k + 1) * HOUR, Ordering::Relaxed);
        core.dispatch(Ingest::BarClose(BarUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: vike_marketdata::test_support::bar_interval("1h"),
            bar: bar(k),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        }));
        core.dispatch_applied_fills();
        births.push(births_now() - before);
    }
    ran(&core, births)
}

/// What `core` left after its session, its births counted bar by bar.
fn ran(core: &SessionCore, births: Vec<u64>) -> Ran {
    Ran {
        hash: vike_order_sessions::test_support::in_table(|| {
            vike_execution::engine_snapshot::state_hash(&[core.hot.engine.snapshot_state()])
        }),
        filed_by_key: core.hot.engine.registry.filed_by_key(),
        names_indexed: core.hot.orders.names_indexed(),
        births,
        dropped: core.hot.engine.events_dropped_order_unknown,
    }
}

/// The core [`session_by`] drives, and its clock; `paper`: its engine STATED paper, so a quote is its book's clock
/// (`CoreThread::quote_paper_books`).
fn session_core(
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    (in_place, typed, freeing): (bool, bool, bool),
    by_queue: bool,
    paper: bool,
    order_client_id_session: &str,
) -> (SessionCore, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(START));
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount_of(vike_model::Venue::Sim, "BTCUSDT", "1h", strategy)),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        recent_events_cap: 0,
        // one session for both runs, so both mint the same order client ids
        order_client_id_session: Some((order_client_id_session.to_string(), 0)),
        ..CoreConfig::default()
    };
    let book = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        if typed { book.answering_typed() } else { book },
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    if paper {
        engine.set_tier(vike_model::AccountTier::Paper);
    }
    let mut extras = Vec::new();
    crate::runtime::prepare_engines(&mut engine, &mut extras, &config);
    if freeing {
        engine.registry.free_finished();
    }
    engine.trust_own_book_trade_ids();
    let mut core = crate::runtime::test_support::core_of(engine, extras, config);
    if in_place {
        core.hot.bus.drop_folded_events();
    }
    core.cold.answers_by_queue = by_queue;
    (core, now)
}
