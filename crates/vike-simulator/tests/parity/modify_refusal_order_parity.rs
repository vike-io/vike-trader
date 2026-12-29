//! **A modify refused for two reasons at once is heard with the SAME reason in the backtest and on the live core**: the
//! simulator's refusals meet a modify in the core's order (`OrderBrokerSimulator`'s `modify_now`, its doc lists
//! the places; the core's are `drain_buffered_general`'s modifications' loop, `apply_intent_routed`'s `Modify` arm
//! and `Engine::modify_at`, whose `gate_modify` asks the spot cash and then `RiskGate::check_modify`, the trading
//! status first of its checks).
//!
//! One portable script rests a buy limit far below the market at its first bar and, at bar [`AT`], asks one modify of
//! it, while the account is `Halted` (the simulator's schedule; the core's `Command::SetTradingState`) under
//! `keep_running`, so the halt cancels nothing and the order still rests. Three modifies:
//!
//! - **a trigger on the limit while `Halted`**: the engine's price rule refuses it (a trigger on an order with none to
//!   move) AND the status refuses the order as modified (a resting buy opens risk). The engine's rule answers first,
//!   `ModifyRejected` with its own error, on both engines;
//! - **a new price on the limit while `Halted`**: only the status refuses it, `ModifyDenied` in its denial, on both;
//! - **a trigger on the limit while `Active`**: only the price rule refuses it, the same `ModifyRejected` as the first;
//! - **an id naming no order**: `NoSuchOrder` on both engines, `Active` or `Halted` (the core asks its table before
//!   the status), and while the mount's loss budget has LATCHED it (the core asks its table before the latch too, which
//!   is why the simulator, whose latch cancels the mount's orders at once, keeps the keys it cancelled and asks the
//!   latch only of those: `OrderBrokerSimulator::modify_now`'s doc);
//! - **a modify from an `on_stop`** (the run's end, or a mount the not-active policy stopped), whatever the mount hears,
//!   and **a latched mount among siblings**: each is read where nothing has to be heard (`Run`'s third part), see
//!   their tests.

