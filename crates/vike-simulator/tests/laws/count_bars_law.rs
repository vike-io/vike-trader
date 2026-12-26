//! **A trade-count bar run (`"60t"`, decision 0315) reads each bar's OWN close** where a time run reads open + the
//! interval: `now()` in `on_bar` and a close fill's stamp read the bar's close, carried beside the bars
//! (`BarSeriesShared::counted`), and a next-open fill keeps the next bar's open. Several bars may open in one
//! millisecond (a burst): each is its own step. On the tick lane (`StrategyEngine::run_ticks_counted`) a count bar
//! closes WITH its last trade: an event before it in its millisecond reads the bars before, and an order that trade's
//! hook places fills at the next one, the fill a bar run makes at the next bar's open.

use std::cell::RefCell;
use std::rc::Rc;

use vike_marketdata::{Bar, BarSeriesShared, Symbol, TickQuote, TickTrade, TradeCountFold};
use vike_model::InBarRules;
use vike_model::SymbolId;
use vike_model::{Fill, OrderBroker, OrderPlacement, Strategy};
use vike_simulator::{
    FillModelKind, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, TickEvent,
};

fn tape(times: &[i64]) -> Vec<TickTrade> {
    times
        .iter()
        .enumerate()
        .map(|(k, &ts)| TickTrade {
            timestamp: ts,
            local_timestamp: 0,
            price: 100.0 + k as f64,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Default::default(),
        })
        .collect()
}

#[derive(Default, Debug)]
struct Seen {
    /// Per `on_bar`: the bar's open and what `now()` answered.
    bars: Vec<(i64, i64)>,
    /// Each fill's price and stamp.
    fills: Vec<(f64, i64)>,
}

/// Buys one unit at the bar `buy_at` (a step index).
struct Probe {
    seen: Rc<RefCell<Seen>>,
    buy_at: Option<usize>,
}

