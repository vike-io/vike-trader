//! **The backtest's own bar loop, and the order paths a strategy file runs in it**: one account over a paper book with
//! no costs, `1h` bars made in memory (`crates/vike-core/benches/core_stepper.rs`'s `bars`, the same LCG and seed;
//! nothing is written to disk), filed once and folded by `vike_core::history::CoreStepper::run_sampled` with the sink
//! [`Curve`], as `crates/vike-backtest/src/run/core_route.rs`'s `drive` runs a backtest. Every other F0 row runs
//! `CoreStepper::run`, whose sink is `()`: another compiled copy of the loop. The F0 rows `sampled-core <bars> <shape>`
//! (`crates/vike-core/benches/core_stepper.sh`'s `f0`), a row per BAR.
//!
//! In its own binary, as `tick_stepper.rs` is: the sampled copy of the run and the cold order paths below are built
//! only here, so no other bench's codegen moves.
//!
//! The strategy is [`Cycle`], on a period of 20 bars: bar 0 buys 1 at market, bar 10 closes what is held at market.
//! A shape adds ONE thing to it, and exists to make these functions run (all 0 instructions in every other row):
//!
//! - `market`: nothing added. The sampled copy of `crates/vike-core/src/runtime/hot/history.rs`'s `run_one`, and per step
//!   `crates/vike-core/src/history/types.rs`'s `CoreRead::engine` with the engine's `resolved_equity`.
//! - `close`: the mount fills at its bar's close (`CoreConfig::mount_fills_at_close`).
//!   `crates/vike-core/src/runtime/cold/ingest.rs`'s `closes_on_paper`, `hold_paper_close_now`, `open_step_tail` and
//!   `fill_held_closes_now`.
//! - `rules`: the account rules (`CoreConfig::account_rules`) and every lane of the pre-trade gate stated and passing,
//!   one far limit buy resting from the first bar, and every 5th cycle an entry of 2 (60 % of equity against the 50 %
//!   open-risk ceiling: cut, not refused). `crates/vike-core/src/runtime/cold/broker_drain.rs`'s
//!   `account_rules_order`, `account_rules_share`, `open_risk_held`, `tell_orders_resized` and `tell_resizes`.
//! - `denied`: on every 4th bar one refused order, in turn the strategy's own refusal (`OrderBroker::deny`) and a
//!   market order past the gate's `RiskLimits::max_notional_per_order`.
//!   `crates/vike-core/src/runtime/hot/broker_verbs.rs`'s `deny`, and the drain's and the gate's refusal arms down to the
//!   strategy's `Denied` event.
//! - `exits`: in the entry's `on_fill` a reduce-only stop 1.5 % below and a reduce-only limit 1.5 % above
//!   (`OrderBroker::place_exit_leg`, two verbs in one hook); in an exit's `on_fill` a cancel of its sibling; on bar 10,
//!   while still held, a cancel of both and the close. Both legs rest in the PAPER book. `broker_drain.rs`'s
//!   `drain_buffered_general`, `crates/vike-core/src/runtime/hot/conditional.rs`'s `arm_core_held_stop` (which
//!   arms nothing here), and each cancel by the order's number
//!   (`crates/vike-core/src/runtime/hot/numbered.rs`'s `cancel_by_number`).
//! - `group`: the same bracket as ONE order list (`OrderBroker::place_group`): the entry, and a stop and a limit child
//!   it arms, one cancelling the other. The order-list lane of `drain_buffered_general` and the contingency drive
//!   (`cold/ingest.rs`'s `contingency_fill_held`).
//! - `arms`: the engine is on `Venue::Ig` (symbol `BTCUSD`, its unit stated to the paper book as a node states it),
//!   whose capability row refuses a reduce-only stop, so the entry's stop is held by the CORE: `cold/conditional.rs`'s
//!   `arm_reduce_only_stop`, `crates/vike-core/src/runtime/cold/conditionals.rs`'s `submit_fired` and
//!   `release_fired`, and on every armed bar the core's own judge of its arms instead of the plain bar path. Bar 10's
//!   cancel finds NO order (an armed stop has no number until it fires), so the arm outlives the close until it
//!   fires or finds the book flat; the few cancels heard are fired stops caught before the book filled them.
//!
//! `--idle` anywhere: [`Cycle`] places nothing, so the run measures the loop and the sink alone.
//!
//! A run prints one line and THEN asserts that its shape's path ran ([`prove`]): a scenario the core silently refused
//! fails the bench instead of printing a quiet line.
//!
//! ```sh
//! cargo bench -p vike-core --bench sampled_stepper -- sampled-core 100000 exits
//! ```

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use vike_core::CoreConfig;
use vike_core::history::{CoreRead, CoreStepper, StepSink};
use vike_core::testkit::mount_of;
use vike_execution::{Account, BalanceMode, Engine, ExecutionClient};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, Symbol};
use vike_model::{
    AccountRules, ContingencyType, ContractValue, Fill, FillMode, InstrumentKey, MountId,
    OrderBroker, OrderEvent, OrderEventKind, OrderListLeg, OrderPlacement, OrderStrategyId,
    RefusalOrderDenial, RiskLimits, SeriesKey, Strategy, SymbolId, TimeInForce, Venue,
    mount_id_with,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

const INTERVAL: &str = "1h";
/// The order client id session every run mints under (an untagged v2 session, base 0): fixed, so a row's count does
/// not move with a random session's text.
const SESSION: &str = "W000000000000";
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const CASH: f64 = 100_000.0;
const DEFAULT_BARS: usize = 100_000;
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
/// [`Cycle`]'s period in bars, and the bar of it that closes.
const PERIOD: usize = 20;
const CLOSE_AT: usize = 10;
/// How far from the entry's price an exit rests: the price moves up to 1 % a bar, so it fires in most cycles.
const EXIT: f64 = 0.015;
/// `denied`'s ceiling on one order's value, and the size of the order that passes it (a unit is about 30 000).
const ORDER_VALUE_MAX: f64 = 100_000.0;
const OVERSIZE: f64 = 10.0;

/// What a row adds to [`Cycle`] (the module doc).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shape {
    Market,
    Close,
    Rules,
    Denied,
    Exits,
    Group,
    Arms,
}

