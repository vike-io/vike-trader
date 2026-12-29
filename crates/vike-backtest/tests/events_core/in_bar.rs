//! **The `[exchange.in_bar]` rules on the core** (the core-route plan's B5, the paper-laws port's L1 to L5): each rule
//! a profile states runs on the core, through the paper book's copy of the simulator's law (`vike_fills::in_bar`,
//! `vike_paper::ExecutionClientPaper::with_in_bar`) or the core's own answer (`reduce_only_at_fill`,
//! `vike_core::CoreConfig::rests_reduce_only_while_flat`), never refused by its key. Each rule is one fixed book over a
//! few hand-made bars ([`Script`]): the core fills it as the rule says, otherwise than without the rule, and `both`
//! finds the simulator's run of it equal, but for the trail from a fill, whose hook the core hands its fill only after
//! the bar's pass (the paper book's declared residual E1: the simulator walks on from the fill inside that bar). A
//! portfolio's books (`vike_paper::ExecutionClientPaperMulti`) each keep the rules and their own facts, and a profile
//! stating an order latency beside a rule does not load (the latency is a tick replay's, the rules a bar replay's).

use super::*;

/// The symbol a run here trades (a portfolio's first).
const ON: &str = "BTCUSDT";

/// A bar's open, high, low and close.
type Ohlc = (f64, f64, f64, f64);

/// The fills a mount heard, in order: each fill's side, size and price.
type Fills = Vec<(i32, f64, f64)>;

/// A bar at 100 that reaches nothing.
const FLAT: Ohlc = (100.0, 100.0, 100.0, 100.0);
/// A bar at 100 with a little range: what fills a market order placed on [`FLAT`], and reaches nothing more.
const STILL: Ohlc = (100.0, 100.5, 99.5, 100.0);

/// One order a [`Script`] places.
#[derive(Clone, Copy)]
enum Act {
    /// `OrderBroker::place`: its side, size, order and whether it is reduce-only.
    Place(i32, f64, OrderPlacement, bool),
    /// `OrderBroker::place_exit_leg`: a leg of the exit whose first leg is the script's `k`-th order placed (`None`:
    /// a new exit, this leg its first), its side, size and order.
    Leg(Option<usize>, i32, f64, OrderPlacement),
    /// A reduce-only `OrderBroker::place` made only where the broker rests one while flat
    /// (`OrderBroker::rests_reduce_only_while_flat`): an exit placed with the entry it guards.
    Guard(i32, f64, OrderPlacement),
}

/// The orders a script places, by the bar (counted from 0) or the fill (counted from 0) they are placed on.
type Acts = &'static [(usize, &'static [Act])];

