//! The order language across the boundary (`ABI_VERSION` 5): the `tactics_cross` fixture, compiled
//! in as a `#[path]` module of this binary (its `events::<OrderBrokerSimulator>` called directly) and built as a
//! strategy file from the same bytes, run on the bar lane
//! over a tick grid under two sets of in-bar rules, and compared bit for bit: the result, the trades,
//! the metrics, the orders left working, and every fill and order end the engine delivered, with its
//! order's id (`ABI_VERSION` 18; its tag before). The same artifact then
//! runs a TWO-symbol rule (`ABI_VERSION` 8, `pair_diffs`): a hedge on a second symbol through
//! `Tactics::on`, compared the same way over a two-symbol run.
//!
//! ⚠ **Two rule sets, because the seam answers differently under each.** With the simulator's
//! defaults a reduce-only order is refused while flat (the live meaning), so an exit issued with its
//! entry goes as one order list (`OrderBroker::place_group`); with the reference rules it rests at
//! once (`OrderBroker::rests_reduce_only_while_flat` answers `true`), a close at this bar's close and
//! the fills-a-day close take the simulator's own fills. Both runs reuse the ONE artifact, built
//! inside the headline test (trap 5), never in a `#[test]` of their own.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use vike_marketdata::Bar;
use vike_model::InBarRules;
use vike_model::params::Params;
use vike_model::{Fill, OrderEvent, OrderEventKind, OrderStrategyId, RiskLimits, Strategy};
use vike_rust_strategy::host::StrategyFileHost;
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};
use vike_tactics::RuleRun;

use super::diffs::{metric_diffs, pending_diffs, result_shape_diffs, trade_diffs};
use super::drive::{Run, build_through_the_production_builder, load_or_panic};
use super::series::{engine_params, inputs_of, pair_universe, universe, walk};
use super::{
    OTHER_SYMBOL, SYMBOL, TACTICS_NO_INPUT_PARAMS, TACTICS_NO_LEDGER_PARAMS,
    TACTICS_PAIR_PARAMS_TOML, TACTICS_PARAMS_TOML, TACTICS_SOURCE, tactics_cross,
};

/// The tick the engine's grid states, so `OrderBroker::instrument_grid` answers and the rule snaps every
/// level to it: a strategy file that read no grid would send other prices.
const TICK: f64 = 0.05;

