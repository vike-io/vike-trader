//! **Every declared difference between the two backtest engines, pinned** (the core-route plan's B14): one run on
//! `[run] events = "both"` for each row of `crates/vike-backtest/src/run/core_route/both.rs`'s "Declared
//! differences" table that a profile reaches on the core, a fixed book of orders over a few hand-made hourly bars
//! ([`Script`]). Each test asserts what `both` names first (what, the how-many-th of its kind, where, each engine's
//! value), or, for a row whose rule no longer differs (closed), that `both` finds the engines agree; and that the
//! rest of `both`'s answer is the core's own record. In every gap the core is right (the owner's ruling of
//! 2026-12-28): no row here is fixed in the simulator.

use vike_model::{
    ContingencyType, OrderListLeg, OrderRelease, OrderReleasePrice, OrderReleasePriceSide,
    OrderType, ProfileEngineSlippage, SlippageModel, TimeInForce,
};

use super::*;

/// The symbol a run here trades.
const ON: &str = "BTCUSDT";
/// The second symbol of the one multi-symbol run.
const ETH: &str = "ETHUSDT";

/// A bar's open, high, low, close and volume.
type Ohlcv = (f64, f64, f64, f64, f64);

/// A bar at 100 that reaches nothing.
const FLAT: Ohlcv = (100.0, 100.0, 100.0, 100.0, 10.0);
/// A bar at 100 with a little range: what fills a market order placed on [`FLAT`], and reaches nothing more.
const STILL: Ohlcv = (100.0, 100.5, 99.5, 100.0, 10.0);

/// One verb a [`Script`] calls.
#[derive(Clone, Copy)]
enum Act {
    /// `OrderBroker::place` on its own symbol: side, size, order, reduce-only.
    Place(i32, f64, OrderPlacement, bool),
    /// `OrderBroker::place` on the run's symbol `symbol`: side, size, order.
    On(&'static str, i32, f64, OrderPlacement),
    /// `OrderBroker::modify` of the script's `k`-th order placed to a new price.
    Modify(usize, f64),
    /// `OrderBroker::place_group` on its own symbol: the list the function builds.
    Group(fn() -> Vec<(String, OrderListLeg)>),
    /// Each engine's cancel-all verb ([`Verbs::cancel_every`]).
    CancelAll,
    /// Each engine's held market verb ([`Verbs::market_at`]): side, size, and the release the function builds.
    At(i32, f64, fn() -> OrderRelease),
}

/// The acts a script calls, by the bar (counted from 0, its own symbol's) it calls them on.
type Acts = &'static [(usize, &'static [Act])];

/// The verbs only one engine's broker has (`OrderBroker` carries neither), each engine's own.
trait Verbs {
    /// Cancel every working order: the simulator's `cancel_all` of `own`, the core's `mass_cancel`.
    fn cancel_every(&mut self, own: &str);
    /// A market order of `qty` on `own`, held until `release` holds (`submit_market_at` on both).
    fn market_at(&mut self, own: &str, side: i32, qty: f64, release: OrderRelease);
}

impl Verbs for OrderBrokerSimulator {
    fn cancel_every(&mut self, own: &str) {
        self.cancel_all(own);
    }
    fn market_at(&mut self, own: &str, side: i32, qty: f64, release: OrderRelease) {
        self.submit_market_at(own, side, qty, release);
    }
}

impl Verbs for LiveBroker<'_> {
    fn cancel_every(&mut self, _own: &str) {
        self.mass_cancel();
    }
    fn market_at(&mut self, _own: &str, side: i32, qty: f64, release: OrderRelease) {
        self.submit_market_at(SymbolId::OWN, side, qty, release);
    }
}

/// One leg of a list on its own symbol: side, size, kind, limit, trigger, parent (OTO) and OCO siblings; every leg
/// but an entry is reduce-only.
fn leg(
    (side, qty, order_type): (i32, f64, OrderType),
    (price, trigger_price): (Option<f64>, Option<f64>),
    parent: Option<usize>,
    linked: Vec<usize>,
    reduce_only: bool,
) -> (String, OrderListLeg) {
    let leg = OrderListLeg {
        side,
        qty,
        order_type,
        price,
        trigger_price,
        trail: None,
        reduce_only,
        time_in_force: TimeInForce::Gtc,
        parent,
        contingency: (!linked.is_empty()).then_some(ContingencyType::Oco),
        linked,
        order_client_id: None,
    };
    (String::new(), leg)
}

/// An OTO list: a buy of 3 of `kind`, and its child, a sell limit of 3 at 110 armed by its fill.
fn oto_of(kind: OrderType) -> Vec<(String, OrderListLeg)> {
    vec![
        leg((1, 3.0, kind), (None, None), None, vec![], false),
        leg((-1, 3.0, OrderType::Limit), (Some(110.0), None), Some(0), vec![], true),
    ]
}

/// [`oto_of`] a market buy.
fn oto() -> Vec<(String, OrderListLeg)> {
    oto_of(OrderType::Market)
}

/// [`oto_of`] a market-to-limit buy.
fn oto_market_to_limit() -> Vec<(String, OrderListLeg)> {
    oto_of(OrderType::MarketToLimit)
}

/// An OCO exit of a long 3: a sell limit at 105 and a sell stop at 95, each cancelling the other.
fn oco() -> Vec<(String, OrderListLeg)> {
    vec![
        leg((-1, 3.0, OrderType::Limit), (Some(105.0), None), None, vec![1], true),
        leg((-1, 3.0, OrderType::Stop), (None, Some(95.0)), None, vec![0], true),
    ]
}