/// `name`'s script: what it places on its bars and on its fills.
fn script_of(name: &str) -> Option<(Acts, Acts)> {
    use Act::{Guard, Leg, Place};
    use OrderPlacement::{Limit, Market, Stop, TakeProfit, Trailing};
    const BUY_ONE: &[(usize, &[Act])] = &[(0, &[Place(1, 1.0, Market, false)])];
    let script: (Acts, Acts) = match name {
        // long 1; an exit (a target at 110, a stop at 95) and an entry buy limit at 97 under it
        "price" => (
            &[
                (0, &[Place(1, 1.0, Market, false)]),
                (
                    1,
                    &[
                        Leg(None, -1, 1.0, Limit { price: 110.0 }),
                        Leg(Some(1), -1, 1.0, Stop { trigger: 95.0 }),
                        Place(1, 1.0, Limit { price: 97.0 }, false),
                    ],
                ),
            ],
            &[],
        ),
        // short 4.5; three exits sharing a stop at 105, each its own target
        "ties" => (
            &[
                (0, &[Place(-1, 4.5, Market, false)]),
                (
                    1,
                    &[
                        Leg(None, 1, 1.0, Stop { trigger: 105.0 }),
                        Leg(Some(1), 1, 1.0, Limit { price: 95.0 }),
                        Leg(None, 1, 2.0, Stop { trigger: 105.0 }),
                        Leg(Some(3), 1, 2.0, Limit { price: 90.0 }),
                        Leg(None, 1, 1.5, Stop { trigger: 105.0 }),
                        Leg(Some(5), 1, 1.5, Limit { price: 97.0 }),
                    ],
                ),
            ],
            &[],
        ),
        // flat; a sell stop, a buy limit and a market sell, placed in that order
        "queue" => (
            &[(
                0,
                &[
                    Place(-1, 1.0, Stop { trigger: 99.0 }, false),
                    Place(1, 2.0, Limit { price: 101.0 }, false),
                    Place(-1, 3.0, Market, false),
                ],
            )],
            &[],
        ),
        // long 3; an exit's target limit at 110, then its if-touched leg at 108
        "touched" => (
            &[
                (0, &[Place(1, 3.0, Market, false)]),
                (
                    1,
                    &[
                        Leg(None, -1, 1.0, Limit { price: 110.0 }),
                        Leg(Some(1), -1, 2.0, TakeProfit { trigger: 108.0, limit: None }),
                    ],
                ),
            ],
            &[],
        ),
        // long 1; a trailing exit placed on the entry's fill, waiting for 101 and trailing 2
        "trail" => (
            BUY_ONE,
            &[(0, &[Place(-1, 1.0, Trailing { trail: 2.0, activation: Some(101.0) }, true)])],
        ),
        // long 1; a lone exit stop at 95, then an entry sell stop at 97 of 2
        "committed" => (
            &[
                (0, &[Place(1, 1.0, Market, false)]),
                (
                    1,
                    &[
                        Leg(None, -1, 1.0, Stop { trigger: 95.0 }),
                        Place(-1, 2.0, Stop { trigger: 97.0 }, false),
                    ],
                ),
            ],
            &[],
        ),
        // flat; an entry buy stop at 101 and, where the broker rests it, its guard sell stop at 97
        "guard" => (
            &[(
                0,
                &[
                    Place(1, 1.0, Stop { trigger: 101.0 }, false),
                    Guard(-1, 1.0, Stop { trigger: 97.0 }),
                ],
            )],
            &[],
        ),
        _ => return None,
    };
    Some(script)
}

/// A fixed book of orders ([`script_of`]) on its one symbol, the same on either engine, recording what it heard in
/// the parent's [`Heard`] under `{engine}/{tag}/{symbol}`; its params `symbol`, `tag` and `script`.
struct Script {
    symbol: String,
    heard: Arc<Mutex<Heard>>,
    on_bars: Acts,
    on_fills: Acts,
    bars: usize,
    fills: usize,
    placed: Vec<vike_model::OrderStrategyId>,
}

impl Script {
    fn of(engine: &str, params: &Params) -> Result<Self, String> {
        let word = |key: &str| {
            params.get(key).and_then(|v| v.as_str()).ok_or(format!("the script reads a {key}"))
        };
        let name = word("script")?;
        let (on_bars, on_fills) = script_of(name).ok_or(format!("no script {name}"))?;
        let symbol = word("symbol")?.to_string();
        let heard = heard(engine, word("tag")?, &symbol);
        Ok(Script { symbol, heard, on_bars, on_fills, bars: 0, fills: 0, placed: Vec::new() })
    }

    /// The orders `acts` names for its `n`-th bar or fill, placed in turn.
    fn act<B: OrderBroker>(&mut self, broker: &mut B, acts: Acts, n: usize) {
        let Some(&(_, acts)) = acts.iter().find(|(at, _)| *at == n) else { return };
        for &act in acts {
            let id = match act {
                Act::Place(side, qty, order, reduce_only) => {
                    broker.place(SymbolId::OWN, "", side, qty, order, reduce_only)
                }
                Act::Leg(joins, side, qty, order) => {
                    let joins = joins.map(|k| self.placed[k]);
                    broker.place_exit_leg(SymbolId::OWN, joins, "", side, qty, order)
                }
                Act::Guard(side, qty, order) if broker.rests_reduce_only_while_flat() => {
                    broker.place(SymbolId::OWN, "", side, qty, order, true)
                }
                Act::Guard(..) => continue,
            };
            self.placed.push(id);
        }
    }
}