/// The two in-bar rule sets the rule runs under, named.
fn rule_sets() -> [(&'static str, InBarRules); 2] {
    let reference = InBarRules {
        path_walk: true,
        fill_at_close: true,
        price_order: true,
        ties_in_placement_order: false,
        queue_order: true,
        committed_stops: true,
        trail_from_fill: true,
        reduce_only_at_fill: true,
    };
    [("defaults", InBarRules::default()), ("reference", reference)]
}

/// The rule's NAME of an order, by its id (`ABI_VERSION` 18): what the vacuity floor counts the fixture's paths by,
/// since a fill and an order end name their order by id alone (decision 0313). Only the COMPILED half answers,
/// through the concrete `RuleRun` it holds (`vike_tactics::RuleRun::order_name`); a strategy file's run is compared
/// with the compiled one line for line by id, so the paths the compiled run took are the file's, and its host
/// answers none.
trait OrderNames {
    fn order_name(&self, id: OrderStrategyId) -> Option<String>;
}

impl<R: vike_tactics::Rule> OrderNames for RuleRun<R> {
    fn order_name(&self, id: OrderStrategyId) -> Option<String> {
        RuleRun::order_name(self, id)
    }
}

impl OrderNames for Box<dyn Strategy<OrderBrokerSimulator>> {
    fn order_name(&self, _id: OrderStrategyId) -> Option<String> {
        None
    }
}

/// What the compiled half's rule names each delivered fill's and order end's order ([`OrderNames`]), read BEFORE the
/// hook reaches the rule; `""` for an order it names nothing. Kept apart from the compared log, which the file's run
/// must match line for line and whose host names nothing.
#[derive(Default)]
struct Named {
    fills: Vec<String>,
    ends: Vec<(String, OrderEventKind)>,
}

impl Named {
    /// How many delivered fills the rule names `name`.
    fn fills_of(&self, name: &str) -> usize {
        self.fills.iter().filter(|n| *n == name).count()
    }
}

/// Records every fill and every order end the engine delivers, in order, then forwards each hook
/// the bar lane emits unchanged, so the run it describes is the run compared.
struct OrderSpy<S> {
    inner: S,
    log: Rc<RefCell<Vec<String>>>,
    named: Rc<RefCell<Named>>,
}

impl<S: OrderNames> OrderSpy<S> {
    /// The rule's name of the order `id` names, `""` for none.
    fn name_of(&self, id: Option<OrderStrategyId>) -> String {
        id.and_then(|id| self.inner.order_name(id)).unwrap_or_default()
    }
}

impl<S: Strategy<OrderBrokerSimulator> + OrderNames> Strategy<OrderBrokerSimulator>
    for OrderSpy<S>
{
    fn warmup(&self) -> usize {
        self.inner.warmup()
    }
    // The engine matches the declared inputs to its series by place, so the spy declares the rule's own.
    fn inputs(&self) -> Vec<String> {
        self.inner.inputs()
    }
    fn on_start(&mut self, b: &mut OrderBrokerSimulator) {
        self.inner.on_start(b);
    }
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        self.inner.on_bar(b, bar);
    }
    // A fill and an order end name their order by its id (`ABI_VERSION` 18): the ids a strategy file read back from
    // its placing verbs, which must be the compiled-in run's, in its order.
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, f: &Fill) {
        let (id, rebalance) = (f.order_strategy_id, f.rebalance_strategy_id);
        let line = format!(
            "{} fill {id:?} {rebalance:?} {} {} {:?} @ {:?}",
            f.timestamp, f.symbol, f.side, f.size, f.price
        );
        self.log.borrow_mut().push(line);
        let name = self.name_of(id);
        self.named.borrow_mut().fills.push(name);
        self.inner.on_fill(b, f);
    }
    fn hears_order_events(&self) -> bool {
        self.inner.hears_order_events()
    }
    fn on_order_event(&mut self, b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        let (id, rebalance) = (event.order_strategy_id, event.rebalance_strategy_id);
        self.log.borrow_mut().push(format!("end {id:?} {rebalance:?} {:?}", event.kind));
        let name = self.name_of(id);
        self.named.borrow_mut().ends.push((name, event.kind));
        self.inner.on_order_event(b, event);
    }
    fn on_stop(&mut self, b: &mut OrderBrokerSimulator) {
        self.inner.on_stop(b);
    }
}

/// One run of `strategy` under `rules` over `universe`, the log of what it was delivered, and what its rule named
/// each delivered order ([`Named`]; the compiled half alone). The run loads the inputs the strategy declares, and the
/// spy declares them too, so each read by place finds its series.
fn drive<S: Strategy<OrderBrokerSimulator> + OrderNames>(
    strategy: S,
    rules: InBarRules,
    universe: Vec<(String, Vec<Bar>)>,
) -> (Run, Vec<String>, Named) {
    let inputs = inputs_of(&strategy.inputs(), false);
    let (log, named) = (Rc::default(), Rc::default());
    let spy = OrderSpy { inner: strategy, log: Rc::clone(&log), named: Rc::clone(&named) };
    let grid = RiskLimits { tick_size: Some(TICK), ..RiskLimits::new() };
    let params =
        StrategyEngineConfig { risk_limits: Some(grid), in_bar: rules, inputs, ..engine_params() };
    let mut engine = StrategyEngine::new(universe, spy, params);
    let result = engine.run();
    let pending = engine.core.symbol.iter().flat_map(|s| s.pending.clone()).collect();
    (Run { result, pending }, log.take(), named.take())
}

/// The compiled-in half: the run the fixture's own `events` boxes (`tactics_cross::cross_run`), held as its concrete
/// `RuleRun` so the spy can read the rule's name of each order. The strategy file runs the same value through `events`.
fn compiled_strategy(params_toml: &str) -> RuleRun<tactics_cross::Cross> {
    let params: Params = toml::from_str(params_toml).expect("valid TOML");
    tactics_cross::cross_run(&params)
}

fn compiled(params_toml: &str, rules: InBarRules) -> (Run, Vec<String>, Named) {
    drive(compiled_strategy(params_toml), rules, universe())
}

fn strategy_file(so: &Path, params_toml: &str) -> Box<dyn Strategy<OrderBrokerSimulator>> {
    Box::new(StrategyFileHost::new(load_or_panic(so).vtable, params_toml, "{}"))
}