/// A release at the middle of bar 2 (time alone).
fn mid_bar_two() -> OrderRelease {
    OrderRelease { at: START + 2 * HOUR + HOUR / 2, price: None }
}

/// A release from bar 2's open, once [`ON`]'s price stands at or above 101.
fn at_101() -> OrderRelease {
    let price = OrderReleasePrice {
        symbol: Symbol::new(ON),
        level: 101.0,
        side: OrderReleasePriceSide::Above,
        venue: None,
    };
    OrderRelease { at: START + 2 * HOUR, price: Some(price) }
}

/// The five entries of pilot C1's shape: sizes whose float sum, less the first four, falls 13 ulp short of the fifth.
const DUST: [f64; 5] = [0.0127942169, 0.0136285205, 0.0269807675, 0.0430740849, 0.0149520784];

/// `name`'s script: what it calls on its bars.
fn script_of(name: &str) -> Option<Acts> {
    use Act::{At, CancelAll, Group, Modify, On, Place};
    use OrderPlacement::{Iceberg, Limit, Market, Stop, Trailing};
    let acts: Acts = match name {
        // a buy stop at 101; once long, a sell stop at 99 the next bar gaps through
        "stops" => &[
            (0, &[Place(1, 1.0, Stop { trigger: 101.0 }, false)]),
            (1, &[Place(-1, 1.0, Stop { trigger: 99.0 }, true)]),
        ],
        // long 1; a trailing exit of 0.4 placed on a bar, with no activation
        "trail" => &[
            (0, &[Place(1, 1.0, Market, false)]),
            (1, &[Place(-1, 1.0, Trailing { trail: 0.4, activation: None }, true)]),
        ],
        // a buy limit at 99 that the next bar fills
        "events" => &[(0, &[Place(1, 1.0, Limit { price: 99.0 }, false)])],
        // a buy limit at 95, moved to 99 a bar later
        "modify" => &[(0, &[Place(1, 1.0, Limit { price: 95.0 }, false)]), (1, &[Modify(0, 99.0)])],
        // a buy iceberg of 3 at 99 showing 1
        "iceberg" => &[(0, &[Place(1, 3.0, Iceberg { price: 99.0, display: 1.0 }, false)])],
        // long 1; two unlinked reduce-only exits, a target at 102 and a stop at 98
        "reduce" => &[
            (0, &[Place(1, 1.0, Market, false)]),
            (
                1,
                &[
                    Place(-1, 1.0, Limit { price: 102.0 }, true),
                    Place(-1, 1.0, Stop { trigger: 98.0 }, true),
                ],
            ),
        ],
        // a market buy of 1 held to the middle of bar 2
        "held-time" => &[(0, &[At(1, 1.0, mid_bar_two)])],
        // a market buy of 2 held from bar 2's open until the price stands at 101
        "held-price" => &[(0, &[At(1, 2.0, at_101)])],
        // an OTO list: a market buy of 3 and its sell limit at 110
        "oto" => &[(0, &[Group(oto)])],
        // the same list, its parent a market-to-limit buy
        "oto-mtl" => &[(0, &[Group(oto_market_to_limit)])],
        // a market buy of 3
        "capped" => &[(0, &[Place(1, 3.0, Market, false)])],
        // long 3; its OCO exit, a target at 105 and a stop at 95
        "oco" => &[(0, &[Place(1, 3.0, Market, false)]), (1, &[Group(oco)])],
        // long 0.1; a sell of 0.15 that reverses it
        "flip" => &[(0, &[Place(1, 0.1, Market, false)]), (2, &[Place(-1, 0.15, Market, false)])],
        // long 1 on bar 4's order, out on bar 6's
        "impact" => &[(4, &[Place(1, 1.0, Market, false)]), (6, &[Place(-1, 1.0, Market, true)])],
        // a buy limit of 600 at 90 resting, then a market buy of 600
        "gate" => &[
            (0, &[Place(1, 600.0, Limit { price: 90.0 }, false)]),
            (1, &[Place(1, 600.0, Market, false)]),
        ],
        // a buy limit at 95 on each symbol, then the engine's cancel-all
        "cancel" => &[
            (
                0,
                &[
                    Place(1, 1.0, Limit { price: 95.0 }, false),
                    On(ETH, 1, 1.0, Limit { price: 95.0 }),
                ],
            ),
            (1, &[CancelAll]),
        ],
        // the five entries of [`DUST`], one a bar, then their five reduce-only exits on one bar
        "dust" => &[
            (0, &[Place(1, DUST[0], Market, false)]),
            (1, &[Place(1, DUST[1], Market, false)]),
            (2, &[Place(1, DUST[2], Market, false)]),
            (3, &[Place(1, DUST[3], Market, false)]),
            (4, &[Place(1, DUST[4], Market, false)]),
            (
                5,
                &[
                    Place(-1, DUST[0], Market, true),
                    Place(-1, DUST[1], Market, true),
                    Place(-1, DUST[2], Market, true),
                    Place(-1, DUST[3], Market, true),
                    Place(-1, DUST[4], Market, true),
                ],
            ),
        ],
        // long 1, bought by a market order whose fill places the trailing exit of [`fill_acts_of`]
        "trail-fill" => &[(0, &[Place(1, 1.0, Market, false)])],
        _ => return None,
    };
    Some(acts)
}