impl<B: OrderBroker> Strategy<B> for Script {
    fn symbols(&self) -> Vec<String> {
        vec![self.symbol.clone()]
    }
    fn on_bar(&mut self, broker: &mut B, _bar: &Bar) {
        self.bars += 1;
        self.act(broker, self.on_bars, self.bars - 1);
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        self.fills += 1;
        self.heard.lock().unwrap_or_else(PoisonError::into_inner).fills.push(fill.clone());
        self.act(broker, self.on_fills, self.fills - 1);
    }
}

fn sim_script(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String> {
    Ok(Box::new(Script::of("sim", params)?))
}

fn core_script(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(Script::of("core", params)?))
}

/// A book a run trades: its symbol, the script on it and its bars (hourly from [`START`]).
type Book<'a> = (&'a str, &'a str, &'a [Ohlc]);

/// The run on `word` of `script` on [`ON`] tagged `tag` over `bars`, `[exchange.in_bar]` stating each of `rules`.
fn run(
    word: EventsEngine,
    tag: &str,
    script: &str,
    bars: &[Ohlc],
    rules: &[&str],
) -> Result<TradingRecord, HarnessError> {
    run_on(word, tag, &[(ON, script, bars)], rules)
}

/// The run on `word` tagged `tag` of `books` ([`text_on`]).
fn run_on(
    word: EventsEngine,
    tag: &str,
    books: &[Book<'_>],
    rules: &[&str],
) -> Result<TradingRecord, HarnessError> {
    let text = text_on(word, tag, books, rules, "");
    let profile = ProfileBacktest::from_toml_str(&text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(sim_script)
        .with_stand_in_core(core_script);
    let store = HistoryStoreMemory::new();
    for &(symbol, _, bars) in books {
        let bars: Vec<Bar> = (bars.iter().enumerate())
            .map(|(i, &(open, high, low, close))| Bar {
                timestamp: START + i as i64 * HOUR,
                open,
                high,
                low,
                close,
                volume: 10.0,
                symbol: None,
            })
            .collect();
        store.append_bars(VENUE, symbol, HOURLY, &bars, None).expect("the double stores bars");
    }
    run_backtest(&profile, Arc::new(store))
}

/// The profile on `word` tagged `tag` of `books` (one: the `[strategy]`; several: a portfolio, a mount a book),
/// `[exchange]` stating the lines `exchange` holds and `[exchange.in_bar]` each of `rules`.
fn text_on(
    word: EventsEngine,
    tag: &str,
    books: &[Book<'_>],
    rules: &[&str],
    exchange: &str,
) -> String {
    let file = "trend/backtest_single_ema_cross.rs";
    let params = |symbol: &str, script: &str| {
        format!(
            "size = {{ order_units = 1.0 }}\nsymbol = \"{symbol}\"\ntag = \"{tag}\"\nscript = \"{script}\"\n"
        )
    };
    let strategies: String = match books {
        [(symbol, script, _)] => {
            format!("[strategy]\nfile = \"{file}\"\n[strategy.params]\n{}", params(symbol, script))
        }
        several => (several.iter())
            .map(|(symbol, script, _)| {
                format!(
                    "[[mounts]]\nsymbols = [\"{symbol}\"]\n[mounts.strategy]\nfile = \"{file}\"\n\
                     [mounts.strategy.params]\n{}\n",
                    params(symbol, script)
                )
            })
            .collect(),
    };
    let rules: String = rules.iter().map(|r| format!("{r} = true\n")).collect();
    let exchange =
        if exchange.is_empty() { String::new() } else { format!("[exchange]\n{exchange}") };
    let tables = format!("{exchange}[exchange.in_bar]\n{rules}");
    let symbols: Vec<&str> = books.iter().map(|&(symbol, ..)| symbol).collect();
    let n = books.iter().map(|(.., bars)| bars.len()).max().unwrap_or(0);
    probe_text_of(word, &symbols, n, &strategies, &tables)
}

/// What the mount tagged `tag` heard fill on [`ON`] on `engine`: each fill's side, size and price.
fn fills(engine: &str, tag: &str) -> Fills {
    fills_on(engine, tag, ON)
}

/// What the mount tagged `tag` heard fill on `symbol` on `engine`: each fill's side, size and price.
fn fills_on(engine: &str, tag: &str, symbol: &str) -> Fills {
    let heard = heard(engine, tag, symbol);
    let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
    heard.fills.iter().map(|f| (f.side, f.size, f.price)).collect()
}

/// `script` on the core under `rules` (tagged `tag`), and again without the last of them: the fills each heard.
fn with_and_without(tag: &str, script: &str, bars: &[Ohlc], rules: &[&str]) -> (Fills, Fills) {
    let without = format!("{tag}-without");
    run(EventsEngine::Core, tag, script, bars, rules).expect("the core runs the rule");
    let fewer = &rules[..rules.len() - 1];
    run(EventsEngine::Core, &without, script, bars, fewer).expect("the core runs without it");
    (fills("core", tag), fills("core", &without))
}

/// `both`'s run of `script` under `rules` (tagged `tag`) is the core's record and the line saying the engines agree,
/// each mount hearing the same fills on the two.
fn assert_both_agree(tag: &str, script: &str, bars: &[Ohlc], rules: &[&str]) {
    assert_both_agree_on(tag, &[(ON, script, bars)], rules);
}

/// [`assert_both_agree`] of the run of `books` ([`run_on`]): each book's mount hears the same fills on the two.
fn assert_both_agree_on(tag: &str, books: &[Book<'_>], rules: &[&str]) {
    let both = run_on(EventsEngine::Both, tag, books, rules).expect("both run");
    let heard_on = |engine: &str| -> Vec<Fill> {
        (books.iter())
            .flat_map(|&(symbol, ..)| {
                let heard = heard(engine, tag, symbol);
                heard.lock().unwrap_or_else(PoisonError::into_inner).fills.clone()
            })
            .collect()
    };
    let (sim_fills, core_fills) = (heard_on("sim"), heard_on("core"));
    assert!(!sim_fills.is_empty(), "{tag}: the simulator filled the book");
    assert_eq!(fill_bits(&core_fills), fill_bits(&sim_fills), "{tag}: the fills");
    let core_tag = format!("{tag}-core");
    let core = run_on(EventsEngine::Core, &core_tag, books, rules).expect("the core runs");
    let block = core.closed_trades.as_ref().expect("the block is on by default");
    let (closed, points) = (block.trades.len(), core.equity_curve.len());
    let counts = NoteBacktestEventsCounts::Counted {
        fills_simulator: sim_fills.len(),
        fills_core: core_fills.len(),
        closed_simulator: closed,
        closed_core: closed,
        points_simulator: points,
        points_core: points,
        curve_points_differing: 0,
    };
    let agree = NoteBacktestEvents::EnginesAgree {
        counts,
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    assert_eq!(
        format!("{both:?}"),
        with_line(&core, &agree),
        "{tag}: the core's record, one line more"
    );
}

/// **L1, `price_order`**: a long under an exit (a target at 110, a stop at 95) and an entry buy limit at 97 meets a bar
/// that falls to 94 and rises to 112. The walk is cut at every level and the book ranked entries first: the entry fills
/// at 97, then the stop at 95, then the target at 110. Without the rule the one stretch from 100 to 94 fires the stop
/// and the entry together, adverse first: the stop, then the entry.
#[test]
fn the_price_order_fills_each_level_where_the_walk_reaches_it_on_the_core() {
    let bars = [FLAT, STILL, (100.0, 112.0, 94.0, 105.0)];
    let rules = ["path_walk", "price_order"];
    let (with, without) = with_and_without("in-bar-price", "price", &bars, &rules);
    let held = (1, 1.0, 100.0);
    assert_eq!(with, [held, (1, 1.0, 97.0), (-1, 1.0, 95.0), (-1, 1.0, 110.0)], "the rule");
    assert_eq!(
        without,
        [held, (-1, 1.0, 95.0), (1, 1.0, 97.0), (-1, 1.0, 110.0)],
        "the walk alone"
    );
    assert_both_agree("in-bar-price-both", "price", &bars, &rules);
}

/// **L1, `ties_in_placement_order`**: three exits of a short of 4.5 share a stop at 105, with targets at 95, 90 and
/// 97. By their lowest level the exit with the farthest target fills first (2, then 1, then 1.5); under the ties rule
/// each stop fills at its own level, in the order placed (1, 2, 1.5).
#[test]
fn the_ties_rule_fills_one_levels_stops_in_placement_order_on_the_core() {
    let bars = [FLAT, STILL, (100.0, 106.0, 99.0, 104.0)];
    let rules = ["path_walk", "price_order", "ties_in_placement_order"];
    let (with, without) = with_and_without("in-bar-ties", "ties", &bars, &rules);
    let short = (-1, 4.5, 100.0);
    assert_eq!(with, [short, (1, 1.0, 105.0), (1, 2.0, 105.0), (1, 1.5, 105.0)], "the rule");
    assert_eq!(without, [short, (1, 2.0, 105.0), (1, 1.0, 105.0), (1, 1.5, 105.0)], "by the exit");
    assert_both_agree("in-bar-ties-both", "ties", &bars, &rules);
}

/// **L2, `queue_order`**: a sell stop, a buy limit and a market sell placed in that order all fill at the next open.
/// The queue puts the market order first and the buy ahead of the resting sell (sell 3, buy 2, sell 1); without the
/// rule the walk's one point fills them adverse first in the order placed (sell 1, buy 2, sell 3).
#[test]
fn the_queue_order_fills_the_book_in_its_queue_on_the_core() {
    let bars = [FLAT, (98.0, 98.5, 97.5, 98.0)];
    let rules = ["path_walk", "queue_order"];
    let (with, without) = with_and_without("in-bar-queue", "queue", &bars, &rules);
    assert_eq!(with, [(-1, 3.0, 98.0), (1, 2.0, 98.0), (-1, 1.0, 98.0)], "the rule");
    assert_eq!(without, [(-1, 1.0, 98.0), (1, 2.0, 98.0), (-1, 3.0, 98.0)], "the walk alone");
    assert_both_agree("in-bar-queue-both", "queue", &bars, &rules);
}

/// **L2, `queue_order` on an exit's legs**: an exit's if-touched leg (2 at 108) placed after its target limit (1 at
/// 110) goes ahead of it, so an open past both fills the if-touched leg first.
#[test]
fn the_queue_order_puts_an_if_touched_leg_ahead_of_its_exits_limit_on_the_core() {
    let bars = [FLAT, STILL, (111.0, 112.0, 110.5, 111.0)];
    let rules = ["path_walk", "queue_order"];
    let (with, without) = with_and_without("in-bar-touched", "touched", &bars, &rules);
    let long = (1, 3.0, 100.0);
    assert_eq!(with, [long, (-1, 2.0, 111.0), (-1, 1.0, 111.0)], "the rule");
    assert_eq!(without, [long, (-1, 1.0, 111.0), (-1, 2.0, 111.0)], "the walk alone");
    assert_both_agree("in-bar-touched-both", "touched", &bars, &rules);
}

/// **L3, `trail_from_fill`**: a trailing exit (trail 2, activation 101) placed on its entry's fill at 100 waits for
/// the next price to reach 101, which the next bar never does: no exit fills. Without the rule it is armed by the
/// entry bar's close (102) and fills at 100 on the next bar. `both` names a difference: the simulator hands the hook
/// its fill inside the entry's bar and walks on from it, so its exit activates and fills in that same bar, where the
/// core's first meets the next bar (the paper book's declared residual E1).
#[test]
fn the_trail_from_a_fill_waits_for_its_activation_on_the_core() {
    let bars = [FLAT, (100.0, 104.0, 99.0, 102.0), (100.6, 100.8, 97.0, 98.0)];
    let rules = ["path_walk", "trail_from_fill"];
    let (with, without) = with_and_without("in-bar-trail", "trail", &bars, &rules);
    assert_eq!(with, [(1, 1.0, 100.0)], "the rule");
    assert_eq!(without, [(1, 1.0, 100.0), (-1, 1.0, 100.0)], "armed by the close");
    let tag = "in-bar-trail-both";
    let both = run(EventsEngine::Both, tag, "trail", &bars, &rules).expect("both run");
    let (sim, core) = (fills("sim", tag), fills("core", tag));
    assert_eq!(core, with, "the core's fills under both");
    assert_ne!(sim, core, "the simulator fills the exit inside the entry's bar: {sim:?}");
    let mut record = both.clone();
    let line = record.data_warnings.pop().expect("both's line");
    let core_run = run(EventsEngine::Core, &format!("{tag}-core"), "trail", &bars, &rules)
        .expect("the core runs");
    assert_eq!(format!("{record:?}"), format!("{core_run:?}"), "the core's record");
    assert!(line.words.contains("differ"), "both says the engines differ: {}", line.words);
}

/// **L4, `committed_stops`**: a long of 1 under a lone exit stop at 95 and an entry sell stop of 2 at 97 meets an open
/// at 94, past both. The entry fills first (the price order ranks entries first) and turns the position short; the
/// committed exit stop fills after it, opening its size the other way: short 2. Without the rule the exit, still
/// reduce-only, has nothing left to reduce and ends unfilled: short 1.
#[test]
fn a_committed_stop_fills_past_the_reversal_on_the_core() {
    let bars = [FLAT, STILL, (94.0, 96.0, 92.0, 93.0)];
    let rules = ["path_walk", "price_order", "committed_stops"];
    let (with, without) = with_and_without("in-bar-committed", "committed", &bars, &rules);
    let long = (1, 1.0, 100.0);
    assert_eq!(with, [long, (-1, 2.0, 94.0), (-1, 1.0, 94.0)], "the rule");
    assert_eq!(without, [long, (-1, 2.0, 94.0)], "reduce-only to the end");
    assert_both_agree("in-bar-committed-both", "committed", &bars, &rules);
}

/// **L5, `reduce_only_at_fill`**: the core's brokers answer `rests_reduce_only_while_flat` as the rule says, so a
/// strategy places an entry's guard while flat, and it rests and fills once the entry did (buy at 101, sell at 97);
/// without the rule the broker answers no, and the strategy places the entry alone.
#[test]
fn a_reduce_only_order_rests_while_flat_on_the_core() {
    let bars = [FLAT, (100.0, 102.0, 96.0, 98.0)];
    let rules = ["reduce_only_at_fill"];
    let (with, without) = with_and_without("in-bar-guard", "guard", &bars, &rules);
    assert_eq!(with, [(1, 1.0, 101.0), (-1, 1.0, 97.0)], "the rule");
    assert_eq!(without, [(1, 1.0, 101.0)], "no guard while flat");
    assert_both_agree("in-bar-guard-both", "guard", &bars, &rules);
}

/// **An order the latency gate holds would skip the in-bar rules, and no profile reaches one**: the paper book's
/// `terms_submitted` returns as `hold_order` takes an order in flight, before the rules' word, and the gate holds only
/// what is sent on a tick replay's quote clock (`crates/vike-paper/src/client/latency.rs`'s `gates_now`), where the
/// rules are a bar replay's. A profile stating both is refused as it loads, on either kind: on bars by the latency,
/// on ticks by the rules.
#[test]
fn a_latency_beside_an_in_bar_rule_is_refused_as_the_profile_loads() {
    let bars = [FLAT];
    let books = [(ON, "queue", &bars[..])];
    for word in UNBUILT {
        let text =
            text_on(word, "in-bar-late", &books, &["queue_order"], "order_latency_ms = 50\n");
        let key = "exchange.order_latency_ms";
        let latency =
            HarnessError::from(RefusalBacktestProfile::ExchangeLatencyTickModeOnly { key });
        assert_eq!(ProfileBacktest::from_toml_str(&text).err(), Some(latency), "bars, {word}");
    }
    let pair = "snap_to_properties = true\norder_latency_ms = 50\n\n[exchange.in_bar]\nqueue_order = true\n";
    let text = TICK.replace("snap_to_properties = true\n", pair);
    assert_ne!(text, TICK, "the pair is stated");
    for word in UNBUILT {
        let loaded = ProfileBacktest::from_toml_str(&format!("{text}{}", events(word)));
        let rules = HarnessError::from(RefusalBacktestProfile::ExchangeInBarBarModeOnly);
        assert_eq!(loaded.err(), Some(rules), "ticks, {word}");
    }
}

/// A portfolio's other symbols here.
const ETH: &str = "ETHUSDT";
const SOL: &str = "SOLUSDT";

/// **The rules on a portfolio** (`vike_paper::ExecutionClientPaperMulti`, a book a symbol, each built through
/// `vike_paper::exchange_terms`): every symbol's book is given the rules and hears its own orders' facts alone.
/// BTCUSDT and ETHUSDT each place an exit at the same bar, its if-touched leg after its limit, and SOLUSDT a plain
/// book; each fills as it does on its own
/// ([`the_queue_order_puts_an_if_touched_leg_ahead_of_its_exits_limit_on_the_core`],
/// [`the_queue_order_fills_the_book_in_its_queue_on_the_core`]). An exit's fact told to another symbol's book would
/// leave its leg behind its limit there, and that book's next order would meet a fact not its own.
#[test]
fn every_symbols_book_keeps_the_rules_and_its_own_facts_in_a_portfolio_on_the_core() {
    let touched = [FLAT, STILL, (111.0, 112.0, 110.5, 111.0)];
    let queue = [FLAT, (98.0, 98.5, 97.5, 98.0), FLAT];
    let books =
        [(ON, "touched", &touched[..]), (ETH, "touched", &touched[..]), (SOL, "queue", &queue[..])];
    let rules = ["path_walk", "queue_order"];
    let (tag, without) = ("in-bar-folio", "in-bar-folio-without");
    run_on(EventsEngine::Core, tag, &books, &rules).expect("the core runs the portfolio");
    run_on(EventsEngine::Core, without, &books, &rules[..1]).expect("the core runs without it");
    let long = (1, 3.0, 100.0);
    for symbol in [ON, ETH] {
        let (with, walk) = (fills_on("core", tag, symbol), fills_on("core", without, symbol));
        assert_eq!(with, [long, (-1, 2.0, 111.0), (-1, 1.0, 111.0)], "{symbol}: the rule");
        assert_eq!(walk, [long, (-1, 1.0, 111.0), (-1, 2.0, 111.0)], "{symbol}: the walk alone");
    }
    let (with, walk) = (fills_on("core", tag, SOL), fills_on("core", without, SOL));
    assert_eq!(with, [(-1, 3.0, 98.0), (1, 2.0, 98.0), (-1, 1.0, 98.0)], "{SOL}: the rule");
    assert_eq!(walk, [(-1, 1.0, 98.0), (1, 2.0, 98.0), (-1, 3.0, 98.0)], "{SOL}: the walk alone");
    assert_both_agree_on("in-bar-folio-both", &books, &rules);
}