fn loaded(so: &Path, rules: InBarRules) -> (Run, Vec<String>) {
    let (run, log, _) = drive(strategy_file(so, TACTICS_PARAMS_TOML), rules, universe());
    (run, log)
}

/// The rule's names of the orders whose FILLS the compiled run must hold: the entries both ways, the exits of
/// both, the trail of the short side and the close of it. A run missing one did not take that path, so the
/// comparison would agree about it for nothing. Named by `RuleRun::order_name` ([`Named`]) since `ABI_VERSION` 18,
/// when a fill stopped carrying its order's tag.
const MUST_FILL: [&str; 6] =
    ["long", "short", "long guard", "short guard", "short trail", "drop short"];

/// How many DISTINCT orders the compiled run must have filled on each side: the entries and the exits of both
/// ways, at least two of them on each side. Counted by id, beside [`MUST_FILL`]'s names.
const FILLED_ORDERS_A_SIDE: usize = 2;

/// How many fills in `log` name `needle` (a symbol between spaces, or an id's `Some(..)`).
fn fills(log: &[String], needle: &str) -> usize {
    log.iter().filter(|l| l.contains(" fill ") && l.contains(needle)).count()
}

/// The distinct orders the fills in `log` on `side` (`1` buy, `-1` sell) name.
fn filled_orders(log: &[String], side: i32) -> usize {
    let side = format!(" {side} ");
    let ids: std::collections::BTreeSet<&str> = log
        .iter()
        .filter(|l| l.contains(" fill ") && l.contains(&side))
        .filter_map(|l| l.split(" fill ").nth(1)?.split(' ').next())
        .collect();
    ids.len()
}

/// Refuses a compiled run that took too few of the paths this fixture exists for. A floor, set
/// below what the run measures.
fn assert_not_vacuous(label: &str, run: &Run, log: &[String], named: &Named) {
    let r = &run.result;
    assert!(r.n_trades >= 8, "[{label}] the rule must trade repeatedly, got {}", r.n_trades);
    assert!(
        r.trades.iter().any(|t| t.is_long) && r.trades.iter().any(|t| !t.is_long),
        "[{label}] the rule must trade both ways"
    );
    assert!(
        !log.iter().any(|l| l.contains(" fill None ")),
        "[{label}] every fill of the rule's own orders names its order's id:\n{log:#?}"
    );
    for side in [1, -1] {
        let filled = filled_orders(log, side);
        assert!(
            filled >= FILLED_ORDERS_A_SIDE,
            "[{label}] only {filled} distinct orders filled on side {side}:\n{log:#?}"
        );
    }
    assert!(
        log.iter().any(|l| l.starts_with("end Some(") && l.contains("Canceled")),
        "[{label}] no order of the rule was cancelled, so `OrderBroker::cancel` crossed for nothing"
    );
    for name in MUST_FILL {
        assert!(
            named.fills_of(name) > 0,
            "[{label}] no fill of a {name:?} order (the rule's names of the filled orders: {:?}):\n{log:#?}",
            named.fills
        );
    }
    assert!(
        named
            .ends
            .iter()
            .any(|(name, kind)| name == "dip" && matches!(kind, OrderEventKind::Canceled { .. })),
        "[{label}] no free order was cancelled, so `OrderBroker::cancel` crossed for nothing: {:?}",
        named.ends
    );
}

/// Every difference between a compiled run and a strategy file's run of the same rule.
fn run_diffs(c: &Run, c_log: &[String], p: &Run, p_log: &[String]) -> Vec<String> {
    let mut d = result_shape_diffs(&c.result, &p.result);
    d.extend(trade_diffs(&c.result.trades, &p.result.trades));
    d.extend(metric_diffs(&c.result, &p.result));
    d.extend(pending_diffs(&c.pending, &p.pending));
    if c_log != p_log {
        let at = c_log.iter().zip(p_log).position(|(a, b)| a != b).unwrap_or(c_log.len());
        d.push(format!(
            "the delivered fills and order ends differ ({} vs {} lines), first at line {at}: \
             compiled {:?} vs strategy file {:?}",
            c_log.len(),
            p_log.len(),
            c_log.get(at),
            p_log.get(at)
        ));
    }
    d
}

