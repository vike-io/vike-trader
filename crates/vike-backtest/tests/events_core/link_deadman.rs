//! **The live core's link dead-man trip and a backtest's `LinkDeadman` point keep the same orders** (decision 0343).
//! One book, written once against the `OrderBroker` seam ([`TripBook`]: a long, an opening buy limit and a reduce-only
//! sell stop under it), goes through two runs:
//!
//! - a LIVE core over a paper book (`vike_core::spawn_core`), its connection dead-man armed and the venue's link
//!   reported down until the grace runs out. The history core runs no link dead-man (`CoreStepper::new` refuses one),
//!   so this side is not a `[run] events = "core"` profile;
//! - the simulator, its `[[trading_status]]` schedule stepping into `LinkDeadman` at the next bar's open.
//!
//! Each side judges an order by `vike_risk::PolicyActions::DEAD_MAN_LINK_TRIP`. Each placed order hears the same end on
//! both: the market buy `Filled`, the limit `Canceled` by the user, and the stop no end, still resting.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use vike_core::{CoreConfig, Mount, spawn_core};
use vike_execution::link_deadman::DeadManLinkConfig;
use vike_execution::{Account, BalanceMode, Engine, StreamStatusUpdate};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::test_support::flat_bar_unit_volume;
use vike_model::events::CancelCause;
use vike_model::{
    DeadManAction, FeedStatus, OrderBroker, OrderEvent, OrderEventKind, OrderPlacement,
    OrderStrategyId, RiskLimits, Strategy, StreamWord, SymbolId, TradingState, TradingStatus,
    TradingStatusCause, Venue,
};
use vike_paper::{ExecutionClientPaper, replay_bars};
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig};

use super::kit::START;

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1m";
const MINUTE: i64 = 60_000;

/// What [`TripBook`] placed and heard, shared with the test across the live core's thread.
#[derive(Default)]
struct Heard {
    bars: usize,
    placed: Vec<OrderStrategyId>,
    ends: Vec<OrderEvent>,
}

/// The book: a market buy of 1 on the first bar, then on the second an opening buy limit at 50 and a reduce-only sell
/// stop at 50, which the flat bars at 100 never reach.
struct TripBook(Arc<Mutex<Heard>>);

impl<B: OrderBroker> Strategy<B> for TripBook {
    fn on_bar(&mut self, broker: &mut B, _bar: &Bar) {
        let mut heard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let orders: &[(i32, OrderPlacement, bool)] = match heard.bars {
            0 => &[(1, OrderPlacement::Market, false)],
            1 => &[
                (1, OrderPlacement::Limit { price: 50.0 }, false),
                (-1, OrderPlacement::Stop { trigger: 50.0 }, true),
            ],
            _ => &[],
        };
        heard.bars += 1;
        for &(side, order, reduce_only) in orders {
            let id = broker.place(SymbolId::OWN, "", side, 1.0, order, reduce_only);
            heard.placed.push(id);
        }
    }

    fn on_order_event(&mut self, _broker: &mut B, event: &OrderEvent) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).ends.push(*event);
    }
}

/// Each placed order's end as heard (`None`: it still works), in place order.
fn ends(heard: &Mutex<Heard>) -> Vec<(OrderStrategyId, Option<OrderEventKind>)> {
    let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
    let end =
        |id| heard.ends.iter().find(|e| e.order_strategy_id == Some(id) && e.kind.is_terminal());
    heard.placed.iter().map(|&id| (id, end(id).map(|e| e.kind))).collect()
}

/// Polls `done` every 10 ms; panics naming `what` after 30 s.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The simulator's run over all of `bars`, its schedule stepping into `LinkDeadman` at the third bar's open.
fn simulator_ends(bars: &[Bar]) -> Vec<(OrderStrategyId, Option<OrderEventKind>)> {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let point = TradingStatus::new(
        None,
        TradingState::Halted,
        TradingStatusCause::LinkDeadman,
        bars[2].timestamp,
    )
    .expect("the dead-man's cause halts");
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        trading_status: vec![point],
        ..StrategyEngineConfig::default()
    };
    let book = TripBook(Arc::clone(&heard));
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], book, params);
    engine.run();
    ends(&heard)
}

/// The live core's run over the first two of `bars` on a paper book, then the venue's link reported down until the
/// dead-man trips; the ends are read before the core shuts down.
fn core_ends(bars: &[Bar]) -> Vec<(OrderStrategyId, Option<OrderEventKind>)> {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    );
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(TripBook(Arc::clone(&heard))).into(),
    };
    let link_deadman = DeadManLinkConfig {
        grace: Duration::from_millis(200),
        action: DeadManAction::CancelAllAndHalt,
        venues: std::iter::once(VENUE).collect(),
        clock: None,
    };
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount),
            link_deadman: Some(link_deadman),
            ..CoreConfig::default()
        },
    );
    let interval = BarInterval::from_word(INTERVAL).expect("a bar interval");
    replay_bars(&handle.bar_sender(), VENUE, SYMBOL, interval, &bars[..2]);
    // the link goes down only once both orders rest, or the halt would refuse them instead
    let resting = || handle.snapshot().orders.iter().filter(|o| o.status.is_live()).count();
    wait_until("the limit and the stop rest", || resting() == 2);
    let down = StreamStatusUpdate {
        venue: VENUE,
        symbol: SYMBOL.into(),
        stream: StreamWord::from_word("depth").expect("a stream's word"),
        status: FeedStatus::Disconnected,
    };
    handle.tick_sender().stream_status(down).expect("the core is up");
    wait_until("the trip halts the venue and the limit's end is heard", || {
        handle.snapshot().trading_state == TradingState::Halted && ends(&heard)[1].1.is_some()
    });
    let heard_ends = ends(&heard);
    handle.shutdown_and_join();
    heard_ends
}

/// ⚠ **The parity**: the live core's trip and the simulator's point cancel the same opening limit and keep the same
/// reduce-only stop, each placed order hearing the same end on both engines (decision 0343).
#[test]
fn a_link_deadman_trip_on_the_core_and_a_scheduled_point_keep_the_same_orders() {
    let bars: Vec<Bar> = (0..3).map(|i| flat_bar_unit_volume(START + i * MINUTE, 100.0)).collect();
    let core = core_ends(&bars);
    let canceled = OrderEventKind::Canceled { cause: CancelCause::User, error: None };
    let kinds: Vec<_> = core.iter().map(|&(_, end)| end).collect();
    assert_eq!(
        kinds,
        [Some(OrderEventKind::Filled), Some(canceled), None],
        "PREMISE: the core's trip cancels the limit and keeps the stop"
    );
    assert_eq!(
        simulator_ends(&bars),
        core,
        "the simulator's point keeps what the core's trip keeps"
    );
}