/// `name`'s acts on its fills (counted from 0), none for most.
fn fill_acts_of(name: &str) -> Acts {
    use OrderPlacement::Trailing;
    match name {
        // on the entry's fill, a trailing exit that waits for 101 and trails 2
        "trail-fill" => {
            &[(0, &[Act::Place(-1, 1.0, Trailing { trail: 2.0, activation: Some(101.0) }, true)])]
        }
        _ => &[],
    }
}

/// Each mount's order events, by `{engine}/{tag}`: each event's kind, its name alone.
static EVENTS: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());

/// The order events the mount tagged `tag` heard on `engine`.
fn events_of(engine: &str, tag: &str) -> Vec<String> {
    let key = format!("{engine}/{tag}");
    let all = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
    all.iter().find(|(k, _)| *k == key).map(|(_, kinds)| kinds.clone()).unwrap_or_default()
}

/// A fixed script of verbs ([`script_of`]) on its own symbol, the same on either engine; what it heard recorded in
/// the parent's [`Heard`] under `{engine}/{tag}/{symbol}` (each fill under its own symbol) and in [`EVENTS`]; its
/// params `symbol`, `tag` and `script`, and `impact`, the window of the `market_impact` slippage it states when given.
struct Script {
    engine: &'static str,
    impact: Option<usize>,
    symbol: String,
    tag: String,
    on_bars: Acts,
    on_fills: Acts,
    bars: usize,
    fills: usize,
    placed: Vec<vike_model::OrderStrategyId>,
}

impl Script {
    fn of(engine: &'static str, params: &Params) -> Result<Self, String> {
        let word = |key: &str| {
            params.get(key).and_then(|v| v.as_str()).ok_or(format!("the script reads a {key}"))
        };
        let name = word("script")?;
        let on_bars = script_of(name).ok_or(format!("no script {name}"))?;
        let (symbol, tag) = (word("symbol")?.to_string(), word("tag")?.to_string());
        let on_fills = fill_acts_of(name);
        let impact = params.get("impact").and_then(|v| v.as_integer()).map(|w| w as usize);
        let placed = Vec::new();
        Ok(Script { engine, impact, symbol, tag, on_bars, on_fills, bars: 0, fills: 0, placed })
    }

    /// The acts `acts` names for its `n`-th bar or fill, called in turn.
    fn act<B: OrderBroker + Verbs>(&mut self, broker: &mut B, acts: Acts, n: usize) {
        let Some(&(_, acts)) = acts.iter().find(|(at, _)| *at == n) else { return };
        for &act in acts {
            match act {
                Act::Place(side, qty, order, reduce_only) => {
                    self.placed.push(broker.place(
                        SymbolId::OWN,
                        "",
                        side,
                        qty,
                        order,
                        reduce_only,
                    ));
                }
                Act::On(symbol, side, qty, order) => {
                    let id = broker.symbol(symbol).expect("a symbol of the run");
                    self.placed.push(broker.place(id, "", side, qty, order, false));
                }
                Act::Modify(k, price) => broker.modify(self.placed[k], None, Some(price), None),
                Act::Group(legs) => self.placed.extend(broker.place_group(SymbolId::OWN, legs())),
                Act::CancelAll => broker.cancel_every(&self.symbol),
                Act::At(side, qty, release) => broker.market_at(&self.symbol, side, qty, release()),
            }
        }
    }
}

