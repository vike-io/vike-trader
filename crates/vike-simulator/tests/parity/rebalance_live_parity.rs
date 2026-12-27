//! **A strategy's REBALANCE in the backtest and on a paper mount of the live core** (the specification's §6.1 and
//! §6.2, (A) == (B)): the simulator (`OrderBrokerSimulator::rebalance`, on the per-symbol lane and the shared-cash one,
//! `cash_gate`) and the live core (`vike_core::LiveBroker`'s `OrderBroker::rebalance`, its children through the
//! mount's own order seam) over `vike_paper::ExecutionClientPaper` on the BAR clock, one book a symbol, fed the same bars as MOMENTS,
//! the three symbols' bars of a close folded together (`vike_core::history::CoreStepper`, the live core's fold on the
//! calling thread, with its drain-loop boundary after each). Both work the one law (`vike_execution::rebalance`).
//! The moments are filed, not assembled from bar messages: a live feed's moment waits only for a series that already
//! has a bar (`crates/vike-core/src/runtime/moment.rs`'s "What a moment expects"), so at the scenarios' first close,
//! where the seed is bought, the strategy would step on the first bar before the other two came.
//!
//! The scenarios are `rebalance_scenarios`' (S1 to S9, held as data for both engines).
//! ONE strategy body runs on both engines ([`Body`], over the order seam, `vike_model::OrderBroker::rebalance`,
//! which each broker answers with its own engine's work): at each scenario bar's close it sends that bar's orders, then its rebalances, in a
//! fill's hook its modifies (S9 resizes a working child: the owner's ruling of 2026-11-30 refuses it), and it records
//! every fill it hears, each rebalance's lifecycle under the id its send returned (its `Accepted`, then its end), every
//! `ModifyDenied`, and what EVERY bar hook reads: its positions, its equity and the free cash a rebalance reads. Held
//! bit for bit, per scenario and lane: every child's fill (time, side, size, price, fee, maker, the order's id and its
//! rebalance's), the seed's too; each rebalance's `Accepted` and its end in its words (the cut `s` included); each
//! refused modify in its words; every hook's reads, the release bar's included; the closed trades; the final
//! positions, equity and free cash. Both engines mint a mount's ids alike (decision 0313: the n-th order is id n, a
//! rebalance and each of its children taking the next), so the ids are held too.
//!
//! **The release, and what the release bar's hooks read, are one rule on both engines**: each drives its rebalances
//! AFTER the step's strategy hooks (the core at its drain-loop boundary after the moment's strategy step, the
//! simulator after `on_bar`, `StrategyEngine::release_step`), and the increases a release places fill at that bar's
//! own open (the core over a bar-clock paper book: `ExecutionClient::fill_at_open`). So a hook of the release bar reads
//! the book before the increases on both, asserted; and both hear `Accepted` at the accept, asserted. Under
//! `InBarRules::fill_at_close` both fill the reductions at the decision bar's close and release at once, at that close
//! (spec §3.4 row 20, P7b: the core hands a `fill = "close"` mount's children to `ExecutionClient::fill_at_close` at its
//! boundary), so the next bar's hooks read the book with the increases in it on both.
//!
//! **As a strategy FILE** (the SDK's `BrokerVTableAbi::rebalance`, `ABI_VERSION` 17):
//! [`a_strategy_files_rebalance_is_the_same_in_the_backtest_and_on_a_live_mount`] runs [`Body`] behind the SDK's broker
//! seam on both engines, as a built file is run: in the backtest through the host's thunk over the simulator's broker
//! ([`ThroughSdk`]), on the live core along the sandbox's path ([`Sandboxed`]: the child's `ViewBroker` behind the same
//! seam, its reply framed as the pipe frames it, replayed onto the mount's `LiveBroker`), and holds the same orders.
//!
//! **Kept out of the comparison:**
//!
//! * **The symbol a bar is stamped with.** The simulator stamps a scenario's bar with its symbol qualified by the run's
//!   venue (`BTC.TEST`), the live core with the series' symbol (`BTC`): a difference in how each engine names a bar,
//!   older than the rebalance (both hand every hook the same bars in the same order, which the reads' count and times
//!   hold). [`Body`] decides on nothing it reads from it.
//! * **Each engine's own cash figure.** The live core keeps no cash ledger (its balance is a delta,
//!   `vike_execution::BalanceMode::Delta`); its spot rule judges a buy against equity less holdings, the
//!   simulator's against its running `cash`. The two round one figure along two paths (S1 and S7 end
//!   26.034000000000106 in the simulator's ledger and 26.03399999999965 in the core's free cash), so neither is
//!   compared. What a rebalance reads IS compared: the law's `vike_execution::rebalance::rebalance_free_cash` of each
//!   broker's equity and holdings, the figure both engines' books take (the coordinator's ruling), which is what made
//!   S1, S2 and S7's cut `s` agree to the bit.
//!
//! **Stopped** ([`STOPPED`]): the scenarios the engines cannot run bit for bit today, each left out WHOLE rather than
//! compared on fewer fields (decision 0021), until the engines agree: none today.
//!
//! S3 was stopped for its capped fill's tag (the paper book, under the backtest's cap through
//! `ExecutionClientPaper::with_volume_limit`, emits the capped reduction's fill and its order's `Canceled` in
//! `vike_fills::fill_resolution::VOLUME_CAP_REASON`'s words in one pump) until the core held an order's end for after
//! that pump's fills (`crates/vike-core/src/runtime/strategy_drive/order_events.rs`'s `dispatch_order_events`,
//! decision 0313); it is held whole now.
//!
//! S9 was stopped for its equity's summation (9988.046000000002 in the simulator's cash ledger plus its holdings,
//! 9988.046 on the core) until both engines computed the equity by one law (`vike_execution::delta_equity`, the
//! owner's «одна формула» of 2026-12-01); it is held whole now.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use vike_core::history::{CoreStepper, SeriesId};
use vike_core::{CoreConfig, LiveBroker, Mount, MountLeg};
use vike_execution::rebalance::{RebalanceHolding, rebalance_free_cash};
use vike_execution::{Account, BalanceMode, Engine, Ingest};
use vike_marketdata::Bar;
use vike_model::{
    AccountTier, CommissionSchedule, ContractValue, Fill, MarginMode, OrderBroker, OrderEvent,
    OrderEventKind, OrderStrategyId, RebalanceRequest, RefusalOrderDenial, RiskLimits, Strategy,
    SymbolGrid, SymbolProperties, TradeClosedRow, Venue,
};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;
use vike_rust_strategy::abi::BrokerRef;
use vike_rust_strategy::guest::HostBroker;
use vike_rust_strategy::host::broker_vtable;
use vike_simulator::{OrderBrokerSimulator, StrategyEngine};
use vike_tradehub_core::remote_strategy::protocol::{
    self, FromChild, SentNames, View, ViewBroker, ViewRow,
};