use std::sync::{Arc, Mutex};

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, Mount};
use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_execution::{Account, BalanceMode, Command, Engine, Ingest};
use vike_marketdata::Bar;
use vike_model::SymbolId;
use vike_model::{
    MountBudget, MountLossAction, NotActivePolicy, OrderBroker, OrderEvent, OrderEventKind,
    OrderPlacement, OrderRelease, OrderStrategyId, RefusalOrderDenial, RiskLimits, Strategy,
    TradingState, TradingStatus, TradingStatusCause, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{
    OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, StrategyEngineMount,
};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
/// `vike_simulator::test_support::gen_bars` steps a minute.
const INTERVAL: &str = "1m";
const MINUTE: i64 = 60_000;
const BARS: usize = 10;
/// The bar at whose open the halt lands and whose hook asks the modify (the latch, when there is one, is long past).
const AT: usize = 6;
/// An id the strategy never minted.
const NEVER_MINTED: u64 = 99;
/// The loss the latching mount's budget allows; its long position of 100 loses 500 by the third bar's close.
const MAX_LOSS: f64 = 100.0;
/// The id the order held for its release would carry were it placed through the seam: the limit is 1, the long 2.
const HELD_WOULD_BE: u64 = 3;
/// The one mount of the live core, named so that its not-active policy can be stated (`mount_not_active_policies`).
const MOUNT: &str = "modifyparity";

/// What the modify asks of the resting limit.
#[derive(Debug, Clone, Copy)]
enum Asked {
    /// A trigger price: a limit has none to move, so the engine's price rule refuses it.
    Trigger,
    /// A lower limit price: nothing but the status refuses it.
    Price,
    /// A lower limit price of an id the strategy never minted: no order, whatever the status and the latch say.
    Unknown,
    /// A lower limit price, asked from the hook that hears the mount's budget latch, where the order the latch
    /// cancelled is still held (its `Canceled` is not delivered yet): the latch refuses it.
    PriceAtLatch,
    /// The same, asked from `on_bar` of the bar the latch was heard on: live's core delivers the `Canceled` after that
    /// hook, so the order is still held and the latch refuses it.
    PriceAtLatchBar,
    /// The same, asked from `on_bar` of the bar after the latch's: the `Canceled` was delivered, `NoSuchOrder`.
    PriceBarAfterLatch,
    /// The same, asked from the hook of the order's own `Canceled`: live retires the id as it delivers the end, before
    /// that hook, so `NoSuchOrder`.
    PriceOnCanceled,
    /// A market order of one sent the bar before the breach, filled in the bar the budget latched; asked a new price from
    /// the latch's tell. The fill completed it: `NoSuchOrder`.
    FilledInLatchBar,
    /// The run also holds an order for its release (an inherent verb of each engine's broker, [`Hold`]); from the latch's
    /// tell, a new price of the id it WOULD carry were it placed through the seam: the verb mints no id on either engine,
    /// so no id names it, whatever the latch did to it: `NoSuchOrder`.
    PriceOfHeld,
    /// A lower limit price asked from the mount's `on_stop`, once the latch cancelled the order and the step's `on_bar`
    /// ran: the policy-stop's (the mount is stopped as it asks) or the end of the run's (the latch fell on the last bar).
    /// The run also records the `on_stop` itself.
    PriceOnStop,
    /// A mount BESIDE the latched one, which never latches: at bar [`AT`] it asks a new price of its own limit (its id is
    /// the latched mount's too: each mount counts its own; no refusal is heard of it), the bar after it asks one of an
    /// id it never minted ([`NEVER_MINTED`]: `NoSuchOrder`), and it records the end of its market order (`Filled`).
    Sibling,
}

/// One refusal the strategy heard of its modify: the engine's `ModifyRejected` whole (its error is the comparison), or
/// the gate's `ModifyDenied` by its denial.
#[derive(Debug, Clone, PartialEq)]
enum Refused {
    Rejected(OrderEventKind),
    Denied(RefusalOrderDenial),
    /// Not a refusal: the strategy's `on_stop` ran ([`Asked::PriceOnStop`]'s run alone records it).
    Stopped,
    /// Not a refusal: the mount's budget latch told (the latching scenarios hear it before the modify, so that they
    /// cannot pass on a latch that never came).
    Latched,
    /// Not a refusal: an order event naming no order the strategy placed, the end of the order it held
    /// ([`Asked::PriceOfHeld`]'s run alone records them), or the end of a sibling's market order
    /// ([`Asked::Sibling`]'s run alone records it).
    Ended(OrderEventKind),
}

type Heard = Vec<(Option<OrderStrategyId>, Refused)>;

/// What a run heard; how many orders it still HELD for their release when it ended; and how its engine ANSWERED the
/// modifies it was asked, the catalog words of the refusals, read where no strategy has to hear them (the simulator's
/// unheard answers of its broker, the live core's denial log) so that a mount that hears nothing, or a modify asked from
/// the hook that ends the run, is read as any other.
type Run = (Heard, usize, Vec<String>);

/// A refusal in the catalog word both engines answer by ([`Run`]'s third part).
fn word(denial: RefusalOrderDenial) -> String {
    denial.id().word().to_string()
}

/// How a run differs from the plain one: the mount's not-active policy, and whether it declared it hears no order event.
#[derive(Debug, Clone, Copy)]
struct How {
    policy: NotActivePolicy,
    deaf: bool,
}

impl Default for How {
    fn default() -> Self {
        How { policy: NotActivePolicy::KeepRunning, deaf: false }
    }
}

/// What the two brokers share outside the order seam: holding an order for its release, a time the run never reaches. The
/// seam takes no release (`RefusalBacktestOrder::SeamTakesNoRelease`), so the order is an inherent verb's on each broker,
/// and an inherent verb mints no id.
trait Hold {
    fn hold(&mut self);
}

/// Far past the last bar.
const RELEASE: OrderRelease = OrderRelease { at: MINUTE * 1_000, price: None };

impl Hold for OrderBrokerSimulator {
    fn hold(&mut self) {
        self.submit_market_at(SYMBOL, 1, 1.0, RELEASE);
    }
}

impl Hold for vike_core::LiveBroker<'_> {
    fn hold(&mut self) {
        self.submit_market_at(SymbolId::OWN, 1, 1.0, RELEASE);
    }
}

/// PORTABLE: the backtest and the live core mount this very code.
struct Modifier {
    asked: Asked,
    /// Also buys 100 at the market on the first bar, so that a falling market loses past the mount's budget.
    long: bool,
    bars: usize,
    order: Option<OrderStrategyId>,
    /// The order of [`Asked::FilledInLatchBar`].
    late: Option<OrderStrategyId>,
    /// The bars since the latch was heard: `Some(0)` on the bar it was heard on.
    since_latch: Option<usize>,
    /// Whether it declares it hears order events (`Strategy::hears_order_events`).
    hears: bool,
    heard: Arc<Mutex<Heard>>,
}