impl Shape {
    fn of(word: &str) -> Shape {
        match word {
            "market" => Shape::Market,
            "close" => Shape::Close,
            "rules" => Shape::Rules,
            "denied" => Shape::Denied,
            "exits" => Shape::Exits,
            "group" => Shape::Group,
            "arms" => Shape::Arms,
            other => {
                panic!("shape `{other}`: market, close, rules, denied, exits, group or arms")
            }
        }
    }

    /// The venue of the engine: IG for `arms` (its row refuses a reduce-only stop), the simulated one elsewhere.
    fn venue(self) -> Venue {
        if self == Shape::Arms { Venue::Ig } else { Venue::Sim }
    }

    /// The symbol: on IG a name that states its dollar quote, which a broker's paper book asks of it
    /// (`crates/vike-paper/src/client.rs`'s `foreign_quote_refusal`).
    fn symbol(self) -> &'static str {
        if self == Shape::Arms { "BTCUSD" } else { "BTCUSDT" }
    }
}

/// `n` 1h bars: `core_stepper.rs`'s `bars` on its seed, copied (a bench names no other bench's item).
#[inline(never)]
fn bars(n: usize) -> Vec<Bar> {
    let mut state: u64 = SEED;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let anchor = 30_000.0;
    let mut price: f64 = anchor;
    (0..n)
        .map(|i| {
            let open = price;
            price += 0.02 * (anchor - price) + 0.02 * price * noise();
            let close = price;
            let wick = 1.0 + 0.004 * (noise() + 0.5);
            Bar {
                timestamp: START + i as i64 * HOUR,
                open,
                high: open.max(close) * wick,
                low: open.min(close) / wick,
                close,
                volume: 10.0 + 10.0 * (noise() + 0.5),
                symbol: None,
            }
        })
        .collect()
}