use crate::rebalance_scenarios::{
    RebalanceScenario, RebalanceScenarioModify, RebalanceScenarioOrder, scenarios, ts,
};

/// The live core's venue (the simulator's is the scenarios' own; neither number reads it).
const V: Venue = Venue::Sim;
/// One bar a minute (`rebalance_scenarios`' `ts`).
const MINUTE: i64 = 60_000;

/// A fill bit for bit: `(time, side, size, price, fee, maker, symbol, order id, rebalance id)`.
type FillBits =
    (i64, i32, u64, u64, u64, bool, String, Option<OrderStrategyId>, Option<OrderStrategyId>);

/// What one bar hook read, bit for bit: the bar's time, each symbol's position (in the scenario's symbol order), the
/// equity, and the free cash a rebalance reads (the law's `rebalance_free_cash` of the equity and the holdings; the
/// scenarios state no margin rate, so each holding claims its whole notional). Not the bar's symbol stamp: the module
/// doc's "Kept out".
#[derive(Debug, Default, Clone, PartialEq)]
struct Read {
    ts: i64,
    positions: Vec<u64>,
    equity: u64,
    free_cash: u64,
}

/// What one engine's run of a scenario left.
#[derive(Debug, Default, Clone, PartialEq)]
struct Outcome {
    fills: Vec<FillBits>,
    /// Each rebalance's events under its id (its `Accepted`, then its end), in the order heard.
    lifecycle: Heard,
    /// Each `ModifyDenied` heard, under its order's id, in the order heard.
    modify_denials: Heard,
    /// What every bar hook read, in hook order; the last is the final book.
    reads: Vec<Read>,
    /// The closed trades at the last bar.
    closed: Vec<TradeClosedRow>,
}