impl Modifier {
    fn new(asked: Asked, long: bool, deaf: bool, heard: &Arc<Mutex<Heard>>) -> Self {
        Modifier {
            asked,
            long,
            bars: 0,
            order: None,
            late: None,
            since_latch: None,
            hears: !deaf,
            heard: Arc::clone(heard),
        }
    }
}

impl<B: OrderBroker + Hold> Strategy<B> for Modifier {
    fn hears_order_events(&self) -> bool {
        self.hears
    }
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        if self.bars == 0 {
            let price = bar.close * 0.5;
            let rests = OrderPlacement::Limit { price };
            self.order = Some(b.place(SymbolId::OWN, "rest", 1, 1.0, rests, false));
            if self.long {
                b.place(SymbolId::OWN, "long", 1, 100.0, OrderPlacement::Market, false);
            }
            if matches!(self.asked, Asked::PriceOfHeld) {
                b.hold();
            }
        } else if self.bars == 2 && matches!(self.asked, Asked::FilledInLatchBar) {
            let late = OrderPlacement::Market;
            self.late = Some(b.place(SymbolId::OWN, "late", 1, 1.0, late, false));
        } else if self.bars == AT
            && let Some(order) = self.order
        {
            match self.asked {
                Asked::Trigger => b.modify(order, None, None, Some(bar.close * 0.9)),
                Asked::Price | Asked::Sibling => b.modify(order, None, Some(bar.close * 0.4), None),
                Asked::Unknown => {
                    let never = OrderStrategyId::new(NEVER_MINTED).expect("a plain id");
                    b.modify(never, None, Some(bar.close * 0.4), None);
                }
                _ => {}
            }
        } else if self.bars == AT + 1 && matches!(self.asked, Asked::Sibling) {
            let never = OrderStrategyId::new(NEVER_MINTED).expect("a plain id");
            b.modify(never, None, Some(bar.close * 0.4), None);
        }
        if let (Some(order), Some(0), Asked::PriceAtLatchBar)
        | (Some(order), Some(1), Asked::PriceBarAfterLatch) =
            (self.order, self.since_latch, self.asked)
        {
            b.modify(order, None, Some(40.0), None);
        }
        self.since_latch = self.since_latch.map(|n| n + 1);
        self.bars += 1;
    }
    fn on_trading_status(&mut self, b: &mut B, status: &TradingStatus) {
        if status.cause() == Some(TradingStatusCause::MountBudgetLatch) {
            self.heard.lock().unwrap().push((None, Refused::Latched));
            self.since_latch = Some(0);
            let order = match self.asked {
                Asked::PriceAtLatch => self.order,
                Asked::FilledInLatchBar => self.late,
                Asked::PriceOfHeld => OrderStrategyId::new(HELD_WOULD_BE),
                _ => None,
            };
            if let Some(order) = order {
                b.modify(order, None, Some(40.0), None);
            }
        }
    }
    fn on_stop(&mut self, b: &mut B) {
        if matches!(self.asked, Asked::PriceOnStop) {
            self.heard.lock().unwrap().push((None, Refused::Stopped));
            if let Some(order) = self.order {
                b.modify(order, None, Some(40.0), None);
            }
        }
    }
    fn on_order_event(&mut self, b: &mut B, event: &OrderEvent) {
        if let (Asked::PriceOnCanceled, OrderEventKind::Canceled { .. }, Some(order)) =
            (self.asked, event.kind, self.order)
            && event.order_strategy_id == Some(order)
        {
            b.modify(order, None, Some(40.0), None);
        }
        let refused = match event.kind {
            OrderEventKind::ModifyRejected { .. } => Refused::Rejected(event.kind),
            OrderEventKind::ModifyDenied { denial, .. } => Refused::Denied(denial),
            OrderEventKind::Filled if matches!(self.asked, Asked::Sibling) => {
                Refused::Ended(event.kind)
            }
            _ if matches!(self.asked, Asked::PriceOfHeld)
                && event.order_strategy_id.is_none_or(|id| id.get() > 2) =>
            {
                Refused::Ended(event.kind)
            }
            _ => return,
        };
        self.heard.lock().unwrap().push((event.order_strategy_id, refused));
    }
}

/// The mount's loss budget when `latched`: it latches on its long position's loss and cancels the mount's orders.
fn budget() -> MountBudget {
    MountBudget {
        max_loss: Some(MAX_LOSS),
        max_notional: None,
        loss_action: MountLossAction::CancelOnly,
        max_leverage: None,
    }
}