/// Builds the fixture (once), runs both halves under both rule sets, prints what the compiled run
/// took, and returns every difference, labelled. CALLED from the headline test.
pub(super) fn tactics_diffs() -> Vec<String> {
    let so = build_through_the_production_builder(TACTICS_SOURCE, "tactics_cross");
    // Every set's figures are printed before any is judged, so one red run reports them all.
    let runs =
        rule_sets().map(|(label, rules)| (label, rules, compiled(TACTICS_PARAMS_TOML, rules)));
    for (label, _, (c, c_log, named)) in &runs {
        let counts: Vec<String> = ["cap close", "long touch", "dip"]
            .iter()
            .chain(MUST_FILL.iter())
            .map(|name| format!("{name:?} {}", named.fills_of(name)))
            .collect();
        let cancels = c_log.iter().filter(|l| l.contains("Canceled")).count();
        println!(
            "MEASURED tactics [{label}]: {} closed trades, {} log lines, {cancels} cancelled, \
             distinct orders filled: {} buying, {} selling, fills by the rule's name: {}",
            c.result.n_trades,
            c_log.len(),
            filled_orders(c_log, 1),
            filled_orders(c_log, -1),
            counts.join(", ")
        );
    }
    let mut diffs = Vec::new();
    for (label, rules, (c, c_log, named)) in runs {
        assert_not_vacuous(label, &c, &c_log, &named);
        let (p, p_log) = loaded(&so, rules);
        let d = run_diffs(&c, &c_log, &p, &p_log);
        diffs.extend(d.into_iter().map(|x| format!("[tactics, {label}] {x}")));
    }
    diffs.extend(pair_diffs(&so));
    diffs
}

/// The two-symbol row (`ABI_VERSION` 8): the same artifact under [`TACTICS_PAIR_PARAMS_TOML`], a
/// rule that hedges on a second symbol (`Tactics::on`), run over both symbols under both rule sets
/// and compared as above, and the symbols it declares (`Strategy::symbols`, `vike_tactics::RuleRun`'s
/// own answer) compared too. Before 8 a strategy file's order on another symbol was refused in the
/// guest; now it reaches the simulator as the compiled-in one's does, so the hedge's fills must be
/// in both logs, bit for bit.
fn pair_diffs(so: &Path) -> Vec<String> {
    let mut diffs = Vec::new();
    let (c_symbols, p_symbols) = (
        Strategy::<OrderBrokerSimulator>::symbols(&compiled_strategy(TACTICS_PAIR_PARAMS_TOML)),
        strategy_file(so, TACTICS_PAIR_PARAMS_TOML).symbols(),
    );
    assert_eq!(c_symbols, [OTHER_SYMBOL], "the compiled rule declares the second symbol");
    if c_symbols != p_symbols {
        diffs.push(format!(
            "[tactics pair] the declared symbols differ: compiled {c_symbols:?} vs strategy file \
             {p_symbols:?}"
        ));
    }
    for (label, rules) in rule_sets() {
        let compiled = compiled_strategy(TACTICS_PAIR_PARAMS_TOML);
        let (c, c_log, named) = drive(compiled, rules, pair_universe());
        let hedges = fills(&c_log, &format!(" {OTHER_SYMBOL} "));
        println!(
            "MEASURED tactics pair [{label}]: {} closed trades, {} log lines, {hedges} hedge fills, \
             {} named \"hedge\"",
            c.result.n_trades,
            c_log.len(),
            named.fills_of("hedge")
        );
        assert!(
            hedges > 0 && fills(&c_log, &format!(" {SYMBOL} ")) > 0,
            "[pair, {label}] the rule must fill on both symbols, or this row compares nothing \
             across the symbol slot:\n{c_log:#?}"
        );
        assert!(
            named.fills_of("hedge") > 0 && named.fills_of("long") > 0,
            "[pair, {label}] the hedge and the long entry must both fill (the rule's names of the filled \
             orders: {:?})",
            named.fills
        );
        let p = strategy_file(so, TACTICS_PAIR_PARAMS_TOML);
        let (p, p_log, _) = drive(p, rules, pair_universe());
        let d = run_diffs(&c, &c_log, &p, &p_log);
        diffs.extend(d.into_iter().map(|x| format!("[tactics pair, {label}] {x}")));
    }
    diffs
}