/// ONE strategy body for both engines: each scenario bar's orders, then its rebalances, at its close (once a step,
/// whichever symbol's bar comes first); every fill, every rebalance's end, and the book at every bar.
struct Body {
    symbols: Vec<&'static str>,
    /// Each rebalance's id, as its send returned it.
    ids: Vec<OrderStrategyId>,
    orders: Vec<RebalanceScenarioOrder>,
    rebalances: Vec<(usize, RebalanceRequest)>,
    /// The modifies not sent yet.
    modifies: Vec<RebalanceScenarioModify>,
    acted: Option<usize>,
    log: Arc<Mutex<Outcome>>,
}

impl Body {
    fn of(s: &RebalanceScenario, log: &Arc<Mutex<Outcome>>) -> Self {
        Body {
            symbols: s.symbols.iter().map(|x| x.name).collect(),
            ids: Vec::new(),
            orders: s.orders.clone(),
            rebalances: s.rebalances.clone(),
            modifies: s.modifies.clone(),
            acted: None,
            log: Arc::clone(log),
        }
    }
}

impl<B: OrderBroker> Strategy<B> for Body {
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        let index = usize::try_from(bar.timestamp / MINUTE - 1).expect("a scenario bar");
        if self.acted != Some(index) {
            self.acted = Some(index);
            for o in self.orders.iter().filter(|o| o.bar == index) {
                let symbol = b.symbol(o.symbol).expect("a symbol of the scenario");
                b.place(symbol, o.label, o.side, o.qty, o.placement, o.reduce_only);
            }
            for (_, request) in self.rebalances.iter().filter(|(at, _)| *at == index) {
                let legs: Vec<_> = (request.legs.iter())
                    .map(|l| (b.symbol(l.leg.as_str()).expect("a leg of the scenario"), l.weight))
                    .collect();
                self.ids.push(b.rebalance(&request.label, &legs, request.options));
            }
        }
        let ids: Vec<_> =
            self.symbols.iter().map(|s| b.symbol(s).expect("a symbol of the scenario")).collect();
        let mut holdings: Vec<RebalanceHolding> = (self.symbols.iter().zip(&ids))
            .map(|(&name, &s)| RebalanceHolding {
                symbol: vike_marketdata::Symbol::new(name),
                value: b.contract_value(s).unwrap_or(ContractValue::linear(1.0)),
                price: b.price(s),
                position: b.position(s),
                committed: 0.0,
                rate: 1.0,
            })
            .collect();
        let read = Read {
            ts: bar.timestamp,
            positions: ids.iter().map(|&s| b.position(s).to_bits()).collect(),
            equity: b.equity().to_bits(),
            free_cash: rebalance_free_cash(b.equity(), &mut holdings).to_bits(),
        };
        let mut log = self.log.lock().unwrap();
        log.reads.push(read);
        log.closed = b.closed_trades().map(<[TradeClosedRow]>::to_vec).unwrap_or_default();
    }

    fn on_fill(&mut self, b: &mut B, f: &Fill) {
        let row = (
            f.timestamp,
            f.side,
            f.size.to_bits(),
            f.price.to_bits(),
            f.commission.to_bits(),
            f.is_maker,
            f.symbol.to_string(),
            f.order_strategy_id,
            f.rebalance_strategy_id,
        );
        self.log.lock().unwrap().fills.push(row);
        let due = self.modifies.iter().position(|m| f.order_strategy_id == Some(m.after_fill_of));
        if let Some(at) = due {
            let m = self.modifies.remove(at);
            b.modify(m.order, Some(m.qty), None, None);
        }
    }

    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        let Some(id) = event.order_strategy_id else { return };
        let mut log = self.log.lock().unwrap();
        if matches!(event.kind, OrderEventKind::ModifyDenied { .. }) {
            log.modify_denials.push((id, event.kind));
        }
        if self.ids.contains(&id) {
            log.lifecycle.push((id, event.kind));
        }
    }
}

/// The SDK's guest broker over `broker`, as a built strategy file's `HostBroker` sees its host: every verb and read
/// crosses `BrokerVTableAbi` through the host's real thunks (`vike_rust_strategy::host::broker_vtable`).
fn sdk<B: OrderBroker + 'static>(broker: &mut B) -> HostBroker {
    HostBroker::new(BrokerRef {
        ctx: std::ptr::from_mut(broker).cast(),
        vtable: broker_vtable::<B>(),
    })
}

/// [`Body`] as a strategy FILE runs in a backtest: each hook hands it the SDK's broker over the simulator's.
struct ThroughSdk(Body);

