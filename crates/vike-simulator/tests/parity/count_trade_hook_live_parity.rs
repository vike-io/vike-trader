//! **A strategy on TRADE-COUNT bars hears a bar's close and its closing trade in one order on every engine**
//! (decision 0315 point 7): the closing trade's hook reads the bar closed, and an earlier trade, one in the closing
//! trade's millisecond included, reads the bars before it.
//!
//! One portable script (`impl<B: OrderBroker> Strategy<B>`) on `3t` bars, warm-up 1, records each trade hook (the
//! trade's price names it) with `now()`, how many bars `bars()` held and the last bar's open. The simulator's tick lane (`StrategyEngine::run_ticks_counted`) is the law. The live core
//! (`vike_core::history::CoreStepper`'s per-message door, the `dispatch` arm a running core runs) is handed each
//! trade as `Ingest::Trade` and each bar as `Ingest::CountBarClose` immediately before its closing trade, the order
//! the datahub delivers to a session that counts the pair. The tape holds a burst: four trades in one millisecond,
//! two closing bar 2 and two opening bar 3.

use std::sync::{Arc, Mutex};

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, Mount};
use vike_execution::{Account, BalanceMode, BarUpdate, Engine, Ingest, TradeUpdate};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, Symbol, TickTrade, TradeCountFold};
use vike_model::SymbolId;
use vike_model::{OrderBroker, RiskLimits, Strategy, Venue};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{FillModelKind, StrategyEngine, StrategyEngineConfig, TickEvent};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "3t";
const N: u32 = 3;
/// 2020-01-01 00:00 UTC.
const DAY0: i64 = 1_577_836_800_000;
const MINUTE: i64 = 60_000;

/// The trades' minutes past midnight, three a bar: bar 2 closes in minute 57 on its third trade, and bar 3 opens in
/// the same millisecond (four trades there).
const MINUTES: [i64; 18] = [10, 20, 30, 40, 50, 55, 56, 57, 57, 57, 57, 58, 59, 61, 65, 70, 75, 80];

/// What one hook read: the hook (`trade` with its trade's number), `now()`, how many bars `bars()` held, the last
/// bar's open.
type Read = (String, i64, usize, Option<i64>);

/// PORTABLE: every engine mounts this very code.
struct Reads(Arc<Mutex<Vec<Read>>>);

impl Reads {
    fn note<B: OrderBroker>(&self, hook: String, b: &B) {
        let bars = b.bars(SymbolId::OWN);
        let read = (hook, b.now(), bars.len(), bars.last().map(|bar| bar.timestamp));
        self.0.lock().unwrap().push(read);
    }
}

impl<B: OrderBroker> Strategy<B> for Reads {
    fn warmup(&self) -> usize {
        1
    }
    fn on_tick_trade(&mut self, b: &mut B, trade: &TickTrade) {
        self.note(format!("trade {}", trade.price - 100.0), b);
    }
}

/// The tape: trade `k` at its minute, priced `100 + k`, so a hook's price names its trade.
fn tape() -> Vec<TickTrade> {
    MINUTES
        .iter()
        .enumerate()
        .map(|(k, &minute)| TickTrade {
            timestamp: DAY0 + minute * MINUTE,
            local_timestamp: 0,
            price: 100.0 + k as f64,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Symbol::from(SYMBOL),
        })
        .collect()
}

/// The tape's `3t` bars by the law, their closes, and the index of each one's last trade.
fn count_bars() -> (Vec<Bar>, Vec<i64>, Vec<usize>) {
    let mut fold = TradeCountFold::new(N, 0);
    let mut out = (Vec::new(), Vec::new(), Vec::new());
    for (i, trade) in tape().iter().enumerate() {
        if let Some((bar, close)) = fold.push(trade) {
            out.0.push(bar);
            out.1.push(close);
            out.2.push(i);
        }
    }
    out
}