/// A market that falls from 100 to 90 over the third and fourth bars, then rests: the long position of 100 the
/// latching scenario opens at the first bar loses 500 by the third bar's close.
fn falling() -> Vec<Bar> {
    let closes = [100.0, 100.0, 100.0, 95.0, 90.0, 90.0, 90.0, 90.0, 90.0, 90.0];
    let mut open = 100.0;
    let mut bars = Vec::with_capacity(BARS);
    for (k, &close) in closes.iter().enumerate() {
        let (high, low) = (f64::max(open, close), f64::min(open, close));
        let ts = MINUTE * (k as i64 + 1);
        bars.push(vike_simulator::test_support::bar(ts, open, high, low, close, 1_000.0));
        open = close;
    }
    bars
}

/// The same market, its fall one bar from the end: the budget latches on the LAST bar's step.
fn falling_late() -> Vec<Bar> {
    let closes = [100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 95.0, 95.0];
    let mut open = 100.0;
    let mut bars = Vec::with_capacity(BARS);
    for (k, &close) in closes.iter().enumerate() {
        let (high, low) = (f64::max(open, close), f64::min(open, close));
        let ts = MINUTE * (k as i64 + 1);
        bars.push(vike_simulator::test_support::bar(ts, open, high, low, close, 1_000.0));
        open = close;
    }
    bars
}

/// [`backtest_with`] of the plain run.
fn backtest(bars: &[Bar], asked: Asked, halted: bool, latched: bool) -> Run {
    backtest_with(bars, asked, halted, latched, How::default())
}

/// The simulator's bar run: `Halted` at bar [`AT`]'s open when `halted`, under `keep_running`; when `latched` a
/// one-mount portfolio run under [`budget`], which latches before bar [`AT`].
fn backtest_with(bars: &[Bar], asked: Asked, halted: bool, latched: bool, how: How) -> Run {
    let heard = Arc::default();
    let at = bars[AT].timestamp;
    let mut params = StrategyEngineConfig {
        cash: 100_000.0,
        not_active_policy: how.policy,
        ..StrategyEngineConfig::default()
    };
    if halted {
        let status =
            TradingStatus::new(None, TradingState::Halted, TradingStatusCause::Operator, at);
        params.trading_status = vec![status.expect("the operator's cause halts")];
    }
    let strategy = Modifier::new(asked, latched, how.deaf, &heard);
    let series = vec![(SYMBOL.to_string(), bars.to_vec())];
    let stopped = matches!(how.policy, NotActivePolicy::Stop);
    let (held, answered) = if latched {
        let symbols = vec![SYMBOL.to_string()];
        let mount =
            StrategyEngineMount { strategy: Box::new(strategy), symbols, budget: Some(budget()) };
        let mut engine = StrategyEngine::new_mounted(series, vec![mount], params);
        engine.run();
        left_by(&engine.core, stopped)
    } else {
        let mut engine = StrategyEngine::new(series, strategy, params);
        engine.run();
        left_by(&engine.core, stopped)
    };
    (heard.lock().unwrap().clone(), held, answered)
}

/// What the simulator's broker holds when a run ends: the orders still held for their release, and how it ANSWERED the
/// run's modifies where no strategy has to hear it: the refusals it filed that no hook was handed
/// (`vike_simulator::test_support::unheard_modify_denials`: a modify asked from the `on_stop` that ends the run, or from
/// a mount's own policy-stop at the last step, is answered after the last step that hands an end out). Steps that follow
/// a policy-stop (`policy_stopped`) hand its answer out and drop it, so there the latch's answer is its row in
/// `dropped`, which only the latch's refusal of a modify files in that run. `NoSuchOrder` is never read off an absence:
/// it is a filed answer or it is not there.
fn left_by(core: &OrderBrokerSimulator, policy_stopped: bool) -> (usize, Vec<String>) {
    let held = core.symbol.iter().map(|st| st.held.len()).sum();
    let mut answered: Vec<String> =
        vike_simulator::test_support::unheard_modify_denials(core).into_iter().map(word).collect();
    if policy_stopped && answered.is_empty() && !core.dropped.is_empty() {
        answered.push(word(RefusalOrderDenial::MountBudgetLatch));
    }
    (held, answered)
}

/// The live core over a paper book: each bar's close as its moment and a boundary after it; the operator's halt right
/// after the moment of the bar closing at bar [`AT`]'s open, when `halted`.
fn live(bars: &[Bar], asked: Asked, halted: bool, latched: bool) -> Run {
    live_with(bars, asked, halted, latched, How::default())
}