/// What [`Cycle`] asked and heard: the counts the line prints and [`prove`] reads.
#[derive(Default)]
struct Heard {
    fills: Vec<Fill>,
    /// Orders the cycle itself placed that should fill: its entries and its closes.
    placed: usize,
    /// Refusals asked for (`denied`), and cancels asked for.
    refusals: usize,
    cancels: usize,
    order_events: usize,
    terminal: usize,
    denied: usize,
    cancelled: usize,
    resized: usize,
    /// Fills of a stop leg, of a limit leg, with `FillMode::Close`, and stamped at the end of the last bar heard.
    stop_fills: usize,
    limit_fills: usize,
    at_close: usize,
    at_bar_end: usize,
    /// Orders the book rejected (`CoreStepper::rejections_total`), and the first one's refusal for a failed proof.
    rejected: u64,
    rejected_first: Option<String>,
}

/// The module doc's strategy; what it heard goes back to the run when the core drops it (the mount owns it).
struct Cycle {
    shape: Shape,
    idle: bool,
    bars: usize,
    /// The open of the last bar heard.
    bar_open: i64,
    entry: Option<OrderStrategyId>,
    stop: Option<OrderStrategyId>,
    target: Option<OrderStrategyId>,
    close: Option<OrderStrategyId>,
    heard: Heard,
    kept: Arc<Mutex<Heard>>,
}

/// A leg of `group`'s list: `side`, 1 unit, `parent` the entry's index for a child, `linked` its sibling's.
fn leg(side: i32, order: OrderPlacement, child_linked_to: Option<usize>) -> OrderListLeg {
    let (order_type, price, trigger_price, trail) = order.request_terms();
    OrderListLeg {
        side,
        qty: 1.0,
        order_type,
        price,
        trigger_price,
        trail,
        reduce_only: child_linked_to.is_some(),
        time_in_force: TimeInForce::Gtc,
        parent: child_linked_to.map(|_| 0),
        contingency: child_linked_to.map(|_| ContingencyType::Oco),
        linked: child_linked_to.into_iter().collect(),
        order_client_id: None,
    }
}

impl Cycle {
    fn enter<B: OrderBroker>(&mut self, b: &mut B, cycle: usize, close: f64) {
        self.heard.placed += 1;
        if self.shape == Shape::Group {
            let legs = vec![
                (String::new(), leg(1, OrderPlacement::Market, None)),
                (
                    String::new(),
                    leg(-1, OrderPlacement::Stop { trigger: close * (1.0 - EXIT) }, Some(2)),
                ),
                (
                    String::new(),
                    leg(-1, OrderPlacement::Limit { price: close * (1.0 + EXIT) }, Some(1)),
                ),
            ];
            let ids = b.place_group(SymbolId::OWN, legs);
            (self.entry, self.stop, self.target) = (Some(ids[0]), Some(ids[1]), Some(ids[2]));
            return;
        }
        let size = if self.shape == Shape::Rules && cycle.is_multiple_of(5) { 2.0 } else { 1.0 };
        self.entry = Some(b.place(SymbolId::OWN, "", 1, size, OrderPlacement::Market, false));
    }

    fn cancel<B: OrderBroker>(&mut self, b: &mut B, order: Option<OrderStrategyId>) {
        if let Some(order) = order {
            self.heard.cancels += 1;
            b.cancel(order);
        }
    }

    /// `denied`'s refused order, the two lanes in turn.
    fn refuse<B: OrderBroker>(&mut self, b: &mut B) {
        self.heard.refusals += 1;
        if self.heard.refusals.is_multiple_of(2) {
            b.deny(SymbolId::OWN, "", 1.0, RefusalOrderDenial::BrokenRebalance.error_code());
        } else {
            b.place(SymbolId::OWN, "", 1, OVERSIZE, OrderPlacement::Market, false);
        }
    }
}