impl Strategy<OrderBrokerSimulator> for Probe {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        self.seen.borrow_mut().bars.push((bar.timestamp, OrderBroker::now(b)));
        if self.buy_at == Some(b.index) {
            b.place(SymbolId::OWN, "buy", 1, 1.0, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.seen.borrow_mut().fills.push((fill.price, fill.timestamp));
    }
}

/// Runs `probe` over the `n`-trade bars of `times`, the first trade on an edge, the close fills on or off.
fn run(
    times: &[i64],
    n: u32,
    at_close: bool,
    probe: impl FnOnce(Rc<RefCell<Seen>>) -> Probe,
) -> Seen {
    let (bars, closes) = TradeCountFold::from_trades(&tape(times), n, 0);
    let seen = Rc::new(RefCell::new(Seen::default()));
    let config = StrategyEngineConfig {
        cash: 1_000_000.0,
        in_bar: InBarRules { fill_at_close: at_close, ..InBarRules::default() },
        ..StrategyEngineConfig::default()
    };
    StrategyEngine::new_shared(
        vec![("A".to_string(), BarSeriesShared::counted(bars, closes))],
        probe(Rc::clone(&seen)),
        config,
    )
    .run_counted();
    Rc::try_unwrap(seen).expect("the run is over").into_inner()
}

/// Three trades a bar: bar 0 is trades 0–2 (1 000 to 2 600), bar 1 trades 3–5 (3 000 to 5 000).
const TIMES: [i64; 9] = [1_000, 1_500, 2_600, 3_000, 3_100, 5_000, 6_000, 6_500, 8_000];

#[test]
fn now_in_on_bar_is_each_bars_own_close() {
    let seen = run(&TIMES, 3, false, |seen| Probe { seen, buy_at: None });
    assert_eq!(seen.bars, [(1_000, 2_600), (3_000, 5_000), (6_000, 8_000)]);
}

/// An order placed on bar 0 fills at bar 1's open (trade 3, price 103, at 3 000) by default, and at bar 0's close
/// (trade 2, price 102), stamped at that close (2 600), under the close fill.
#[test]
fn a_fill_is_stamped_at_the_next_open_or_at_the_bars_own_close() {
    let next = run(&TIMES, 3, false, |seen| Probe { seen, buy_at: Some(0) });
    assert_eq!(next.fills, [(103.0, 3_000)], "next open");
    let close = run(&TIMES, 3, true, |seen| Probe { seen, buy_at: Some(0) });
    assert_eq!(close.fills, [(102.0, 2_600)], "this bar's close, at its own close");
}

/// 120 trades in one millisecond make two `60t` bars that open (and close) at that millisecond: each is a step of its
/// own, heard in order, neither replacing the other.
#[test]
fn a_burst_in_one_millisecond_is_two_bars() {
    let mut times: Vec<i64> = (1..=60).collect();
    times.extend([5_000; 120]);
    times.extend((9_000..9_060).collect::<Vec<i64>>());
    let seen = run(&times, 60, false, |seen| Probe { seen, buy_at: Some(1) });
    assert_eq!(seen.bars, [(1, 60), (5_000, 5_000), (5_000, 5_000), (9_000, 9_059)]);
    // Bought on the first burst bar, filled at the second one's open: trade 120, in the same millisecond.
    assert_eq!(seen.fills, [(220.0, 5_000)], "{seen:?}");
}

/// What a tick run heard: per hook, the hook, `now()` and how many bars it read closed; each fill's price and stamp.
#[derive(Default, Debug)]
struct Heard {
    hooks: Vec<(&'static str, i64, usize)>,
    fills: Vec<(f64, i64)>,
}

/// Hears every hook, and buys one unit in the hook of the first trade that reads two closed bars.
struct TickProbe(Rc<RefCell<Heard>>, bool);

impl TickProbe {
    /// Logs `hook` and answers how many bars it read closed.
    fn hear(&self, hook: &'static str, b: &OrderBrokerSimulator) -> usize {
        let closed = OrderBroker::bars(b, b.symbol("A").expect("a symbol of the run")).len();
        self.0.borrow_mut().hooks.push((hook, OrderBroker::now(b), closed));
        closed
    }
}

impl Strategy<OrderBrokerSimulator> for TickProbe {
    fn on_tick_quote(&mut self, b: &mut OrderBrokerSimulator, _q: &TickQuote) {
        self.hear("quote", b);
    }
    fn on_tick_trade(&mut self, b: &mut OrderBrokerSimulator, _t: &TickTrade) {
        if self.hear("trade", b) == 2 && !self.1 {
            self.1 = true;
            b.place(SymbolId::OWN, "buy", 1, 1.0, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.0.borrow_mut().fills.push((fill.price, fill.timestamp));
    }
}

/// A tick run over the trades at `times` (slot `"A"`) and a quote at `quote_at`, before the trades of its millisecond,
/// on their `n`-trade bars (the first trade on an edge), each closed by its own last trade.
fn run_ticks(times: &[i64], n: u32, quote_at: i64) -> Heard {
    let trades: Vec<TickTrade> =
        tape(times).into_iter().map(|t| TickTrade { symbol: Symbol::from("A"), ..t }).collect();
    let mut fold = TradeCountFold::new(n, 0);
    let (bars, closing): (Vec<Bar>, Vec<usize>) = trades
        .iter()
        .enumerate()
        .filter_map(|(i, t)| fold.push(t).map(|(bar, _)| (bar, i)))
        .unzip();
    let mut events: Vec<TickEvent> = trades.into_iter().map(TickEvent::Trade).collect();
    let at = events.iter().position(|e| e.timestamp() >= quote_at).expect("a trade at or after");
    let quote = TickQuote {
        timestamp: quote_at,
        local_timestamp: 0,
        bid: 50.0,
        ask: 51.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Symbol::from("A"),
    };
    events.insert(at, TickEvent::Quote(quote));
    let heard = Rc::new(RefCell::new(Heard::default()));
    let config = StrategyEngineConfig {
        cash: 1_000_000.0,
        fill_model: FillModelKind::Tick,
        ..StrategyEngineConfig::default()
    };
    StrategyEngine::new(vec![("A".to_string(), bars)], TickProbe(Rc::clone(&heard), false), config)
        .run_ticks_counted(&[("A".to_string(), &events[..])], &closing);
    Rc::try_unwrap(heard).expect("the run is over").into_inner()
}

/// Three trades a bar on the tick lane: bar 1 (trades 3–5, 230 000 to 260 000) closes WITH trade 5, so the quote and
/// trade 4 in its closing millisecond still read one closed bar, and trade 5's own hook reads two. The order that hook
/// places fills at the next trade (trade 6, 106, in the same millisecond): the fill a bar run's order placed on bar 1
/// makes at bar 2's open.
#[test]
fn on_the_tick_lane_a_count_bar_closes_with_its_last_trade() {
    let times = [60_000, 150_000, 200_000, 230_000, 260_000, 260_000, 260_000, 300_000, 400_000];
    let heard = run_ticks(&times, 3, 260_000);
    let want = [
        ("trade", 60_000, 0),
        ("trade", 150_000, 0),
        ("trade", 200_000, 1),
        ("trade", 230_000, 1),
        ("quote", 260_000, 1),
        ("trade", 260_000, 1),
        ("trade", 260_000, 2),
        ("trade", 260_000, 2),
        ("trade", 300_000, 2),
        ("trade", 400_000, 3),
    ];
    assert_eq!(heard.hooks, want, "{heard:?}");
    assert_eq!(heard.fills, [(106.0, 260_000)], "{heard:?}");
    let bar = run(&times, 3, false, |seen| Probe { seen, buy_at: Some(1) });
    assert_eq!(bar.fills, heard.fills, "the bar run's fill at bar 2's open");
}