/// [`live`] with the mount's not-active policy and hearing as `how` has them; a run that asks from `on_stop` ends as the
/// simulator does (`CoreStepper::stop_mounts`: every mount its policy did not stop hears `on_stop`).
fn live_with(bars: &[Bar], asked: Asked, halted: bool, latched: bool, how: How) -> Run {
    let heard = Arc::default();
    let strategy = Modifier::new(asked, latched, how.deaf, &heard);
    let stop = matches!(asked, Asked::PriceOnStop);
    let (held, answered) = core_run(bars, vec![(MOUNT, strategy)], (halted, latched, stop), how);
    (heard.lock().unwrap().clone(), held, answered)
}

/// The live core over a paper book that mounts `mounts` (named, the first of them the one `budgeted` puts under
/// [`budget`]), `bars` stepped as [`live`] says; `stop` ends the run as the simulator does (`CoreStepper::stop_mounts`:
/// every mount its policy did not stop hears `on_stop`). The orders still held for their release at its teardown, and
/// how the core ANSWERED the modifies it was asked, read where no strategy has to hear it: the refusal ids of its denial
/// log (`crates/vike-core/src/runtime/journaling/denial_streaks.rs`'s `log_strategy_denial`: a drain refusal's WARN under the
/// target `vike_execution::risk`, in full for the first of a mount's refusals). It is the one record of a modify's
/// answer the core keeps outside what a mount hears: nothing is journaled
/// (`crates/vike-core/src/runtime/cold/broker_drain.rs`'s `deny_modify_by_id`) and the history core keeps no
/// ring of recent events (`crates/vike-core/src/runtime/cold/history.rs`'s `recent_events_cap`).
fn core_run(
    bars: &[Bar],
    mounts: Vec<(&str, Modifier)>,
    (halted, budgeted, stop): (bool, bool, bool),
    how: How,
) -> (usize, Vec<String>) {
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    );
    let budgets = [(vike_model::MountId::new(mounts[0].0), budget())];
    let policies =
        mounts.iter().map(|(name, _)| (vike_model::MountId::new(name), how.policy)).collect();
    let mut mounts = mounts.into_iter().map(|(name, strategy)| Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some(name.to_string()),
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(strategy).into(),
    });
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: mounts.next(),
        extra_mounts: mounts.collect(),
        mount_not_active_policies: policies,
        mount_budgets: if budgeted { budgets.into_iter().collect() } else { Default::default() },
        ..CoreConfig::default()
    };
    let (held, logged) = vike_log::capture::captured(|| {
        let mut core = CoreStepper::new(engine, Vec::new(), config, bars[0].timestamp);
        let key = vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL)
            .expect("roster words");
        let series = core.series(key, Arc::new(bars.to_vec()));
        for (k, bar) in bars.iter().enumerate() {
            core.at(bar.timestamp + MINUTE);
            core.moment(&[series]);
            if halted && k + 1 == AT {
                core.send(Ingest::Command(Command::SetTradingState(TradingState::Halted)));
            }
            core.boundary();
        }
        assert_eq!(core.fault(), None);
        if stop {
            core.stop_mounts();
            assert_eq!(core.fault(), None);
        }
        // the core's HELD list (`CoreSnapshot::held_exits`, the table `held_release.rs` keeps), read at its teardown
        core.finish().held_exits.len()
    });
    let drained = |e: &&vike_log::capture::CapturedEvent| {
        e.target == "vike_execution::risk" && e.message.starts_with("modify")
    };
    let answered = logged.iter().filter(drained).filter_map(|e| e.field("refusal_id"));
    (held, answered.map(str::to_string).collect())
}

/// What `want` is heard on both engines, and nothing else.
fn assert_both(asked: Asked, halted: bool, latched: bool, want: Refused) {
    let bars = if latched { falling() } else { vike_simulator::test_support::gen_bars(BARS, None) };
    let id = match asked {
        Asked::Unknown => NEVER_MINTED,
        // the limit is 1, the long 2, the order sent at bar 2 is 3
        Asked::FilledInLatchBar => HELD_WOULD_BE,
        _ => 1,
    };
    let mut want = vec![(Some(OrderStrategyId::new(id).expect("a plain id")), want)];
    if latched {
        want.insert(0, (None, Refused::Latched));
    }
    let (sim, core) =
        (backtest(&bars, asked, halted, latched).0, live(&bars, asked, halted, latched).0);
    // both heard lists in one failure: neither engine's answer hides the other's
    let (asked, want_is) = (format!("{asked:?}, halted {halted}, latched {latched}"), &want);
    assert!(
        sim == want && core == want,
        "{asked}: want {want_is:?}; the simulator heard {sim:?}; the live core heard {core:?}"
    );
}

/// The engine's price rule, as both engines tell it: `ModifyRejected` with the refusal's own error.
fn price_rule() -> Refused {
    let refusal = RefusalExecutionOrder::TriggerModifyNoTrigger { venue: VENUE };
    let error = vike_errors::NestedError::new(refusal.error_code());
    Refused::Rejected(OrderEventKind::ModifyRejected { error })
}