impl<B: OrderBroker> Strategy<B> for Cycle {
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        if self.idle {
            return;
        }
        let (cycle, at) = (self.bars / PERIOD, self.bars % PERIOD);
        self.bar_open = bar.timestamp;
        if self.shape == Shape::Rules && self.bars == 0 {
            b.place(
                SymbolId::OWN,
                "",
                1,
                0.001,
                OrderPlacement::Limit { price: bar.close * 0.5 },
                false,
            );
        }
        if self.shape == Shape::Denied && self.bars % 4 == 1 {
            self.refuse(b);
        }
        self.bars += 1;
        if at == 0 {
            self.enter(b, cycle, bar.close);
        } else if at == CLOSE_AT {
            let held = b.position(SymbolId::OWN);
            if held > 0.0 {
                let (stop, target) = (self.stop.take(), self.target.take());
                self.cancel(b, stop);
                self.cancel(b, target);
                self.heard.placed += 1;
                self.close =
                    Some(b.place(SymbolId::OWN, "", -1, held, OrderPlacement::Market, false));
            }
        }
    }

    fn on_fill(&mut self, b: &mut B, fill: &Fill) {
        let id = fill.order_strategy_id;
        self.heard.at_close += usize::from(fill.mode == FillMode::Close);
        self.heard.at_bar_end += usize::from(fill.timestamp == self.bar_open + HOUR);
        if id == self.entry {
            if matches!(self.shape, Shape::Exits | Shape::Arms) {
                let stop = b.place_exit_leg(
                    SymbolId::OWN,
                    None,
                    "",
                    -1,
                    fill.size,
                    OrderPlacement::Stop { trigger: fill.price * (1.0 - EXIT) },
                );
                self.stop = Some(stop);
            }
            if self.shape == Shape::Exits {
                self.target = Some(b.place_exit_leg(
                    SymbolId::OWN,
                    self.stop,
                    "",
                    -1,
                    fill.size,
                    OrderPlacement::Limit { price: fill.price * (1.0 + EXIT) },
                ));
            }
        } else if id == self.target && id.is_some() {
            self.heard.limit_fills += 1;
            self.target = None;
            // `group`'s list cancels the sibling itself
            if self.shape == Shape::Exits {
                let stop = self.stop.take();
                self.cancel(b, stop);
            }
        } else if fill.side < 0 && id != self.close {
            // the stop's own fill, or (`arms`) the market the core sent when its arm fired
            self.heard.stop_fills += 1;
            self.stop = None;
            if self.shape == Shape::Exits {
                let target = self.target.take();
                self.cancel(b, target);
            }
        }
        self.heard.fills.push(fill.clone());
    }

    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        self.heard.order_events += 1;
        self.heard.terminal += usize::from(event.kind.is_terminal());
        match event.kind {
            OrderEventKind::Denied { .. } => self.heard.denied += 1,
            OrderEventKind::Canceled { .. } => self.heard.cancelled += 1,
            _ => {}
        }
    }

    fn on_order_resized(&mut self, _b: &mut B, _order: OrderStrategyId, _asked: f64, _sent: f64) {
        self.heard.resized += 1;
    }
}

impl Drop for Cycle {
    fn drop(&mut self) {
        if let Ok(mut kept) = self.kept.lock() {
            *kept = std::mem::take(&mut self.heard);
        }
    }
}

/// [`run_core`]'s sink, `backtestscore.rs`'s `Curve` copied: the decision-path equity after every step, a step told
/// again at one close replacing its first telling (the equity half of what `vike-backtest`'s core route samples).
struct Curve {
    last: Option<i64>,
    equity: Vec<f64>,
}

impl<C: ExecutionClient> StepSink<C> for Curve {
    fn step(&mut self, ts: i64, read: CoreRead<'_, C>) {
        if self.last == Some(ts) {
            self.equity.pop();
        }
        self.last = Some(ts);
        let engine = read.engine(0);
        self.equity.push(engine.resolved_equity(engine.equity_seed, &engine.price_config));
    }
}

