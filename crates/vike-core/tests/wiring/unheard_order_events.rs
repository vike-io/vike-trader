//! **A strategy is handed only the order events and fills it declares it hears, and trades exactly as one that hears
//! them all** (decision 0313's `vike_model::Strategy::hears_order_events` and `vike_model::Strategy::hears`; the core
//! keeps only the ends of a batch when no mount hears an update,
//! `crates/vike-core/src/runtime/strategy_drive/order_events.rs`'s `keep_order_ends`). One strategy, run through the
//! history stepper on a paper engine under four declarations: it flips a market position every few bars and rests a
//! limit far from the market that it cancels a bar later, so its orders bring `Accepted`, `Filled` (on its fill) and
//! `Canceled` (an end on the order-event lane, which the core's own bookkeeping still notes). Hearing every kind, its
//! hooks count every event and fill; deaf to order events, it counts no event; hearing their ends alone
//! (`vike_tactics::RuleRun`'s declaration), every end and no `Accepted`; deaf to fills, no fill and still every end. The
//! final equity is the same bits in every run, and the fills and closed trades wherever they are heard.

use std::sync::{Arc, Mutex};

use vike_core::CoreConfig;
use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::{
    Fill, InstrumentKey, OrderBroker, OrderEvent, OrderPlacement, OrderStrategyId, RiskLimits,
    SeriesKey, Strategy, StrategyHears, SymbolId, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

const OWN: &str = "BTCUSDT";
const HOUR: i64 = 3_600_000;
const START: i64 = 1_577_836_800_000;
const BARS: usize = 400;

/// What one run's strategy heard: its fills' and closed trades' bits, and how many order events reached its hook.
#[derive(Default)]
struct Heard {
    fills: Vec<[u64; 5]>,
    trades: Vec<[u64; 4]>,
    events: usize,
    ends: usize,
}

/// Flips a market position every fifth bar; every seventh bar rests a buy limit far below the market, cancelled at the
/// next bar. Answers `hears_order_events` with `events` and `hears` with `hears`.
struct FlipAndRest {
    events: bool,
    hears: StrategyHears,
    bar: usize,
    side: i32,
    resting: Option<OrderStrategyId>,
    heard: Arc<Mutex<Heard>>,
}

impl<B: OrderBroker> Strategy<B> for FlipAndRest {
    fn hears_order_events(&self) -> bool {
        self.events
    }
    fn hears(&self) -> StrategyHears {
        self.hears
    }
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        self.bar += 1;
        if let Some(id) = self.resting.take() {
            b.cancel(id);
        }
        if self.bar.is_multiple_of(7) {
            let id = b.place(
                SymbolId::OWN,
                "rest",
                1,
                0.5,
                OrderPlacement::Limit { price: bar.close / 2.0 },
                false,
            );
            self.resting = Some(id);
        }
        if self.bar.is_multiple_of(5) {
            let qty = if self.side == 0 { 1.0 } else { 2.0 };
            self.side = if self.side > 0 { -1 } else { 1 };
            b.place(SymbolId::OWN, "", self.side, qty, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, b: &mut B, fill: &Fill) {
        let mut heard = self.heard.lock().expect("heard");
        heard.fills.push([
            fill.timestamp as u64,
            fill.side as u64,
            fill.size.to_bits(),
            fill.price.to_bits(),
            fill.fee.to_bits(),
        ]);
        let booked = heard.trades.len();
        if let Some(rows) = b.closed_trades() {
            let rows: Vec<[u64; 4]> = rows[booked..]
                .iter()
                .map(|t| {
                    [
                        t.entry_price.to_bits(),
                        t.exit_price.to_bits(),
                        t.qty.to_bits(),
                        t.net.to_bits(),
                    ]
                })
                .collect();
            heard.trades.extend(rows);
        }
    }
    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        let mut heard = self.heard.lock().expect("heard");
        heard.events += 1;
        heard.ends += usize::from(event.kind.is_terminal());
    }
}

/// `n` 1h bars of a deterministic walk around 30 000.
fn walk(n: usize) -> Vec<Bar> {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut price = 30_000.0;
    let symbol = Some(vike_marketdata::Symbol::new(OWN));
    (0..n)
        .map(|k| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let noise = (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
            let open = price;
            price += 0.05 * (30_000.0 - price) + 0.02 * price * noise;
            let (high, low) = (open.max(price) * 1.001, open.min(price) / 1.001);
            Bar { symbol, ..Bar::ohlcv(START + k as i64 * HOUR, open, high, low, price, 10.0) }
        })
        .collect()
}

/// One run of [`FlipAndRest`] declaring `events` and `hears`: what it heard and the final equity's bits.
fn run(events: bool, hears: StrategyHears) -> (Heard, u64) {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let strategy =
        FlipAndRest { events, hears, bar: 0, side: 0, resting: None, heard: Arc::clone(&heard) };
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(Venue::Binance, OWN, 0.0, 0.0, 0.0)
            .without_fill_capture()
            .answering_typed(),
        Venue::Binance,
        OWN,
    );
    engine.set_tier(vike_model::AccountTier::Paper);
    let mount = mount_of(Venue::Binance, OWN, "1h", Box::new(strategy));
    let config =
        CoreConfig { seed_cash: 1_000_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let interval = BarInterval::from_word("1h").expect("a bar interval");
    let key = SeriesKey { instrument: InstrumentKey::new(Venue::Binance, OWN), interval };
    let series = core.series(key, Arc::new(walk(BARS)));
    core.run(&[series]);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let equity = core.finish().portfolio.equity.to_bits();
    let heard = Arc::into_inner(heard).expect("the core is dropped").into_inner().expect("lock");
    (heard, equity)
}

#[test]
fn a_strategy_deaf_to_its_order_events_hears_none_and_trades_the_same_bits() {
    let (hearing, hearing_equity) = run(true, StrategyHears::ALL);
    let (deaf, deaf_equity) = run(false, StrategyHears::ALL);
    // the run trades, and a hearing strategy is told every outcome, its cancels' ends among them
    assert!(hearing.fills.len() > 40, "the run trades: {} fills", hearing.fills.len());
    assert!(
        hearing.events > hearing.fills.len(),
        "{} events for {} fills",
        hearing.events,
        hearing.fills.len()
    );
    assert!(
        hearing.ends > hearing.fills.len(),
        "the cancels' ends reach a hearing strategy: {}",
        hearing.ends
    );
    assert_eq!(deaf.events, 0, "a strategy deaf to its order events is handed none");
    assert_eq!(deaf.fills, hearing.fills, "the fills");
    assert_eq!(deaf.trades, hearing.trades, "the closed trades");
    assert_eq!(deaf_equity, hearing_equity, "the final equity's bits");
}

/// `vike_tactics::RuleRun`'s declaration: its orders' ends, no update. Every end reaches it, no `Accepted` does, and
/// it trades the same bits.
#[test]
fn a_strategy_hearing_its_orders_ends_alone_is_handed_no_accepted_and_trades_the_same_bits() {
    let (hearing, hearing_equity) = run(true, StrategyHears::ALL);
    let (ends, ends_equity) = run(true, StrategyHears::ALL.without(StrategyHears::ORDER_UPDATES));
    assert_eq!(ends.ends, hearing.ends, "every end reaches it");
    assert_eq!(ends.events, ends.ends, "and nothing else: no `Accepted`");
    assert!(hearing.events > hearing.ends, "a strategy hearing every kind is told its updates");
    assert_eq!(ends.fills, hearing.fills, "the fills");
    assert_eq!(ends.trades, hearing.trades, "the closed trades");
    assert_eq!(ends_equity, hearing_equity, "the final equity's bits");
}

/// Deaf to its fills: no `on_fill` reaches it, its order's end on a fill still does (alone, on the fill's delivery),
/// its ledger books every fill, and it trades the same bits.
#[test]
fn a_strategy_deaf_to_its_fills_is_handed_none_and_its_ledger_books_them() {
    let (hearing, hearing_equity) = run(true, StrategyHears::ALL);
    let (deaf, deaf_equity) = run(true, StrategyHears::ALL.without(StrategyHears::FILLS));
    assert!(!hearing.fills.is_empty());
    assert!(deaf.fills.is_empty(), "no fill reaches it");
    assert_eq!(deaf.ends, hearing.ends, "every end still does, a fill's `Filled` among them");
    assert_eq!(deaf.events, hearing.events, "and every update");
    assert_eq!(deaf_equity, hearing_equity, "the final equity's bits");
}