impl Strategy<OrderBrokerSimulator> for ThroughSdk {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        self.0.on_bar(&mut sdk(b), bar);
    }
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, f: &Fill) {
        self.0.on_fill(&mut sdk(b), f);
    }
    fn on_order_event(&mut self, b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.0.on_order_event(&mut sdk(b), event);
    }
}

/// [`Body`] as a strategy FILE runs on a live mount, along the sandbox's path: in the child, behind the SDK's broker
/// over the child's `ViewBroker` (which records each write as a `BrokerCall`); the reply framed and read back as the
/// pipe carries it; its calls replayed onto the mount's `LiveBroker` (`BrokerCall::apply`), as the tradehub's proxy
/// replays a reply. Before each hook the child takes in the rows of the mount's universe and its names, as the
/// supervisor's view carries them ([`view_of`], each name told once, as the pipe's table tells it): [`Body`] names its
/// symbols through the broker's door, which reads them; it decides on nothing else it reads, and the comparison is of
/// orders ([`orders`]). ONE `ViewBroker` lives across the hooks, as the child's does, so the ids its placing verbs
/// answer run on from hook to hook.
struct Sandboxed(Body, ViewBroker, SentNames);

impl Sandboxed {
    fn of(body: Body) -> Self {
        Sandboxed(body, ViewBroker::default(), SentNames::default())
    }

    fn hook(&mut self, live: &mut LiveBroker<'_>, call: impl FnOnce(&mut Body, &mut HostBroker)) {
        let (child, names) = (&mut self.1, &mut self.2);
        let view = view_of(live, names);
        child.learn(names.fresh());
        child.absorb(view).expect("the child takes in the view");
        call(&mut self.0, &mut sdk(child));
        // framed as the child frames it and read as the supervisor reads it (fixed or msgpack, as the calls allow)
        let mut wire = Vec::new();
        protocol::write_reply(&mut wire, 0, std::mem::take(&mut child.calls))
            .expect("a reply frames");
        let read = protocol::read_from_child(&mut wire.as_slice()).expect("it reads back");
        let FromChild::Reply { calls, .. } = read else { panic!("not the reply") };
        for c in calls {
            c.apply(live).expect("the core takes the child's call under the id it minted");
        }
    }
}

/// The view a hook on `live` hands the child, numbered in `names` as the supervisor numbers it: one row per id of the
/// mount's universe, read through `live`'s own answers (`ViewRow::of`), the universe by its names, and the account's
/// reads; no history, which [`Body`] does not read.
fn view_of(live: &LiveBroker<'_>, names: &mut SentNames) -> View {
    let row = |id, names: &mut SentNames| {
        let row = ViewRow::of(live, id);
        ViewRow { trading_status: names.status(row.trading_status.status), ..row }
    };
    let rows: Vec<ViewRow> = live.symbols().map(|id| row(id, names)).collect();
    let name = |id| vike_marketdata::Symbol::new(live.symbol_name(id));
    let universe = live.symbols().map(|id| names.number(name(id))).collect();
    View {
        rows,
        places: None,
        seq: 0,
        equity: live.equity(),
        index: live.index(),
        now: live.now(),
        bars: Vec::new(),
        inputs: Vec::new(),
        closed_from: 0,
        closed: Vec::new(),
        closed_symbols: Vec::new(),
        trading_status: names.status(live.trading_status(None)),
        leverage_ceiling: live.leverage_ceiling(),
        universe: Some(universe),
        perp_metrics: Vec::new(),
    }
}

impl<'a> Strategy<LiveBroker<'a>> for Sandboxed {
    fn on_bar(&mut self, b: &mut LiveBroker<'a>, bar: &Bar) {
        self.hook(b, |body, child| body.on_bar(child, bar));
    }
    fn on_fill(&mut self, b: &mut LiveBroker<'a>, f: &Fill) {
        self.hook(b, |body, child| body.on_fill(child, f));
    }
    fn on_order_event(&mut self, b: &mut LiveBroker<'a>, event: &OrderEvent) {
        self.hook(b, |body, child| body.on_order_event(child, event));
    }
}

/// Events heard under their orders' ids, in the order heard.
type Heard = Vec<(OrderStrategyId, OrderEventKind)>;

/// The orders a run sent, as the comparison of a strategy file's runs holds them: every child's fill, each rebalance's
/// lifecycle, each refused modify.
fn orders(o: &Outcome) -> (Vec<FillBits>, Heard, Heard) {
    (o.fills.clone(), o.lifecycle.clone(), o.modify_denials.clone())
}