/// **A modify the price rule AND the trading status both refuse is heard `ModifyRejected` in the price rule's error,
/// on the simulator and on the live core alike** (the engine's rule answers before the gate's status), and each
/// refusal alone is what it was: the status's denial for a new price while `Halted`, the price rule's for a trigger
/// while `Active`.
#[test]
fn a_modify_refused_for_two_reasons_is_heard_with_the_same_one_on_both_engines() {
    assert_both(Asked::Trigger, true, false, price_rule());
    assert_both(Asked::Trigger, false, false, price_rule());
    // the status alone: the same denial on both engines (the test names no figure of it)
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let (sim, core) =
        (backtest(&bars, Asked::Price, true, false).0, live(&bars, Asked::Price, true, false).0);
    assert_eq!(sim, core, "the status alone: the same denial on both engines");
    assert!(
        matches!(sim.as_slice(), [(Some(_), Refused::Denied(_))]),
        "a halted account refuses the order as modified: {sim:?}"
    );
}

/// **An id naming no order is `NoSuchOrder` on both engines, whatever else would refuse the modify**: the core asks its
/// table before the latch and before the status, so a halted account, and a mount whose loss budget latched, hear it
/// too.
#[test]
fn a_modify_of_an_id_naming_no_order_is_heard_no_such_order_on_both_engines() {
    let no_such_order = Refused::Denied(RefusalOrderDenial::NoSuchOrder);
    assert_both(Asked::Unknown, false, false, no_such_order.clone());
    assert_both(Asked::Unknown, true, false, no_such_order.clone());
    assert_both(Asked::Unknown, false, true, no_such_order);
}

/// **A latched mount's modify of the order its latch cancelled is the latch's until the core delivers the order's
/// `Canceled`, and `NoSuchOrder`'s from then on, on both engines**: live's core retires an id as it delivers the end,
/// which on the bar lane is after the latching bar's own `on_bar`, so the latch answers from the tell and from that
/// `on_bar`, and `NoSuchOrder` from the next bar's.
#[test]
fn a_modify_of_an_order_the_latch_cancelled_is_the_latchs_through_the_latch_bar_on_both_engines() {
    let latch = Refused::Denied(RefusalOrderDenial::MountBudgetLatch);
    assert_both(Asked::PriceAtLatch, false, true, latch.clone());
    assert_both(Asked::PriceAtLatchBar, false, true, latch);
    let no_such_order = Refused::Denied(RefusalOrderDenial::NoSuchOrder);
    assert_both(Asked::PriceBarAfterLatch, false, true, no_such_order.clone());
    assert_both(Asked::Price, false, true, no_such_order);
}

/// **A modify from the hook of the order's own `Canceled` is `NoSuchOrder`'s on both engines**: the core retires the id
/// as it delivers the end, before that hook runs.
#[test]
fn a_modify_from_the_hook_of_its_orders_canceled_is_heard_no_such_order_on_both_engines() {
    let no_such_order = Refused::Denied(RefusalOrderDenial::NoSuchOrder);
    assert_both(Asked::PriceOnCanceled, false, true, no_such_order);
}

/// **A modify, from the latch's tell, of an order that filled in the bar the budget latched is `NoSuchOrder`'s on both
/// engines**: the fill completed the order and the core retired its id before the sweep that latched the mount.
#[test]
fn a_modify_of_an_order_filled_in_the_latch_bar_is_heard_no_such_order_on_both_engines() {
    let no_such_order = Refused::Denied(RefusalOrderDenial::NoSuchOrder);
    assert_both(Asked::FilledInLatchBar, false, true, no_such_order);
}

