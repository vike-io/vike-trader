//! **An order event is lent the account's equity as it stands when it is delivered** (`CoreThread::kept_step_equity`,
//! `crates/vike-core/src/runtime/hot/strategy_drive.rs`): a bar step's equity is reused only by the deliveries of the fold
//! that stepped, never past a price written after it. Two series of one venue close in the same millisecond, each its
//! own live `Ingest::BarClose`: the mount on the first places a labelled limit at its close, the second's close then
//! moves the price of a position the account holds, and the order's answers come after both, at that same instant, from
//! a venue that answers by message. Nothing in the moment cache's key (the account's write count, the clock, the
//! engine layout) moves between the step and the `Accepted`: only the price write does, so a reuse keyed on it alone
//! would lend the hook the equity from before the second close.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use vike_order_sessions::OrderSessions;

use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, LiveBroker};
use vike_execution::testing::accept_submit;
use vike_execution::{
    Account, BalanceMode, BarUpdate, Engine, ExecutionClient, Ingest, PositionEntry,
};
use vike_marketdata::Bar;
use vike_model::events::{Event, PositionSide};
use vike_model::{
    OrderBroker, OrderEvent, OrderEventKind, OrderPlacement, OrderRequest, RiskLimits, Strategy,
    Venue,
};
use vike_risk::RiskGate;

const HOUR: i64 = 3_600_000;
const START: i64 = 1_700_000_000_000 - 1_700_000_000_000 % HOUR;
/// The mounted series' symbol, and the symbol of the position the account holds (no mount hears it).
const OWN: &str = "BTCUSDT";
const HELD: &str = "ETHUSDT";

/// A venue that answers by message: `submit` queues its `Submitted` and `Accepted` in `answers`, which the test sends
/// as `Ingest::Event`s, and the client itself polls nothing (no pump delivers them early).
struct AnswersByMessage(Arc<Mutex<VecDeque<Event>>>);

impl ExecutionClient for AnswersByMessage {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        accept_submit(&mut self.0.lock().expect("answers"), request);
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn poll_events(&mut self) -> Option<Event> {
        None
    }
}

/// What the mount read: its second bar's equity (where it places), and the equity its order's `Accepted` hook is lent.
#[derive(Default)]
struct Seen {
    step: Option<f64>,
    accepted: Option<f64>,
}

/// Places one labelled limit buy, far below the market, at its second bar; records the equity there and at `Accepted`.
struct PlaceOnSecondBar {
    bars: usize,
    seen: Arc<Mutex<Seen>>,
}

impl Strategy<LiveBroker<'_>> for PlaceOnSecondBar {
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        self.bars += 1;
        if self.bars == 2 {
            self.seen.lock().expect("seen").step = Some(OrderBroker::equity(b));
            let own = b.symbol(OWN).expect("its own symbol");
            b.place(own, "entry", 1, 0.001, OrderPlacement::Limit { price: 1.0 }, false);
        }
    }
    fn on_order_event(&mut self, b: &mut LiveBroker, event: &OrderEvent) {
        if matches!(event.kind, OrderEventKind::Accepted) {
            self.seen.lock().expect("seen").accepted = Some(OrderBroker::equity(b));
        }
    }
}

fn bar_close(symbol: &str, open_ms: i64, close: f64) -> Ingest {
    Ingest::BarClose(BarUpdate {
        venue: Venue::Sim,
        symbol: symbol.into(),
        interval: vike_marketdata::test_support::bar_interval("1h"),
        bar: Bar::ohlcv(open_ms, close, close + 1.0, close - 1.0, close, 1.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    })
}

#[test]
fn an_accepted_after_a_later_close_of_the_same_millisecond_is_lent_the_equity_including_that_close()
{
    let answers = Arc::new(Mutex::new(VecDeque::new()));
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        AnswersByMessage(Arc::clone(&answers)),
        Venue::Sim,
        OWN,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_extra_symbols(vec![HELD.into()]);
    // one unit of the held symbol, bought at 900: its closes value it, and nothing else moves the equity
    engine.account.positions.insert(
        (vike_model::InstrumentKey::new(Venue::Sim, HELD), PositionSide::Both),
        PositionEntry { size: 1.0, average_price: 900.0, ..PositionEntry::default() },
    );
    let strategy = Box::new(PlaceOnSecondBar { bars: 0, seen: Arc::clone(&seen) });
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount_of(Venue::Sim, OWN, "1h", strategy)),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    // the first close of both series: the held symbol priced at 1,000
    stepper.at(START + HOUR);
    stepper.send(bar_close(OWN, START, 100.0));
    stepper.send(bar_close(HELD, START, 1_000.0));
    // the second close, ONE millisecond for everything below: the mount places at its close, the held symbol's close
    // follows (a late bar of the moment that went ahead) at 1,100, then the venue answers
    stepper.at(START + 2 * HOUR);
    stepper.send(bar_close(OWN, START + HOUR, 101.0));
    stepper.send(bar_close(HELD, START + HOUR, 1_100.0));
    let queued: Vec<Event> = answers.lock().expect("answers").drain(..).collect();
    assert_eq!(queued.len(), 2, "the mount's order was submitted once (Submitted, Accepted)");
    for event in queued {
        stepper.send(Ingest::Event(event));
    }
    assert_eq!(stepper.fault(), None, "the core faulted");
    let seen = seen.lock().expect("seen");
    let step = seen.step.expect("the mount's second bar stepped");
    let accepted = seen.accepted.expect("the order's Accepted reached the mount");
    let engine = stepper.engine(0);
    let now = engine.sizing_equity(engine.equity_seed, &engine.price_config);
    assert_ne!(step.to_bits(), now.to_bits(), "the held symbol's second close moved the equity");
    assert_eq!(
        accepted.to_bits(),
        now.to_bits(),
        "the Accepted's hook was lent {accepted}, not the equity after the second close ({now}); the step's was {step}"
    );
}