/// The scenario in the backtest, on the per-symbol lane or the shared-cash one.
fn backtest(s: &RebalanceScenario, cash_gate: bool) -> Outcome {
    backtest_as(s, cash_gate, |body| body)
}

/// [`backtest`] with [`Body`] run as `wrap` makes it (as a strategy file, [`ThroughSdk`]).
fn backtest_as<S: Strategy<OrderBrokerSimulator>>(
    s: &RebalanceScenario,
    cash_gate: bool,
    wrap: impl FnOnce(Body) -> S,
) -> Outcome {
    let log = Arc::default();
    let mut engine = StrategyEngine::new(s.series(), wrap(Body::of(s, &log)), s.config(cash_gate));
    engine.run();
    log.lock().unwrap().clone()
}

/// The scenario on the live core over one paper book a symbol: the scenario's cash, fee (the books' and the
/// engine's schedule, which the law's fee rate and the cash gate read), lots and account kind; its bars folded as one
/// moment a close, a drain-loop boundary after each; the account stopped (`AccountChange::StopEngine`) before the bar
/// it is stopped from.
fn live(s: &RebalanceScenario) -> Outcome {
    live_as(s, false, |body| body)
}

/// [`live`] with [`Body`] run as `wrap` makes it (as a strategy file in the sandbox, [`Sandboxed`]), on books that
/// answer typed when `typed` (`ExecutionClientPaper::answering_typed`, decision 0310).
fn live_as<S: for<'a> Strategy<LiveBroker<'a>> + Send + 'static>(
    s: &RebalanceScenario,
    typed: bool,
    wrap: impl FnOnce(Body) -> S,
) -> Outcome {
    let names: Vec<&'static str> = s.symbols.iter().map(|x| x.name).collect();
    let mut client = ExecutionClientPaperMulti::new();
    for name in &names {
        let book = ExecutionClientPaper::new(V, name, 0.0, s.taker_commission, s.taker_commission);
        // the scenario's volume cap is the paper book's (the run part's `exchange.volume_limit`), the backtest's one law
        let book = match s.volume_limit {
            Some(limit) => book.with_volume_limit(limit),
            None => book,
        };
        let book = if typed { book.answering_typed() } else { book };
        client.add_book(book);
    }
    let mut account = Account::new(1.0, V, None, BalanceMode::Delta);
    if s.spot {
        let modes = names.iter().map(|n| (n.to_string(), MarginMode::Cash)).collect();
        account = account.with_default_margin_modes(Some(modes));
    }
    let mut limits = RiskLimits::new();
    for x in &s.symbols {
        let lot = SymbolProperties { step_size: x.lot, ..SymbolProperties::default() };
        limits
            .symbol_rows
            .set_grid(vike_marketdata::Symbol::new(x.name), SymbolGrid::from_properties(&lot));
    }
    let mut engine = Engine::new(account, RiskGate::new(limits), client, V, names[0]);
    engine.set_extra_symbols(names[1..].iter().map(|n| vike_marketdata::Symbol::new(n)).collect());
    engine.set_tier(AccountTier::Paper);
    let bps = s.taker_commission * 10_000.0;
    engine.commission_schedule =
        Some(CommissionSchedule::PercentMakerTaker { maker_bps: bps, taker_bps: bps });

    let log = Arc::default();
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: names[1..].iter().map(|n| MountLeg::same_venue(*n)).collect(),
        controller_id: Some(s.name.to_string()),
        underlying_symbol: None,
        venue: V,
        symbol: names[0].to_string(),
        interval: "1m".to_string(),
        strategy: Box::new(wrap(Body::of(s, &log))).into(),
    };
    let fills_at_close: HashSet<vike_model::MountId> =
        s.fill_at_close.then(|| vike_model::MountId::new(s.name)).into_iter().collect();
    let config = CoreConfig {
        seed_cash: s.cash,
        strategy: Some(mount),
        mount_fills_at_close: fills_at_close,
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, 0);
    let series: Vec<SeriesId> = s
        .symbols
        .iter()
        .map(|x| {
            let key =
                vike_model::SeriesKey::from_words(V.word(), x.name, "1m").expect("roster words");
            stepper.series(key, Arc::new(x.bars.clone()))
        })
        .collect();
    let bars = s.symbols[0].bars.len();
    for i in 0..bars {
        let close = ts(i) + MINUTE;
        stepper.at(close);
        if s.stopped_from == Some(ts(i)) {
            stepper.send(Ingest::Accounts(Box::new(stop())));
        }
        stepper.moment(&series);
        stepper.boundary();
        while let Some(due) = stepper.next_deadline().filter(|&d| d < close + MINUTE) {
            stepper.at(due.max(close));
            stepper.boundary();
        }
    }
    assert_eq!(stepper.fault(), None, "{}: the core faulted", s.name);
    stepper.finish();
    log.lock().unwrap().clone()
}