/// The rule's `ABI_VERSION` 6 reads decide what it trades, under both rule sets: the input it
/// declares (`Tactics::input`) and the closed net (`Tactics::closed_net`), each turned off alone,
/// change its trades. Otherwise the strategy file half reproducing them would prove nothing about the
/// `inputs` export or the two reads. The compiled half alone: no cargo, so a `#[test]` of its own.
#[test]
fn the_rules_input_and_closed_net_change_what_it_trades() {
    for (off, key) in
        [(TACTICS_NO_INPUT_PARAMS, "input"), (TACTICS_NO_LEDGER_PARAMS, "ledger_gain")]
    {
        for (label, rules) in rule_sets() {
            let (on, ..) = compiled(TACTICS_PARAMS_TOML, rules);
            let (without, ..) = compiled(off, rules);
            assert!(
                !trade_diffs(&on.result.trades, &without.result.trades).is_empty(),
                "[{label}] turning `{key}` OFF changed nothing the rule traded, so that read decides \
                 nothing in this fixture and the comparison would agree about it for nothing"
            );
        }
    }
}

/// **What a strategy file's history reads cost over a long run** (the the CI box reference length, 263,521
/// one-minute bars): this fixture, whose rule reads its bars, its input and its closed net every bar as a
/// shipped rule file does, loaded from its built artifact and run once on the bar lane in THIS process.
/// Prints the run's wall time, this thread's minor faults (fresh 4 KiB pages, `/proc/thread-self/stat`) and
/// the most the anonymous resident set grew (`RssAnon`, sampled every millisecond), with a digest of the
/// trades and the curve, so one run on two builds of the file boundary is held to identical results.
#[test]
#[ignore = "a measurement: cargo test -p vike-rust-strategy --test integration -- --ignored --nocapture --exact equivalence::tactics::measure_a_long_run_through_the_file"]
fn measure_a_long_run_through_the_file() {
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::sync::atomic::{AtomicBool, Ordering};
    fn proc_number(path: &str, pick: impl Fn(&str) -> Option<u64>) -> u64 {
        std::fs::read_to_string(path).ok().as_deref().and_then(pick).unwrap_or(0)
    }
    // Field 10 of a stat line, read after the LAST `)`: the comm may hold one.
    let minor_faults = || {
        proc_number("/proc/thread-self/stat", |s| {
            s[s.rfind(')')? + 1..].split_whitespace().nth(7)?.parse().ok()
        })
    };
    let anon_kib = || {
        proc_number("/proc/self/status", |s| {
            s.lines().find(|l| l.starts_with("RssAnon:"))?.split_whitespace().nth(1)?.parse().ok()
        })
    };
    let so = build_through_the_production_builder(TACTICS_SOURCE, "tactics_cross");
    let strategy = strategy_file(&so, TACTICS_PARAMS_TOML);
    let bars = walk(263_521, 0x5EED_FACE_C0DE_1234, 100.0);
    let (base, faults, done) = (anon_kib(), minor_faults(), AtomicBool::new(false));
    let started = std::time::Instant::now();
    let ((run, log, _), peak) = std::thread::scope(|scope| {
        let sampler = scope.spawn(|| {
            let mut peak = 0;
            while !done.load(Ordering::Relaxed) {
                peak = peak.max(anon_kib());
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            peak
        });
        let ran = drive(strategy, InBarRules::default(), vec![(SYMBOL.to_string(), bars)]);
        done.store(true, Ordering::Relaxed);
        (ran, sampler.join().expect("the sampler"))
    });
    let (took, faults) = (started.elapsed(), minor_faults() - faults);
    let mut digest = DefaultHasher::new();
    format!("{:?}", run.result.trades).hash(&mut digest);
    log.hash(&mut digest);
    run.result.equity_curve.iter().for_each(|v| v.to_bits().hash(&mut digest));
    println!(
        "MEASURED a strategy file over 263521 bars: {took:?}, {faults} minor faults ({:.1} MB of \
         fresh pages), heap grew {:.1} MB at most\nresult: {} trades, {} fills and ends, final \
         equity {:?}, digest {:016x}",
        faults as f64 * 4.0 / 1024.0,
        peak.saturating_sub(base) as f64 / 1024.0,
        run.result.trades.len(),
        log.len(),
        run.result.final_equity,
        digest.finish(),
    );
    assert!(run.result.trades.len() > 100, "the rule trades all along the walk");
}