/// **A modify, from the latch's tell, of the id an order held for its release would carry is `NoSuchOrder`'s on both
/// engines, and the strategy hears NO event of the held order's end on either**: the latch ends the held order (the
/// simulator drops it with the mount's other orders, the core cancels it with the mount's attributed ones:
/// `crates/vike-core/src/runtime/cold/held_release.rs`'s module doc), but an order held for its release is an inherent verb's
/// and mints no id, so no id names it, its end changes no modify's answer and no order event reaches the strategy (the
/// run records every event naming no order it placed). The order is HELD on both engines while nothing latches the
/// mount (the control run) and is gone from both once the latch ended it.
#[test]
fn a_modify_of_the_id_a_held_order_would_carry_is_heard_no_such_order_on_both_engines() {
    let (calm, fall) = (vike_simulator::test_support::gen_bars(BARS, None), falling());
    let (sim_calm, core_calm) = (
        backtest(&calm, Asked::PriceOfHeld, false, false),
        live(&calm, Asked::PriceOfHeld, false, false),
    );
    let (sim, core) = (
        backtest(&fall, Asked::PriceOfHeld, false, true),
        live(&fall, Asked::PriceOfHeld, false, true),
    );
    let id = Some(OrderStrategyId::new(HELD_WOULD_BE).expect("a plain id"));
    // the latch's tell, then the refusal: no `Refused::Ended` between them
    let want: Heard =
        vec![(None, Refused::Latched), (id, Refused::Denied(RefusalOrderDenial::NoSuchOrder))];
    // all four runs in one failure: neither engine's answer hides the other's
    assert!(
        (sim_calm.1, core_calm.1) == (1, 1)
            && (sim_calm.0.is_empty() && core_calm.0.is_empty())
            && (sim.1, core.1) == (0, 0)
            && sim.0 == want
            && core.0 == want,
        "held when nothing latches (simulator, core): {:?} hearing {:?} and {:?}; held after the latch: {:?}; \
         want {want:?}; the simulator heard {:?}; the live core heard {:?}",
        (sim_calm.1, core_calm.1),
        sim_calm.0,
        core_calm.0,
        (sim.1, core.1),
        sim.0,
        core.0
    );
}

/// `want` is how ALL FOUR mounts of the `on_stop` scenario are answered, in one failure: the live core's mount that hears
/// order events and its twin that declared it hears none, the simulator's mount that hears and its twin that does not.
/// Each is read where no strategy has to hear (`Run`'s third part), so a modify that vanished without any answer is a
/// failure, and a run that never latched has none to give.
fn assert_on_stop(bars: &[Bar], policy: NotActivePolicy, want: RefusalOrderDenial) {
    let (hears, deaf) = (How { policy, deaf: false }, How { policy, deaf: true });
    let ask = Asked::PriceOnStop;
    let runs = [
        ("the core", live_with(bars, ask, false, true, hears)),
        ("the core's deaf mount", live_with(bars, ask, false, true, deaf)),
        ("the simulator", backtest_with(bars, ask, false, true, hears)),
        ("the simulator's deaf mount", backtest_with(bars, ask, false, true, deaf)),
    ];
    let wanted = vec![word(want)];
    let said =
        |(who, run): &(&str, Run)| format!("{who} answered {:?} and heard {:?}", run.2, run.0);
    assert!(
        runs.iter().all(|(_, run)| run.2 == wanted),
        "policy {policy:?}: want {wanted:?} from all four; {}",
        runs.iter().map(said).collect::<Vec<_>>().join("; ")
    );
    // the log says what the mount hears when it can (a mount its policy stopped hears nothing after its `on_stop`)
    if !matches!(policy, NotActivePolicy::Stop) {
        let id = Some(OrderStrategyId::new(1).expect("a plain id"));
        let heard = &runs[0].1.0;
        assert_eq!(
            heard.last(),
            Some(&(id, Refused::Denied(want))),
            "the core's mount heard {heard:?}"
        );
    }
}

/// **A modify from the `on_stop` that ends the run, of an order the latch cancelled on the run's last step, is
/// `NoSuchOrder`'s on both engines, whether or not the mount hears order events**: the core delivers the latch's
/// `Canceled` after the step's `on_bar`, so by the `on_stop` the id is retired (its denial log says so for a mount that
/// hears nothing as for one that does); the simulator, which hands that end out BEFORE `on_bar`, retires the key at the
/// step's end (`OrderBrokerSimulator::retire_latch_keys`) for a mount that hears the end and for one that does not, and
/// files `NoSuchOrder` as its answer, which the run reads off the broker (nothing hands it out after the last step).
#[test]
fn a_modify_from_the_end_of_run_on_stop_is_no_such_order_on_both_engines_whatever_the_mount_hears()
{
    assert_on_stop(&falling_late(), NotActivePolicy::KeepRunning, RefusalOrderDenial::NoSuchOrder);
}

/// **A modify from the `on_stop` the not-active policy `stop` calls at the latch's step is the LATCH's on both engines,
/// whether or not the mount hears order events**: the core's policy stops the mount at the boundary, before it delivers
/// the latch's `Canceled`, so the id is not retired (its denial log says the latch's, for a mount that hears nothing as
/// for one that does; the stopped mount hears no answer); the simulator hands that end out BEFORE `on_bar`, and still
/// answers the latch's from the stopped mount's `on_stop` (`OrderBrokerSimulator::latch_cancelled`), on the run's last
/// step and with steps to follow.
#[test]
fn a_modify_from_the_policy_stops_on_stop_is_the_latchs_on_both_engines_whatever_the_mount_hears() {
    assert_on_stop(&falling_late(), NotActivePolicy::Stop, RefusalOrderDenial::MountBudgetLatch);
    assert_on_stop(&falling(), NotActivePolicy::Stop, RefusalOrderDenial::MountBudgetLatch);
}