/// The gate's limits of a shape: no lane for most (`RiskLimits::new`), every lane stated and passing for `rules`, the
/// one ceiling `denied`'s oversize order meets.
fn limits(shape: Shape) -> RiskLimits {
    let mut limits = RiskLimits::new();
    match shape {
        Shape::Rules => {
            limits.lot_size = Some(0.001);
            limits.tick_size = Some(0.01);
            limits.min_notional = Some(1.0);
            limits.min_qty = Some(0.001);
            limits.max_notional_per_order = Some(1e9);
            limits.max_total_exposure = Some(1e9);
            limits.max_account_exposure = Some(1e9);
        }
        Shape::Denied => limits.max_notional_per_order = Some(ORDER_VALUE_MAX),
        _ => {}
    }
    limits
}

/// The stepper over `bars` (the module doc): the published final equity, what the strategy heard, the curve.
#[inline(never)]
fn run_core(bars: Vec<Bar>, shape: Shape, idle: bool) -> (f64, Heard, Vec<f64>) {
    let (venue, symbol) = (shape.venue(), shape.symbol());
    let kept = Arc::default();
    let mut client = ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0)
        .without_fill_capture()
        .answering_typed();
    if shape == Shape::Arms {
        // an IG symbol's unit is a fact of its demo login, which a node states to its paper book; unstated, the book
        // refuses every order on it (`crates/vike-paper/src/client.rs`'s `paper_contract_value`)
        client.on_contract_value(Symbol::new(symbol), ContractValue::default());
    }
    let mut curve = Curve { last: None, equity: Vec::with_capacity(bars.len()) };
    let engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(limits(shape)),
        client,
        venue,
        symbol,
    );
    let cycle = Cycle {
        shape,
        idle,
        bars: 0,
        bar_open: 0,
        entry: None,
        stop: None,
        target: None,
        close: None,
        heard: Heard::default(),
        kept: Arc::clone(&kept),
    };
    let mut mount_fills_at_close = HashSet::new();
    if shape == Shape::Close {
        // the mount's id as `crates/vike-backtest/src/run/core_route/mounts.rs`'s `mount_id` derives it
        mount_fills_at_close.insert(MountId::new(&mount_id_with(
            None,
            venue.word(),
            symbol,
            INTERVAL,
        )));
    }
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(venue, symbol, INTERVAL, Box::new(cycle))),
        mount_fills_at_close,
        // a fixed session, so every process mints the same id text: a fresh session's is random, and the
        // `denied` row's count moved with it by 13 to 18 instructions a bar (a refused order's id is read as
        // text, and how far that reading goes depends on the session's digits)
        order_client_id_session: Some((SESSION.to_owned(), 0)),
        account_rules: (shape == Shape::Rules).then_some(AccountRules {
            open_risk_percent_max: Some(50.0),
            drawdown_size_cut: Some(2.0),
            drawdown_size_percent_min: Some(25.0),
        }),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let interval = BarInterval::from_word(INTERVAL).expect("a bar interval");
    let key = SeriesKey { instrument: InstrumentKey::new(venue, symbol), interval };
    let series = core.series(key, Arc::new(bars));
    core.run_sampled(&[series], &mut curve);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let rejected = core.rejections_total();
    let rejected_first = core.rejections().first().map(|r| format!("{:?}", r.error.written()));
    let equity = core.finish().portfolio.equity;
    let mut heard = std::mem::take(&mut *kept.lock().expect("what the run heard"));
    (heard.rejected, heard.rejected_first) = (rejected, rejected_first);
    (equity, heard, curve.equity)
}