/// The live core's one account (its engine's route key is the venue's word), stopped.
fn stop() -> vike_execution::AccountChange {
    vike_execution::AccountChange::StopEngine {
        not_running: vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                V.word(),
                vike_model::accounts::account_keys::AccountLabel::default(),
            ),
            tier: None,
            reason: "account stopped".to_string(),
            block: None,
            refusal_id: None,
        },
    }
}

/// Every field two outcomes differ in, in words, for a failure's message.
fn differences(a: &Outcome, b: &Outcome) -> String {
    let x = f64::from_bits;
    let row = |f: &FillBits| {
        let (ids, fee) = ((f.7, f.8), x(f.4));
        format!("\n    {} {:+} {} @ {} fee {fee} {} {ids:?}", f.0, f.1, x(f.2), x(f.3), f.6)
    };
    let fills = |v: &[FillBits]| v.iter().map(row).collect::<String>();
    let book = |v: &[u64]| v.iter().map(|p| x(*p)).collect::<Vec<f64>>();
    let read = |r: &Read| {
        let (p, e, c) = (book(&r.positions), x(r.equity), x(r.free_cash));
        format!("{}: positions {p:?} equity {e} free cash {c}", r.ts)
    };
    let mut out = Vec::new();
    if a.fills != b.fills {
        out.push(format!("fills:\n  backtest{}\n  live{}", fills(&a.fills), fills(&b.fills)));
    }
    if a.lifecycle != b.lifecycle {
        let (p, q) = (&a.lifecycle, &b.lifecycle);
        out.push(format!("lifecycle:\n  backtest {p:?}\n  live     {q:?}"));
    }
    if a.modify_denials != b.modify_denials {
        let (p, q) = (&a.modify_denials, &b.modify_denials);
        out.push(format!("refused modifies:\n  backtest {p:?}\n  live     {q:?}"));
    }
    if a.closed != b.closed {
        out.push(format!("closed trades:\n  backtest {:?}\n  live     {:?}", a.closed, b.closed));
    }
    if a.reads.len() != b.reads.len() {
        out.push(format!("hooks: backtest {} live {}", a.reads.len(), b.reads.len()));
    }
    for (p, q) in a.reads.iter().zip(&b.reads).filter(|(p, q)| p != q) {
        out.push(format!("a hook read:\n  backtest {}\n  live     {}", read(p), read(q)));
    }
    out.join("\n  ")
}

/// The scenarios this gate does NOT hold the engines to, each for a reason in the engines (the module doc's
/// "Stopped"); every other scenario of `rebalance_scenarios` is compared.
const STOPPED: [(&str, &str); 0] = [];

/// **A scenario's rebalance is the same in the backtest, on both lanes, and on a paper mount of the live core**: its
/// children's fills bit for bit, its `Accepted` and its end in its words, what every bar hook reads (the release bar's
/// included), the closed trades, the final book. The owner's example and its
/// cuts (S1, S2), a reduction the volume cap cut (S3: its fill tagged, its order's end after it), a stopped account
/// (S4), a margin flip (S5), a working limit and a reduce-only stop on the legs (S6), a
/// rebalance replaced in flight (S7), a `fill = "close"` mount (S8: its reductions and its release at the decision bar's
/// close, each fill stamped at its end) and a refused modify of a child (S9) are held; a scenario in [`STOPPED`] is
/// not (none today).
#[test]
fn a_rebalance_is_the_same_in_the_backtest_and_on_a_paper_mount() {
    let all = scenarios();
    for (name, _) in STOPPED {
        assert!(all.iter().any(|s| s.name == name), "{name} is a scenario");
    }
    let held: Vec<&RebalanceScenario> =
        all.iter().filter(|s| STOPPED.iter().all(|(name, _)| *name != s.name)).collect();
    let names: Vec<&str> = held.iter().map(|s| s.name).collect();
    assert_eq!(names, ["S1", "S2", "S3", "S4", "S5", "S6", "S7", "S8", "S9"]);
    for s in held {
        let live = live(s);
        let accepted =
            live.lifecycle.iter().filter(|(_, k)| *k == OrderEventKind::Accepted).count();
        assert_eq!(accepted, s.rebalances.len(), "{}: each rebalance heard Accepted", s.name);
        assert!(live.lifecycle.iter().any(|(_, k)| k.is_terminal()), "{}: it ended", s.name);
        assert_eq!(live.modify_denials.len(), s.modifies.len(), "{}: each modify refused", s.name);
        for cash_gate in [false, true] {
            let reference = backtest(s, cash_gate);
            assert!(
                reference == live,
                "{} (cash_gate {cash_gate}) differs: {}",
                s.name,
                differences(&reference, &live)
            );
        }
    }
}