/// The three mounts of the several-mounts runs: the first asks `asked` (the one under [`budget`] when the run latches
/// it), the second is a [`Asked::Sibling`] that hears order events, the third one that declared it hears none. Each mount
/// counts its own ids, so all three place the same ones.
fn trio(asked: Asked, heard: &[Arc<Mutex<Heard>>; 3]) -> Vec<(&'static str, Modifier)> {
    vec![
        ("latched", Modifier::new(asked, true, false, &heard[0])),
        ("hears", Modifier::new(Asked::Sibling, true, false, &heard[1])),
        ("deaf", Modifier::new(Asked::Sibling, true, true, &heard[2])),
    ]
}

/// A run of the [`trio`] on one engine ([`trio_backtest`], [`trio_live`]).
type TrioRun = fn(&[Bar], Asked, bool) -> [Heard; 3];

/// What each of the [`trio`] heard on the simulator: one portfolio run, the first mount under [`budget`] when `latched`.
fn trio_backtest(bars: &[Bar], asked: Asked, latched: bool) -> [Heard; 3] {
    let heard: [Arc<Mutex<Heard>>; 3] = Default::default();
    let mounts = trio(asked, &heard)
        .into_iter()
        .enumerate()
        .map(|(k, (_, strategy))| StrategyEngineMount {
            strategy: Box::new(strategy),
            symbols: vec![SYMBOL.to_string()],
            budget: (latched && k == 0).then(budget),
        })
        .collect();
    let params = StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() };
    let series = vec![(SYMBOL.to_string(), bars.to_vec())];
    let mut engine = StrategyEngine::new_mounted(series, mounts, params);
    engine.run();
    heard.map(|h| h.lock().unwrap().clone())
}

/// What each of the [`trio`] heard on the live core: three mounts of one account, the first under [`budget`] when
/// `latched`.
fn trio_live(bars: &[Bar], asked: Asked, latched: bool) -> [Heard; 3] {
    let heard: [Arc<Mutex<Heard>>; 3] = Default::default();
    core_run(bars, trio(asked, &heard), (false, latched, false), How::default());
    heard.map(|h| h.lock().unwrap().clone())
}

/// **One mount's latch is that mount's alone, on both engines**: of three mounts, the first latched (its budget falls
/// past its loss), its modify of the order the latch cancelled is answered as it is when the mount runs alone (the
/// latch's from the tell, `NoSuchOrder`'s a bar later), and the two beside it, one that hears order events and one that
/// declared it hears none, hear exactly what they hear when nothing latches: the end of their own market order and
/// `NoSuchOrder` for an id they never minted, and nothing else, though their own order has the number of the one the
/// latch cancelled and one of them asks a new price of it while the latch holds.
#[test]
fn a_latched_mount_among_siblings_is_answered_as_alone_and_its_siblings_hear_what_they_hear_unlatched()
 {
    let bars = falling();
    let id = |n: u64| Some(OrderStrategyId::new(n).expect("a plain id"));
    let no_such_order = Refused::Denied(RefusalOrderDenial::NoSuchOrder);
    let siblings: [Heard; 2] = [
        vec![
            (id(2), Refused::Ended(OrderEventKind::Filled)),
            (id(NEVER_MINTED), no_such_order.clone()),
        ],
        Vec::new(),
    ];
    let runs: [(&str, TrioRun); 2] = [("simulator", trio_backtest), ("core", trio_live)];
    for (asked, answer) in [
        (Asked::PriceAtLatch, Refused::Denied(RefusalOrderDenial::MountBudgetLatch)),
        (Asked::PriceBarAfterLatch, no_such_order),
    ] {
        let latched_hears = vec![(None, Refused::Latched), (id(1), answer)];
        for (engine, run) in runs {
            let (latched, calm) = (run(&bars, asked, true), run(&bars, asked, false));
            assert!(
                latched[0] == latched_hears && latched[1..] == siblings && calm[1..] == siblings,
                "{engine}, {asked:?}: want the latched mount to hear {latched_hears:?} and its siblings {siblings:?} \
                 latched and not; it heard {:?} and they {:?} latched, {:?} not",
                latched[0],
                &latched[1..],
                &calm[1..]
            );
        }
    }
}