/// FNV-1a over each fill's time, side, size, price, fee and maker bits (`core_stepper.rs`'s `fill_bits`, without the
/// order's id: `denied` then hashes as `market` does).
fn hash_of(fills: &[Fill]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for f in fills {
        let words = [
            f.timestamp as u64,
            f.side as u64,
            f.size.to_bits(),
            f.price.to_bits(),
            f.commission.to_bits(),
            u64::from(f.is_maker),
        ];
        for w in words {
            for b in w.to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    h
}

/// **The shape's own path ran**, or the bench fails (the module doc): `h` is what [`Cycle`] heard over `bars` bars.
fn prove(shape: Shape, bars: usize, h: &Heard) {
    let fills = h.fills.len();
    assert!(
        fills > bars / 40,
        "{shape:?}: {fills} fills in {bars} bars, {} rejected, the first as {:?}",
        h.rejected,
        h.rejected_first
    );
    match shape {
        // every order the cycle placed filled, but one a run's last bars left unfilled
        Shape::Market => assert!(fills + 1 >= h.placed && fills <= h.placed, "{shape:?}: fills"),
        Shape::Close => {
            assert_eq!(h.at_close, fills, "{shape:?}: a fill not made at a close");
            assert_eq!(h.at_bar_end, fills, "{shape:?}: a fill not stamped at its own bar's end");
        }
        Shape::Rules => {
            assert!(h.resized > 0, "{shape:?}: no order was cut");
            assert_eq!(h.denied, 0, "{shape:?}: an order was refused");
        }
        Shape::Denied => {
            assert_eq!(h.refusals, (bars + 2) / 4, "{shape:?}: one refusal every 4th bar");
            assert_eq!(h.denied, h.refusals, "{shape:?}: each heard as Denied");
            assert!(fills + 1 >= h.placed && fills <= h.placed, "{shape:?}: fills as market's");
        }
        Shape::Exits | Shape::Group => {
            assert!(h.cancelled > 0, "{shape:?}: no cancel was heard");
            assert!(h.stop_fills > 0 && h.limit_fills > 0, "{shape:?}: a leg never filled");
            // the list's own link: the core cancels a filled leg's sibling, which the strategy never asked
            if shape == Shape::Group {
                assert!(h.cancelled > h.cancels, "{shape:?}: no sibling was cancelled by the list");
            }
        }
        Shape::Arms => {
            assert!(h.stop_fills > 0, "{shape:?}: no arm fired");
            // a stop resting in the book would be heard cancelled each time it was asked
            assert!(h.cancelled * 2 < h.cancels, "{shape:?}: the stops rested in the book");
        }
    }
}

/// The peak resident set in kB (`VmHWM`), where the OS states one.
fn peak_rss_kb() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("VmHWM:").map(|v| v.trim().trim_end_matches(" kB").to_string())
            })
        })
        .unwrap_or_else(|| "n/a".to_string())
}

fn main() {
    // `cargo bench` passes `--bench`; every flag is cargo's or `--idle`, the rest is `[mode] [bars] [shape]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let idle = std::env::args().any(|a| a == "--idle");
    let mode = args.first().map_or("sampled-core", String::as_str);
    assert_eq!(mode, "sampled-core", "mode `{mode}`: this bench has one, sampled-core");
    let n: usize = args.get(1).map_or(DEFAULT_BARS, |s| s.parse().expect("bars: a count"));
    let word = args.get(2).map_or("market", String::as_str);
    let shape = Shape::of(word);
    let bars = bars(n);
    let t0 = Instant::now();
    let (equity, heard, curve) = run_core(bars, shape, idle);
    let wall = t0.elapsed();
    println!(
        "core_stepper mode=sampled-core shape={word} bars={n} ns_per_bar={:.1} wall_ms={:.1} placed={} fills={} \
         order_events={} terminal={} refusals={} denied={} rejected={} cancels={} cancelled={} resized={} stop_fills={} \
         limit_fills={} at_close={} hash={:#018x} equity={equity} equity_bits={:#018x} curve={} \
         curve_last_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n.max(1) as f64,
        wall.as_secs_f64() * 1e3,
        heard.placed,
        heard.fills.len(),
        heard.order_events,
        heard.terminal,
        heard.refusals,
        heard.denied,
        heard.rejected,
        heard.cancels,
        heard.cancelled,
        heard.resized,
        heard.stop_fills,
        heard.limit_fills,
        heard.at_close,
        hash_of(&heard.fills),
        equity.to_bits(),
        curve.len(),
        curve.last().map_or(0, |e| e.to_bits()),
        peak_rss_kb(),
    );
    assert_eq!(curve.len(), n, "the sink heard every step once");
    if !idle {
        prove(shape, n, &heard);
    }
}