/// **A refused modify of a rebalance's child is heard alike on both engines** (the owner's ruling of 2026-11-30, (а)):
/// in S9 the strategy resizes the ETH reduction in the BTC reduction's fill, and each simulator lane and the live core
/// hear ONE `ModifyDenied` under the child's id in `RefusalOrderDenial::RebalanceChild`, the child unchanged, and the
/// run goes on alike: the same fills, lifecycle, refused modifies, closed trades and every position a hook reads, bit
/// for bit.
#[test]
fn a_refused_modify_of_a_child_is_heard_alike_on_both_engines() {
    let s9 = scenarios().into_iter().find(|s| s.name == "S9").expect("S9");
    let live = live(&s9);
    let denial = RefusalOrderDenial::RebalanceChild;
    let refused = OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    // the ETH reduction, the id the scenario's modify names
    let eth = s9.modifies[0].order;
    assert_eq!(live.modify_denials, [(eth, refused)]);
    let run = |o: &Outcome| {
        let positions: Vec<(i64, Vec<u64>)> =
            o.reads.iter().map(|r| (r.ts, r.positions.clone())).collect();
        (
            o.fills.clone(),
            o.lifecycle.clone(),
            o.modify_denials.clone(),
            o.closed.clone(),
            positions,
        )
    };
    for cash_gate in [false, true] {
        let reference = backtest(&s9, cash_gate);
        assert!(
            run(&reference) == run(&live),
            "S9 (cash_gate {cash_gate}) differs: {}",
            differences(&reference, &live)
        );
    }
}

/// **A release at a close is filled at that close on both engines** (spec §3.4 row 20, P7b): S8, a `fill = "close"`
/// mount, over bars that each OPEN 1 % above their close, so a child filled at the next open would show in its price.
/// On each simulator lane and on the live core the reductions fill at the decision bar's close and the release follows
/// at once, at that same close, before the next bar's hooks: every child's price is its symbol's close, the live core
/// stamps the release as it stamped the reductions (the decision bar's end), and every hook, the next bar's first,
/// reads the same positions on both, the increases in them. Fills are compared without their stamps here; S8's stamps
/// are held by [`a_close_fill_is_stamped_alike_on_both_engines`] and the full comparison.
#[test]
fn a_release_at_a_close_fills_at_that_close_on_both_engines() {
    let mut s8 = scenarios().into_iter().find(|s| s.name == "S8").expect("S8");
    for symbol in &mut s8.symbols {
        for bar in &mut symbol.bars {
            bar.open = bar.close * 1.01;
            bar.high = bar.open;
        }
    }
    let closes: Vec<(String, f64)> =
        s8.symbols.iter().map(|x| (x.name.to_string(), x.bars[1].close)).collect();
    let live = live(&s8);
    // the rebalance's children: the fills that name a rebalance
    let children: Vec<&FillBits> = live.fills.iter().filter(|f| f.8.is_some()).collect();
    assert!(children.iter().any(|f| f.1 < 0) && children.iter().any(|f| f.1 > 0), "{children:?}");
    for f in &children {
        let close = closes.iter().find(|(name, _)| *name == f.6).map(|(_, px)| *px);
        assert_eq!(Some(f64::from_bits(f.3)), close, "{f:?}: filled at its symbol's close");
    }
    assert!(
        children.iter().all(|f| f.0 == ts(2)),
        "{children:?}: stamped at the decision bar's end"
    );
    let next = live.reads.iter().find(|r| r.ts == ts(2)).expect("the next bar's hook");
    assert!(f64::from_bits(next.positions[2]) > 0.0, "{next:?}: the next bar reads the increase");
    let run = |o: &Outcome| {
        let fills: Vec<_> =
            o.fills.iter().map(|f| (f.1, f.2, f.3, f.4, f.5, f.6.clone(), f.7, f.8)).collect();
        let positions: Vec<(i64, Vec<u64>)> =
            o.reads.iter().map(|r| (r.ts, r.positions.clone())).collect();
        (fills, o.lifecycle.clone(), positions)
    };
    for cash_gate in [false, true] {
        let reference = backtest(&s8, cash_gate);
        assert!(
            run(&reference) == run(&live),
            "S8 at a gap (cash_gate {cash_gate}) differs: {}",
            differences(&reference, &live)
        );
    }
}