/// The law: the simulator's tick lane, each bar closed by its own last trade.
fn tick_run() -> Vec<Read> {
    let (bars, _, closing) = count_bars();
    let reads = Arc::default();
    let events: Vec<TickEvent> = tape().into_iter().map(TickEvent::Trade).collect();
    let config = StrategyEngineConfig {
        cash: 100_000.0,
        fill_model: FillModelKind::Tick,
        ..StrategyEngineConfig::default()
    };
    StrategyEngine::new(vec![(SYMBOL.to_string(), bars)], Reads(Arc::clone(&reads)), config)
        .run_ticks_counted(&[(SYMBOL.to_string(), &events[..])], &closing);
    reads.lock().unwrap().clone()
}

/// The live core over a paper book, a mount on `3t`, handed each bar's close immediately BEFORE its closing trade: the
/// order the datahub hands a session that counts the pair, by construction (the pair's one follower hands each trade
/// on after the closes it made, `crates/vike-datahub/src/strat/count_bars.rs`'s `CountBars`; the wire is
/// `crates/vike-datahub/tests/default_build/count_bars.rs`'s
/// `a_counting_session_hears_each_close_just_before_its_closing_trade_and_every_trade_once`). Every message at its
/// own time through the per-message door, a drain-loop boundary after each and every deadline before the next message.
fn live() -> Vec<Read> {
    let (bars, closes, closing) = count_bars();
    let reads = Arc::default();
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
        strategy: Box::new(Reads(Arc::clone(&reads))).into(),
    };
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let tape = tape();
    let mut core = CoreStepper::new(engine, Vec::new(), config, tape[0].timestamp);
    let trade = |t: &TickTrade| {
        let update = TradeUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            trade: t.clone(),
            lane: vike_execution::TickLaneNo::NONE,
        };
        (t.timestamp, Ingest::Trade(update))
    };
    let close = |k: usize| {
        let interval = BarInterval::Trades(N);
        let update = BarUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            interval,
            bar: bars[k].clone(),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        };
        (closes[k], Ingest::CountBarClose { update: Box::new(update), close_ms: closes[k] })
    };
    let mut messages = Vec::new();
    for (i, t) in tape.iter().enumerate() {
        if let Some(k) = closing.iter().position(|&c| c == i) {
            messages.push(close(k));
        }
        messages.push(trade(t));
    }
    let times: Vec<i64> = messages.iter().map(|m| m.0).collect();
    for (i, (at, msg)) in messages.into_iter().enumerate() {
        core.at(at);
        core.send(msg);
        core.boundary();
        let next = times.get(i + 1).copied().unwrap_or(i64::MAX);
        while let Some(due) = core.next_deadline().filter(|&d| d < next) {
            core.at(due.max(at));
            core.boundary();
        }
    }
    assert_eq!(core.fault(), None, "the core faulted");
    drop(core.finish());
    reads.lock().unwrap().clone()
}

/// What the law says each hook reads, written out: a trade hook from the closing trade of bar 1 on (warm-up 1), the
/// closing trade reading its own bar closed.
fn want() -> Vec<Read> {
    let at = |k: usize| DAY0 + MINUTES[k] * MINUTE;
    // after bar `b` closed, `b + 1` bars are held and the last one opened at trade `3b`
    let read = |hook: String, now: i64, b: usize| (hook, now, b + 1, Some(at(3 * b)));
    let mut want = Vec::new();
    for k in 5..MINUTES.len() {
        // the bars closed by trade `k`, its own bar included when it is a bar's last
        let b = (k + 1) / 3 - 1;
        want.push(read(format!("trade {k}"), at(k), b));
    }
    want
}

/// **The tick lane is the law**: the closing trade's hook reads its bar closed; an earlier trade of the burst's
/// millisecond reads the bar before.
#[test]
fn the_tick_lane_closes_a_count_bar_before_its_closing_trades_hook() {
    assert_eq!(tick_run(), want());
}

/// **The live core hears what the tick lane hears** when each close reaches it right before its closing trade, the
/// order the datahub delivers: the closing trade's hook reads its bar closed, the burst's earlier trade the bar
/// before.
#[test]
fn a_live_count_mount_handed_the_close_before_its_trade_hears_the_tick_lanes_order() {
    assert_eq!(live(), want());
}