impl<B: OrderBroker + Verbs> Strategy<B> for Script {
    fn stated_slippage(&self) -> Option<ProfileEngineSlippage> {
        let window = Some(self.impact?);
        let model = SlippageModel::MarketImpact;
        let (value, ticks, tick, base, exec_time, gamma, eta) =
            (None, None, None, None, None, None, None);
        Some(ProfileEngineSlippage {
            model,
            value,
            ticks,
            tick,
            base,
            exec_time,
            window,
            gamma,
            eta,
        })
    }
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        if bar.symbol.is_some_and(|s| s.as_str() != self.symbol) {
            return;
        }
        self.bars += 1;
        self.act(broker, self.on_bars, self.bars - 1);
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        let heard = heard(self.engine, &self.tag, fill.symbol.as_str());
        heard.lock().unwrap_or_else(PoisonError::into_inner).fills.push(fill.clone());
        self.fills += 1;
        self.act(broker, self.on_fills, self.fills - 1);
    }
    fn on_order_event(&mut self, _broker: &mut B, event: &OrderEvent) {
        let kind = format!("{:?}", event.kind);
        let name = kind.split([' ', '{', '(']).next().unwrap_or_default().to_string();
        let key = format!("{}/{}", self.engine, self.tag);
        let mut all = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
        match all.iter_mut().find(|(k, _)| *k == key) {
            Some((_, kinds)) => kinds.push(name),
            None => all.push((key, vec![name])),
        }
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

/// A symbol a run trades and its bars, hourly from [`START`].
type Book<'a> = (&'a str, &'a [Ohlcv]);

/// The run on `word` of `script` tagged `tag`, one `[strategy]` over `books` (the first its own symbol), every table
/// of `tables` after it; a `script` written `name,param = value` gives its strategy that one param more.
fn run(
    word: EventsEngine,
    tag: &str,
    script: &str,
    books: &[Book<'_>],
    tables: &str,
) -> Result<TradingRecord, HarnessError> {
    let symbols: Vec<&str> = books.iter().map(|&(symbol, _)| symbol).collect();
    let (script, more) = script.split_once(',').unwrap_or((script, ""));
    let strategy = format!(
        "[strategy]\nfile = \"trend/backtest_single_ema_cross.rs\"\n[strategy.params]\n\
         size = {{ order_units = 1.0 }}\nsymbol = \"{}\"\ntag = \"{tag}\"\nscript = \"{script}\"\n{more}\n",
        symbols[0]
    );
    let n = books.iter().map(|(_, bars)| bars.len()).max().unwrap_or(0);
    let text = probe_text_of(word, &symbols, n, &strategy, tables);
    let profile = ProfileBacktest::from_toml_str(&text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(sim_script)
        .with_stand_in_core(core_script);
    let store = HistoryStoreMemory::new();
    for &(symbol, bars) in books {
        let bars: Vec<Bar> = (bars.iter().enumerate())
            .map(|(i, &(open, high, low, close, volume))| Bar {
                timestamp: START + i as i64 * HOUR,
                open,
                high,
                low,
                close,
                volume,
                symbol: None,
            })
            .collect();
        store.append_bars(VENUE, symbol, HOURLY, &bars, None).expect("the double stores bars");
    }
    run_backtest(&profile, Arc::new(store))
}

/// What the mount tagged `tag` heard fill on `symbol` on `engine`: each fill's hour (from [`START`]), side, size and
/// price.
fn fills(engine: &str, tag: &str, symbol: &str) -> Vec<(i64, i32, f64, f64)> {
    let heard = heard(engine, tag, symbol);
    let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
    heard.fills.iter().map(|f| ((f.timestamp - START) / HOUR, f.side, f.size, f.price)).collect()
}

/// `both`'s run of `script` tagged `tag` over `books` under `tables`: its answer is the core's own record (run again,
/// tagged `{tag}-core`) and one line more, whose words this answers (each engine's fills printed beside them).
fn both_says(tag: &str, script: &str, books: &[Book<'_>], tables: &str) -> String {
    let mut both = run(EventsEngine::Both, tag, script, books, tables).expect("both run");
    let line = both.data_warnings.pop().expect("both's line");
    let core = run(EventsEngine::Core, &format!("{tag}-core"), script, books, tables)
        .expect("the core runs");
    assert_eq!(format!("{both:?}"), format!("{core:?}"), "{tag}: the core's record, one line more");
    let sim = run(EventsEngine::Simulator, &format!("{tag}-sim"), script, books, tables)
        .expect("the simulator runs");
    println!("{tag}: the simulator's drops {:?}, the core's {:?}", drops(&sim), drops(&core));
    for &(symbol, _) in books {
        let (sim, core) = (fills("sim", tag, symbol), fills("core", tag, symbol));
        println!("{tag} {symbol}: the simulator's fills {sim:?}, the core's {core:?}");
    }
    println!("{tag}: {}", line.words);
    line.words
}

/// Each order `record` dropped: the hour (from [`START`]) it was refused at, its reason and its size.
fn drops(record: &TradingRecord) -> Vec<(i64, String, f64)> {
    let TradingRecordSource::Backtest(counts) = &record.source else { return Vec::new() };
    let at = |i: usize| counts.dropped_at.get(i).map_or(-1, |ts| (ts - START) / HOUR);
    let each = counts.dropped.iter().enumerate();
    each.map(|(i, d)| (at(i), format!("{:?}", d.reason), d.size)).collect()
}

/// What `words` says before its counts: the verdict, and for a difference what, which, where and each value.
fn verdict(words: &str) -> &str {
    words.split_once(';').map_or(words, |(head, _)| head)
}

/// `both`'s verdict that the engines agree.
fn agree() -> String {
    let note = NoteBacktestEvents::EnginesAgree {
        counts: no_trade_counts(0),
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    verdict(&note.to_string()).to_string()
}

/// `both`'s verdict that the engines first differ at `what`, its `at`-th, at `place`, each engine's value.
fn differ(
    what: EventsCompared,
    at: usize,
    place: NoteBacktestEventsPlace,
    simulator: NoteBacktestEventsValue,
    core: NoteBacktestEventsValue,
) -> String {
    let note = NoteBacktestEvents::EnginesDiffer {
        what,
        at,
        place,
        simulator,
        core,
        counts: no_trade_counts(0),
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    verdict(&note.to_string()).to_string()
}

/// `symbol`'s entry at the open of bar `hour`.
fn entry(symbol: &str, hour: i64) -> NoteBacktestEventsPlace {
    NoteBacktestEventsPlace::Entry { symbol: symbol.to_string(), timestamp: START + hour * HOUR }
}

fn number(value: f64) -> NoteBacktestEventsValue {
    NoteBacktestEventsValue::Number { value }
}

/// **A4, the stop verb** (with `exchange.emulator_release_stops` at its default `false`; `true` is refused on the
/// core by its key): a buy stop at 101 fills where the bar reaches it, and the exit stop at 99 at the open of the bar
/// that gaps through it, on both engines. Closed.
#[test]
fn a4_a_resting_stop_fills_at_its_trigger_on_both_engines() {
    let bars = [
        FLAT,
        (100.0, 102.0, 99.5, 101.5, 10.0),
        (101.0, 101.5, 100.5, 101.0, 10.0),
        (98.0, 98.5, 97.0, 97.5, 10.0),
    ];
    let tag = "declared-a4";
    let words = both_says(tag, "stops", &[(ON, &bars[..])], "");
    assert_eq!(fills("sim", tag, ON), [(1, 1, 1.0, 101.0), (3, -1, 1.0, 98.0)], "the stops fill");
    assert_eq!(verdict(&words), agree());
}

/// **A5, a trailing order placed on a bar** (no activation, trailing 0.4 from the close it is placed at): its stop at
/// 99.6 fills where the next bar falls through it, on both engines. Closed; one placed on a fill is the paper laws'
/// residual E1 ([`e1_a_fill_hooks_exit_fills_inside_the_entrys_bar_on_the_simulator_alone`]).
#[test]
fn a5_a_trailing_exit_placed_on_a_bar() {
    let bars = [FLAT, STILL, (100.0, 100.2, 99.0, 99.2, 10.0), FLAT];
    let tag = "declared-a5";
    let words = both_says(tag, "trail", &[(ON, &bars[..])], "");
    assert_eq!(fills("sim", tag, ON), [(1, 1, 1.0, 100.0), (2, -1, 1.0, 99.6)], "the trail fills");
    assert_eq!(verdict(&words), agree());
}

/// **A7, order events: not compared** by `both` (`compare` reads fills, closed trades, the curve, the money and
/// the drops): a buy limit that rests and fills is heard under other events on each engine, and `both` agrees.
#[test]
fn a7_order_events_are_not_compared() {
    let bars = [FLAT, (100.0, 100.5, 98.5, 99.5, 10.0)];
    let tag = "declared-a7";
    let words = both_says(tag, "events", &[(ON, &bars[..])], "");
    let (sim, core) = (events_of("sim", tag), events_of("core", tag));
    println!("{tag}: the simulator's events {sim:?}, the core's {core:?}");
    assert_eq!(fills("core", tag, ON), [(1, 1, 1.0, 99.0)], "the limit fills");
    assert_ne!(sim, core, "each engine's events");
    assert_eq!(verdict(&words), agree());
}

/// **A14, modify**: a buy limit moved from 95 to 99 fills at 99 on both engines (the paper book declares its modify
/// in place, `vike_paper::ExecutionClientPaper`'s `modify_semantics`, as the simulator modifies). Closed.
#[test]
fn a14_a_modified_limit_fills_at_its_new_price_on_both_engines() {
    let bars = [FLAT, STILL, (100.0, 100.5, 98.5, 99.0, 10.0)];
    let tag = "declared-a14";
    let words = both_says(tag, "modify", &[(ON, &bars[..])], "");
    assert_eq!(fills("core", tag, ON), [(2, 1, 1.0, 99.0)], "the limit fills at its new price");
    assert_eq!(verdict(&words), agree());
}

/// **B2, when emulation works**: an iceberg of 3 showing 1 at 99 (an emulated order), over bars that each trade
/// through 99. Both engines fill all 3 at 99 on the first of them, so the batch an engine works emulated orders in
/// does not show. Closed for this shape; a pegged order is not run here.
#[test]
fn b2_an_iceberg_is_worked_on_both_engines() {
    let dip = (100.0, 100.5, 98.5, 99.5, 10.0);
    let bars = [FLAT, dip, dip, dip, dip];
    let tag = "declared-b2";
    let words = both_says(tag, "iceberg", &[(ON, &bars[..])], "");
    assert_eq!(fills("sim", tag, ON), [(1, 1, 3.0, 99.0)], "the whole iceberg on its first bar");
    assert_eq!(verdict(&words), agree());
}

/// **B4, a reduce-only order with nothing to reduce** (pilot C2, the paper laws' E2): long 1 under two unlinked
/// reduce-only exits, a target at 102 and a stop at 98. The target fills and the position is flat; the core ends
/// the stop there (`vike_paper::ExecutionClientPaper::end_reduce_only_exits`, not a drop), the simulator keeps it
/// resting and drops it when the next bar reaches it (`backtest.order.reduce_only_no_position`). The fills agree; the count of dropped orders is
/// the first difference.
#[test]
fn b4_a_reduce_only_exit_with_nothing_to_reduce_is_a_drop_on_the_simulator_alone() {
    let bars = [FLAT, STILL, (100.0, 103.0, 99.5, 102.5, 10.0), (102.0, 102.5, 97.0, 97.5, 10.0)];
    let tag = "declared-b4";
    let words = both_says(tag, "reduce", &[(ON, &bars[..])], "");
    assert_eq!(fills("sim", tag, ON), fills("core", tag, ON), "the fills");
    let first =
        differ(EventsCompared::Denials, 0, NoteBacktestEventsPlace::Run, number(1.0), number(0.0));
    assert_eq!(verdict(&words), first);
}

/// **B5, a held release by time**: a market buy of 1 held to the middle of bar 2. Both engines release it at the first
/// step at or past its time, bar 2's close (the core judges a held order at its history run's steps, never by a timer
/// between two of them), and fill it at bar 3's open (101), never at bar 2's (99), a price from before its release.
/// Closed.
#[test]
fn b5_a_market_order_held_by_time_fills_at_the_open_after_its_release_on_both_engines() {
    let bars =
        [FLAT, FLAT, (99.0, 99.5, 98.5, 99.0, 10.0), (101.0, 101.5, 100.5, 101.0, 10.0), FLAT];
    let tag = "declared-b5-time";
    let words = both_says(tag, "held-time", &[(ON, &bars[..])], "");
    assert_eq!(fills("sim", tag, ON), [(3, 1, 1.0, 101.0)], "the simulator's fill at bar 3's open");
    assert_eq!(fills("core", tag, ON), fills("sim", tag, ON), "the core's");
    assert_eq!(verdict(&words), agree());
}

/// **B5, a held release by price**: a market buy of 2 held from bar 2's open until the price stands at 101. Both
/// engines judge it at each bar's close, release it at bar 3's (101.2, the first at or above 101) and fill it at bar
/// 4's open; the core's run ends. Closed.
#[test]
fn b5_a_market_order_held_by_price_fills_after_the_first_close_that_meets_it_on_both_engines() {
    let bars = [
        FLAT,
        FLAT,
        STILL,
        (100.0, 101.5, 99.8, 101.2, 10.0),
        (101.2, 101.5, 101.0, 101.3, 10.0),
        FLAT,
    ];
    let tag = "declared-b5-price";
    let words = both_says(tag, "held-price", &[(ON, &bars[..])], "");
    assert_eq!(fills("sim", tag, ON), [(4, 1, 2.0, 101.2)], "the simulator's fill at bar 4's open");
    assert_eq!(fills("core", tag, ON), fills("sim", tag, ON), "the core's");
    assert_eq!(verdict(&words), agree());
}

/// **B5, a held release by price that never holds**: the same order over bars that never reach 101 stays held on both
/// engines, fills nothing, and the core's run ends.
#[test]
fn b5_a_market_order_held_by_a_price_never_met_ends_the_run_held_on_both_engines() {
    let tag = "declared-b5-never";
    let words = both_says(tag, "held-price", &[(ON, &[FLAT, FLAT, STILL, STILL, FLAT][..])], "");
    assert!(fills("core", tag, ON).is_empty(), "the core fills nothing");
    assert_eq!(verdict(&words), agree());
}

/// The volume cap of the partial-fill rows: a fill takes at most a tenth of its bar's volume.
const VOLUME_CAP: &str = "[exchange]\nvolume_limit = 0.1\n";

/// **C2, an OTO child arms on its parent's first partial fill on the simulator, on the full fill on the core**: does
/// not show on bars. A market buy of 3 capped to 1 by the bar's volume, its child a sell limit at 110 that the next bar
/// reaches: the parent's rest ends in the bar of its first fill (`vike_fills::fill_resolution::volume_cap_rest`'s
/// `Ends`), and the core's child fills on the same bar at the same size as the simulator's. The fills agree; the first
/// difference is the declared end of that rest
/// ([`capped_rest_a_volume_capped_rest_is_a_drop_on_the_simulator_and_a_cancel_on_the_core`]). A parent whose rest
/// rests on (a market-to-limit) the simulator drops from its list
/// ([`mtl_leg_a_market_to_limit_list_leg_is_dropped_by_the_simulator_and_filled_on_the_core`]).
#[test]
fn c2_an_oto_child_fills_on_the_bar_of_its_parents_first_partial_on_both_engines() {
    let bars = [FLAT, STILL, (105.0, 111.0, 104.0, 110.0, 10.0), FLAT];
    let tag = "declared-c2";
    let words = both_says(tag, "oto", &[(ON, &bars[..])], VOLUME_CAP);
    assert_eq!(fills("sim", tag, ON), [(1, 1, 1.0, 100.0), (2, -1, 1.0, 110.0)], "the fills");
    assert_eq!(fills("core", tag, ON), fills("sim", tag, ON), "the core's");
    let first =
        differ(EventsCompared::Denials, 0, NoteBacktestEventsPlace::Run, number(1.0), number(0.0));
    assert_eq!(verdict(&words), first);
}

/// **A market-to-limit leg of a list is dropped by the simulator, filled on the core** (declared, the core right):
/// [`c2_an_oto_child_fills_on_the_bar_of_its_parents_first_partial_on_both_engines`]'s list, its parent a
/// market-to-limit buy of 3, under the same cap. The simulator drops the parent whole when it is placed; the core fills
/// it by the market-to-limit law (`vike_model::order_fill_price` at bar 1's open, then
/// `vike_fills::fill_resolution::volume_cap_rest`'s `Rests`): 1 at 100 on bar 1, the other 2 resting as a limit at
/// that fill's price, which bar 3 fills 1 of; its child, unarmed while the parent is not full (C2's rule), sells
/// nothing on bar 2. The first fill is the first difference.
#[test]
fn mtl_leg_a_market_to_limit_list_leg_is_dropped_by_the_simulator_and_filled_on_the_core() {
    let bars = [FLAT, STILL, (105.0, 111.0, 104.0, 110.0, 10.0), FLAT];
    let tag = "declared-oto-mtl";
    let words = both_says(tag, "oto-mtl", &[(ON, &bars[..])], VOLUME_CAP);
    assert!(fills("sim", tag, ON).is_empty(), "the simulator fills nothing");
    assert_eq!(fills("core", tag, ON), [(1, 1, 1.0, 100.0), (3, 1, 1.0, 100.0)], "the core's");
    let first = differ(
        EventsCompared::FillTimestamp,
        0,
        entry(ON, 1),
        NoteBacktestEventsValue::Lacking,
        number((START + HOUR) as f64),
    );
    assert_eq!(verdict(&words), first);
}

/// **A volume-capped order's cut-off rest is a drop on the simulator, a cancel on the core** (declared, the core
/// right: an accepted order partly filled whose rest is cut ENDS as a cancel with its cause; a denial is an order never
/// accepted): a market buy of 3 capped to 1 by the bar's volume. Both fill 1 and end the rest of 2
/// (`vike_fills::fill_resolution::volume_cap_rest`'s `Ends`); the simulator lists it among its dropped orders, the
/// core's book ends it `OrderCanceled` (`vike_model::CancelCause::VolumeCap`), which no count of the core's drops
/// holds. The fills agree; the count of dropped orders is the first difference.
#[test]
fn capped_rest_a_volume_capped_rest_is_a_drop_on_the_simulator_and_a_cancel_on_the_core() {
    let bars = [FLAT, STILL, FLAT];
    let tag = "declared-capped";
    let words = both_says(tag, "capped", &[(ON, &bars[..])], VOLUME_CAP);
    assert_eq!(fills("sim", tag, ON), [(1, 1, 1.0, 100.0)], "the capped fill");
    assert_eq!(fills("core", tag, ON), fills("sim", tag, ON), "the fills");
    let first =
        differ(EventsCompared::Denials, 0, NoteBacktestEventsPlace::Run, number(1.0), number(0.0));
    assert_eq!(verdict(&words), first);
}

/// **C3, an OCO sibling is cancelled on the first partial fill on the simulator, on the full fill on the core**: a
/// long 3 under its OCO exit (a target at 105, a stop at 95); the target fills 1 of 3 on a thin bar, then the next
/// bar falls through 95.
#[test]
fn c3_an_oco_sibling_is_cancelled_on_the_first_partial_on_the_simulator_alone() {
    let bars = [
        (100.0, 100.0, 100.0, 100.0, 100.0),
        (100.0, 100.5, 99.5, 100.0, 100.0),
        (100.0, 106.0, 99.5, 105.0, 10.0),
        (99.0, 99.5, 94.0, 94.5, 100.0),
        (94.5, 94.5, 94.5, 94.5, 100.0),
    ];
    let tag = "declared-c3";
    let words = both_says(tag, "oco", &[(ON, &bars[..])], VOLUME_CAP);
    let first = differ(
        EventsCompared::FillTimestamp,
        2,
        entry(ON, 3),
        NoteBacktestEventsValue::Lacking,
        number((START + 3 * HOUR) as f64),
    );
    assert_eq!(verdict(&words), first);
}

/// **D12, a reversal below the minimum** (`[risk] order_value_min = 5`): long 0.1 bought at 100 (worth 10), the price
/// falls to 20 (the position worth 2), then a sell of 0.15 placed there, worth 3: below the minimum and more than the
/// position, so no covered reduce. Both engines refuse it whole when it is placed, by the one refusal id, and fill
/// only the entry. Closed for the risk floor; the split at the fill the row names is the venue grid's
/// (`vike_simulator`'s below-min reversals), which only `exchange.snap_to_properties` reads and the core refuses by
/// that key.
#[test]
fn d12_a_reversal_below_the_minimum() {
    let low = (20.0, 20.5, 19.5, 20.0, 10.0);
    let bars = [FLAT, STILL, low, low, low];
    let tables = "[risk]\norder_value_min = 5.0\n";
    let tag = "declared-d12";
    let words = both_says(tag, "flip", &[(ON, &bars[..])], tables);
    assert_eq!(fills("sim", tag, ON), [(1, 1, 0.1, 100.0)], "the entry alone");
    assert_eq!(verdict(&words), agree());
}

/// **I2, the gate's context** (`[risk] leverage_max = 1`): a buy limit worth 54 000 rests while a market buy worth
/// 60 000 is placed against an equity of 100 000. Both engines count the resting order and refuse the market buy, by
/// the one refusal id (the drops are compared, refusal by refusal). Closed for a resting order in the gate; the price
/// board, the mark floor and foreign venues the row also names are the live core's, which no bar replay reaches.
#[test]
fn i2_a_resting_order_counts_in_the_gate_on_both_engines() {
    let tag = "declared-i2";
    let tables = "[risk]\nleverage_max = 1.0\n";
    let words = both_says(tag, "gate", &[(ON, &[FLAT, STILL, STILL, FLAT][..])], tables);
    assert!(
        fills("sim", tag, ON).is_empty(),
        "the limit rests unfilled, the market buy is refused"
    );
    assert_eq!(verdict(&words), agree());
}

/// **N1, cancel all**: one strategy over two symbols rests a buy limit at 95 on each, then calls its engine's
/// cancel-all; the next bar of each falls through 95. The simulator's `cancel_all` pulls its own symbol's orders
/// alone, so its ETHUSDT limit fills; the core's `mass_cancel` pulls every order of the mount.
#[test]
fn n1_cancel_all_pulls_one_symbol_on_the_simulator_and_every_symbol_on_the_core() {
    let bars = [FLAT, STILL, (100.0, 100.5, 94.0, 95.0, 10.0)];
    let tag = "declared-n1";
    let words = both_says(tag, "cancel", &[(ON, &bars[..]), (ETH, &bars[..])], "");
    assert_eq!(fills("sim", tag, ETH), [(2, 1, 1.0, 95.0)], "the simulator's ETHUSDT limit fills");
    assert!(fills("core", tag, ETH).is_empty(), "the core pulled it");
    let first = differ(
        EventsCompared::FillTimestamp,
        0,
        entry(ETH, 2),
        number((START + 2 * HOUR) as f64),
        NoteBacktestEventsValue::Lacking,
    );
    assert_eq!(verdict(&words), first);
}

/// **Pilot C1, an exit a few ulp off on the simulator**: five entries, then their five reduce-only exits on one bar,
/// where the float position, less the first four exits, falls 13 ulp short of the fifth. Both engines cap the fifth
/// exit to that same remainder, so `both` agrees in this shape. The pilot's gap stays open and declared (the core
/// right): on the CI box's history it still prints `fill_size #115` (the table in `both.rs`), and no small case here
/// reproduces it.
#[test]
fn pilot_c1_five_exits_of_five_entries() {
    let bars = [FLAT, STILL, STILL, STILL, STILL, STILL, STILL, FLAT];
    let tag = "declared-c1";
    let words = both_says(tag, "dust", &[(ON, &bars[..])], "");
    let last = |engine| fills(engine, tag, ON).last().map(|f| f.2);
    assert!(last("sim").is_some_and(|size| size < DUST[4]), "the simulator caps the fifth exit");
    assert_eq!(last("core"), last("sim"), "the core caps it the same");
    assert_eq!(verdict(&words), agree());
}

/// The strategy file's rule over [`lcg_bars`] on both engines, its params charging `slippage`: every mount hears the
/// same and `both` agrees.
fn assert_both_agree_charging(tag: &str, slippage: &str) {
    let (symbols, n) = (["BTCUSDT"], 2_000);
    let size = "size = { order_units = 1.0 }";
    let run = |word, tag: &str| {
        let text = probe_text(word, &symbols, n, tag, "cross", "")
            .replace(size, &format!("{size}\nslippage = {slippage}"));
        run_backtest(&probe_profile(&text), hourly_store(&symbols, n))
    };
    assert_both_runs_agree(tag, &symbols, false, "cross", run);
}

/// **F2, the impact window** on bars: a strategy stating the `market_impact` slippage over a window of 3 (the model
/// only a strategy file's `vike_model::Strategy::stated_slippage` reaches): each fill is moved off its bar's open by
/// the same amount on both engines. Closed on bars; the quote clock's window is a tick replay's (refused on the core by
/// its door) and the coin's volume a coin-margined symbol's (refused by its key).
#[test]
fn f2_the_impact_window_on_bars_is_one_on_both_engines() {
    let bars = [
        (100.0, 101.0, 99.0, 100.5, 50.0),
        (100.5, 102.0, 100.0, 101.5, 80.0),
        (101.5, 102.0, 100.5, 101.0, 40.0),
        (101.0, 101.5, 99.5, 100.0, 60.0),
        (100.0, 100.8, 99.2, 100.4, 70.0),
        (100.4, 101.6, 100.0, 101.2, 90.0),
        (101.2, 101.4, 99.8, 100.2, 30.0),
        (100.2, 100.6, 99.6, 100.0, 50.0),
    ];
    let tag = "declared-f2";
    let words = both_says(tag, "impact,impact = 3", &[(ON, &bars[..])], "");
    let (sim, core) = (fills("sim", tag, ON), fills("core", tag, ON));
    assert_eq!(sim.len(), 2, "in and out");
    assert!(sim.iter().zip([100.4, 100.2]).all(|(f, open)| f.3 != open), "impact moved each fill");
    assert_eq!(sim, core);
    assert_eq!(verdict(&words), agree());
}

/// **F3, the slippage setting's source** (deliberate, the owner's ruling of 2026-11-18): a backtest charges the
/// strategy's or profile's `costs.slippage` on both engines, so `both` agrees; the difference is live paper's (the
/// run part's table), which no backtest reads.
#[test]
fn f3_a_backtests_slippage_is_its_strategys_on_both_engines() {
    assert_both_agree_charging("declared-f3", "{ percent = 0.1 }");
}

/// **E1, a fill's hook order meets the book from the next bar on the core** (the paper book's declared residual E1,
/// `in_bar`'s `the_trail_from_a_fill_waits_for_its_activation_on_the_core` holds its fills): under `path_walk` and
/// `trail_from_fill`, a trailing exit (trail 2, activation 101) placed on its entry's fill at 100. The simulator hands
/// the hook its fill inside the entry's bar and walks on to 104, so its exit activates and fills at 102 in that bar;
/// the core's first meets the next bar, which never reaches 101.
#[test]
fn e1_a_fill_hooks_exit_fills_inside_the_entrys_bar_on_the_simulator_alone() {
    let bars = [FLAT, (100.0, 104.0, 99.0, 102.0, 10.0), (100.6, 100.8, 97.0, 98.0, 10.0)];
    let tables = "[exchange.in_bar]\npath_walk = true\ntrail_from_fill = true\n";
    let tag = "declared-e1";
    let words = both_says(tag, "trail-fill", &[(ON, &bars[..])], tables);
    assert_eq!(fills("core", tag, ON), [(1, 1, 1.0, 100.0)], "the core's entry alone");
    let first = differ(
        EventsCompared::FillTimestamp,
        1,
        entry(ON, 1),
        number((START + HOUR) as f64),
        NoteBacktestEventsValue::Lacking,
    );
    assert_eq!(verdict(&words), first);
}