/// **A strategy FILE's rebalance gives the same orders in the backtest and on a live mount** (decision 0312, the SDK's
/// `BrokerVTableAbi::rebalance`): [`Body`] behind the SDK's broker seam on both engines ([`ThroughSdk`] in the
/// backtest, [`Sandboxed`] on the live core), over every scenario the engines are held to: every child's fill bit for
/// bit, each rebalance's lifecycle in its words and each refused modify, equal across the two runs and to the run of
/// the same body without the SDK.
#[test]
fn a_strategy_files_rebalance_is_the_same_in_the_backtest_and_on_a_live_mount() {
    let all = scenarios();
    let held = all.iter().filter(|s| STOPPED.iter().all(|(name, _)| *name != s.name));
    for s in held {
        let native = backtest(s, false);
        let file = backtest_as(s, false, ThroughSdk);
        let accepted = file.lifecycle.iter().any(|(_, k)| *k == OrderEventKind::Accepted);
        assert!(accepted, "{}: the request crossed the slot and was accepted", s.name);
        assert_eq!(orders(&file), orders(&native), "{}: the file's backtest", s.name);
        let live = live_as(s, false, Sandboxed::of);
        assert_eq!(orders(&live), orders(&file), "{}: the file's live run", s.name);
    }
}

/// **A fill at a close is stamped alike on both engines** (the owner's ruling of 2026-11-30, S8): the scenarios state
/// their bar length, so in S8 (a `fill = "close"` mount) the simulator stamps each fill at a close at the bar's END, as
/// the paper book's close pass does: the seed at bar 0's end, the rebalance's children at bar 1's end, on each
/// simulator lane and on the live core, every fill bit for bit with its stamp, and each rebalance's lifecycle in its
/// words; the full comparison holds S8 whole, this test names the stamps.
#[test]
fn a_close_fill_is_stamped_alike_on_both_engines() {
    let s8 = scenarios().into_iter().find(|s| s.name == "S8").expect("S8");
    let live = live(&s8);
    let stamps: Vec<i64> = live.fills.iter().map(|f| f.0).collect();
    assert_eq!(stamps, [ts(1), ts(1), ts(2), ts(2)], "each fill at its bar's end");
    for cash_gate in [false, true] {
        let reference = backtest(&s8, cash_gate);
        assert!(
            orders(&reference) == orders(&live),
            "S8 (cash_gate {cash_gate}) differs: {}",
            differences(&reference, &live)
        );
    }
}

/// **A rebalance on a typed book is the same in the backtest and on a paper mount** (plan D's C2): the books answer
/// typed (`ExecutionClientPaper::answering_typed`, decision 0310), so the history core answers the orders the strategy
/// places by return (a `fill = "close"` mount's excepted: its drain does not submit by number), and every scenario is
/// the event books' run and the backtest's, bit for bit.
#[test]
fn a_rebalance_on_a_typed_book_is_the_same_in_the_backtest_and_on_a_paper_mount() {
    #[cfg(debug_assertions)]
    let before = vike_execution::births_on_this_thread();
    let all = scenarios();
    for s in all.iter().filter(|s| STOPPED.iter().all(|(name, _)| *name != s.name)) {
        let typed = live_as(s, true, |body| body);
        let events = live(s);
        assert!(
            typed == events,
            "{}: the typed books differ: {}",
            s.name,
            differences(&events, &typed)
        );
        let reference = backtest(s, false);
        assert!(reference == typed, "{} differs: {}", s.name, differences(&reference, &typed));
    }
    #[cfg(debug_assertions)]
    assert!(vike_execution::births_on_this_thread() > before, "the typed books' orders were born");
}
