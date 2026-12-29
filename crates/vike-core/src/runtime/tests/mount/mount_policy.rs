//! A mount's not-active policy on the live core (`crates/vike-core/src/runtime/mount/mount_policy.rs`, decision 0305, verdict 8):
//! `pause` cancels the mount's own opening orders once, disarms its opening conditionals and keeps its reduce-only
//! ones; `stop` does that, stops the mount and hands `on_stop` once, whose orders meet the drain as a stopped mount's
//! (an opening one refused by name, a covered reduce passing), lets no hook reach the mount until the operator's
//! `Command::ResumeMount`, which hands `on_start` again; `keep_running` and a link cause do nothing, and the policy
//! comes from `CoreConfig::mount_not_active_policies` by mount id. The unit fixtures run no drain loop, so each test
//! runs the boundary's `run_mount_policies` itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use vike_order_sessions::OrderSessions;

use super::*;

use vike_execution::testing::RecordingClient;
use vike_marketdata::TickQuote;
use vike_model::events::{FillEvent, TradeId};
use vike_model::{NotActivePolicy, OrderBroker, OrderPlacement};
use vike_order_sessions::test_support::key;

use crate::runtime::test_support::{core_with, order_client_id_of, param, said_note, said_notes};
use vike_model::SymbolId;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// The one mount's id (no controller id: `{venue}__{symbol}__{interval}`).
fn mount_id() -> String {
    vike_model::mount_id_with(None, "sim", "BTCUSDT", "1m")
}

/// What the quoter heard: its ticks, its `on_stop`s and its `on_start`s.
#[derive(Default)]
struct Heard {
    ticks: AtomicUsize,
    stops: AtomicUsize,
    starts: AtomicUsize,
}

impl Heard {
    fn of(&self) -> (usize, usize, usize) {
        let read = |n: &AtomicUsize| n.load(AtomicOrdering::Relaxed);
        (read(&self.ticks), read(&self.stops), read(&self.starts))
    }
}

/// Quotes ONE opening buy limit at 90 per tick, labelled `q`. Its `on_stop` places an opening buy limit at 80
/// (`more`) and a reduce-only sell of 1 at market (`exit`), which a long of 1 covers.
struct Quoter(Arc<Heard>);

impl Strategy<LiveBroker<'_>> for Quoter {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        self.0.ticks.fetch_add(1, AtomicOrdering::Relaxed);
        broker.place(SymbolId::OWN, "q", 1, 1.0, OrderPlacement::Limit { price: 90.0 }, false);
    }
    fn on_stop(&mut self, broker: &mut LiveBroker) {
        self.0.stops.fetch_add(1, AtomicOrdering::Relaxed);
        broker.place(SymbolId::OWN, "more", 1, 1.0, OrderPlacement::Limit { price: 80.0 }, false);
        broker.place(SymbolId::OWN, "exit", -1, 1.0, OrderPlacement::Market, true);
    }
    fn on_start(&mut self, _broker: &mut LiveBroker) {
        self.0.starts.fetch_add(1, AtomicOrdering::Relaxed);
    }
}

fn quote() -> TickQuote {
    TickQuote {
        timestamp: 0,
        local_timestamp: 0,
        bid: 99.0,
        ask: 101.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    }
}

fn tick(core: &mut Core) {
    core.drive_strategy_tick_named("sim", "BTCUSDT", 99.0, 101.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote())
    });
}

/// A core running the quoter under `policy` (`None`: no key, the default), what it heard, and the id of the opening
/// order it quoted on its first tick, beside a reduce-only exit the mount holds off the venue (a bracket's).
fn quoting(policy: Option<NotActivePolicy>) -> (Core, Arc<Heard>, OrderClientId) {
    let (mut core, heard) = quoter_core(policy, CoreConfig::default());
    tick(&mut core);
    let opening = order_client_id_of(&core, 0);
    let mut exit = core.hot.engine.client.submissions[0].clone();
    exit.order_client_id = key("held-exit");
    exit.side = -1;
    exit.reduce_only = true;
    let n = core.numbered("held-exit");
    core.cold.held_orders.with(&mut core.rare, |s| s.insert(n, exit.clone()));
    core.set_mount_of_name(&oid("held-exit"), 0);
    (core, heard, opening)
}

/// A core running the quoter under `policy` over `base` (its other config), no hook delivered yet.
fn quoter_core(policy: Option<NotActivePolicy>, base: CoreConfig) -> (Core, Arc<Heard>) {
    let heard = Arc::new(Heard::default());
    let mut config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1m",
            Box::new(Quoter(Arc::clone(&heard))),
        )),
        ..base
    };
    if let Some(policy) = policy {
        config.mount_not_active_policies.insert(vike_model::MountId::new(&mount_id()), policy);
    }
    (core_with(config), heard)
}

/// [`quoting`] with a held OPENING child too: an OTO leg the core holds until its parent fills, not reduce-only.
fn quoting_with_a_held_child(policy: Option<NotActivePolicy>) -> (Core, Arc<Heard>, OrderClientId) {
    let (mut core, heard, opening) = quoting(policy);
    let mut child = core.hot.engine.client.submissions[0].clone();
    child.order_client_id = key("held-child");
    child.reduce_only = false;
    let n = core.numbered("held-child");
    core.cold.held_orders.with(&mut core.rare, |s| s.insert(n, child));
    core.set_mount_of_name(&oid("held-child"), 0);
    (core, heard, opening)
}

fn command(core: &mut Core, command: Command) {
    core.dispatch(Ingest::Command(command));
}

/// The boundary's half: the policy answers every status change the batch noted.
fn boundary(core: &mut Core) {
    core.run_mount_policies();
    assert!(core.cold.mount_policy_due.is_empty(), "every noted change was answered");
    assert_eq!(
        core.rare & crate::runtime::core_thread::RARE_MOUNT_POLICY_DUE,
        0,
        "and its bit cleared"
    );
}

/// Whether the core refused an order with `error` (its denied-orders list, what the operator reads).
fn denied_with(core: &Core, error: vike_errors::ErrorCode) -> bool {
    let listed = core.cold.denied_orders.as_deref().unwrap_or_default();
    listed
        .iter()
        .any(|d| d.event.error.map(vike_errors::NestedError::written).as_ref() == Some(&error))
}

/// **`pause`, the default**: an operator's halt cancels the mount's own opening order once, disarms its opening
/// conditional and keeps its reduce-only exit; the mount keeps hearing its hooks, and a return to `Active` does
/// nothing. Its cancel asks the boundary for a `Snapshot` (`RARE_MOUNT_SNAP_DUE`).
#[test]
fn pause_cancels_the_mounts_opening_orders_and_conditionals_and_keeps_its_reduce_only_ones() {
    let (mut core, heard, opening) = quoting_with_a_held_child(None);
    // an opening conditional of the mount: a buy stop above the market, armed through its own drain
    core.drive_strategy_tick_named("sim", "BTCUSDT", 99.0, 101.0, 0, |_, ctx| {
        ctx.submit_stop(1, 1.0, 120.0);
    });
    assert_eq!(core.cold.emulated.cond_engine.len(), 1, "armed: {:?}", core.hot.recent);
    assert_eq!(core.hot.mount_policy[0].policy, NotActivePolicy::Pause, "no key: the default");
    command(&mut core, Command::SetTradingState(TradingState::Halted));
    assert_eq!(core.cold.mount_policy_due.len(), 1, "the mount's status changed once");
    assert!(
        core.rare & crate::runtime::core_thread::RARE_MOUNT_POLICY_DUE != 0,
        "the noted change sets its bit"
    );
    boundary(&mut core);
    assert_eq!(core.hot.engine.client.cancels, vec![opening], "the opening order, once");
    assert!(core.held_named(oid("held-exit")), "the reduce-only exit stays held");
    assert!(!core.held_named(oid("held-child")), "the held opening child is cancelled");
    let told = core.hot.engine.order_events.iter().any(|e| {
        e.order_client_id == key("held-child")
            && matches!(e.event.kind, vike_model::OrderEventKind::Canceled { .. })
    });
    assert!(
        told,
        "…and its mount is told `Canceled` (decision 0303): {:?}",
        core.hot.engine.order_events
    );
    assert!(core.cold.emulated.cond_engine.is_empty(), "the opening conditional is disarmed");
    let said = said_note(&core, NoteCoreMountId::PolicyCancelledOpening.word());
    assert!(
        said.iter().any(|c| param(c, "arms") == "1"),
        "1 opening conditional disarmed: {said:?}"
    );
    assert!(
        core.rare & RARE_MOUNT_SNAP_DUE != 0,
        "the boundary writes a Snapshot after the cancel"
    );
    assert!(!core.mount_is_stopped(0));
    tick(&mut core);
    assert_eq!(heard.of(), (2, 0, 1), "on_start before its first tick, once");
    let cancels = core.hot.engine.client.cancels.len();
    command(&mut core, Command::SetTradingState(TradingState::Active));
    boundary(&mut core);
    assert_eq!(core.hot.engine.client.cancels.len(), cancels, "back to active cancels nothing");
}

/// **`stop`** cancels as `pause` does, stops the mount and hands the strategy `on_stop` ONCE; no hook reaches it;
/// the status coming back to `Active` does not start it again, the operator's resume does, with `on_start` first.
#[test]
fn stop_hands_on_stop_once_and_only_the_operators_resume_runs_the_mount_again() {
    let (mut core, heard, opening) = quoting(Some(NotActivePolicy::Stop));
    assert_eq!(core.published_mount_rows()[0].stopped, None, "a running mount's row says nothing");
    command(&mut core, Command::SetTradingState(TradingState::Halted));
    boundary(&mut core);
    assert!(core.hot.engine.client.cancels.contains(&opening.to_string()));
    assert!(core.held_named(oid("held-exit")));
    assert!(core.mount_is_stopped(0));
    assert_eq!(
        core.published_mount_rows()[0].stopped,
        Some(vike_execution::MountStopCause::Policy),
        "the cached row is rebuilt and says its policy stopped it"
    );
    assert_eq!(heard.of(), (1, 1, 1), "on_start before its first tick, then on_stop");
    tick(&mut core);
    assert_eq!(heard.of().0, 1, "a stopped mount hears no tick");
    command(&mut core, Command::SetTradingState(TradingState::Active));
    boundary(&mut core);
    assert!(core.mount_is_stopped(0), "back to active is no resume");
    command(&mut core, Command::ResumeMount { mount_id: "nonsuch".into() });
    assert!(core.mount_is_stopped(0), "a mount the core does not run is refused");
    core.rare &= !RARE_MOUNT_SNAP_DUE; // the stop's, written: the resume must ask for its own
    command(&mut core, Command::ResumeMount { mount_id: mount_id().into() });
    assert!(!core.mount_is_stopped(0));
    assert!(core.rare & RARE_MOUNT_SNAP_DUE != 0, "the resume asks for its own Snapshot");
    assert_eq!(core.published_mount_rows()[0].stopped, None, "resumed, its row says running again");
    let resumed =
        said_notes(&core, &[NoteCoreMountId::Resumed.word(), NoteCoreMountId::ResumedAt.word()]);
    assert_eq!(
        resumed.iter().map(|c| param(c, "mount")).collect::<Vec<_>>(),
        [mount_id()],
        "{:?}",
        core.hot.recent
    );
    assert_eq!(heard.of(), (1, 1, 2), "resumed, it hears on_start again");
    tick(&mut core);
    assert_eq!(heard.of(), (2, 1, 2), "then its ticks; on_stop once");
}

/// **A stop and a resume move the plan generation** (`runtime/plans.rs`'s writers 8 and 9): a history run keeps
/// each hearer's stop in its row (`StepHearer`), so neither may leave a row standing that says otherwise.
#[test]
fn a_mounts_stop_and_resume_move_the_plan_generation() {
    let (mut core, _, _) = quoting(Some(NotActivePolicy::Stop));
    command(&mut core, Command::SetTradingState(TradingState::Halted));
    let before = core.hot.plan_gen;
    boundary(&mut core);
    assert!(core.mount_is_stopped(0));
    assert_ne!(core.hot.plan_gen, before, "the stop moved the plans");
    let before = core.hot.plan_gen;
    command(&mut core, Command::ResumeMount { mount_id: mount_id().into() });
    assert!(!core.mount_is_stopped(0));
    assert_ne!(core.hot.plan_gen, before, "the resume moved the plans");
}

/// **A stop survives a restart** (decision 0305, verdict 8: `stop` resumes by no restart): a mount whose `Snapshot`
/// row says `stopped` assembles stopped, hears no hook and no `on_start`, says so on its row, and runs again only on
/// the operator's resume, which hands it `on_start`.
#[test]
fn a_mount_restored_stopped_stays_stopped_until_the_operator_resumes_it() {
    let rows = vec![stopped_row(&mount_id(), false)];
    let base = CoreConfig { mount_attribution: rows.clone(), ..CoreConfig::default() };
    let (mut core, heard) = quoter_core(Some(NotActivePolicy::Stop), base);
    assert!(core.mount_is_stopped(0), "the Snapshot's stop comes back");
    assert_eq!(
        core.published_mount_rows()[0].stopped,
        Some(vike_execution::MountStopCause::Policy)
    );
    tick(&mut core);
    assert_eq!(heard.of(), (0, 0, 0), "a mount restored stopped hears nothing, on_start neither");
    command(&mut core, Command::ResumeMount { mount_id: mount_id().into() });
    assert!(!core.mount_is_stopped(0));
    tick(&mut core);
    assert_eq!(heard.of(), (1, 0, 1), "resumed: on_start, then its tick");

    // a policy no longer `stop` lifts the stop at the boot, as a budget no longer active lifts a latch
    let base = CoreConfig { mount_attribution: rows, ..CoreConfig::default() };
    let (core, _) = quoter_core(Some(NotActivePolicy::Pause), base);
    assert!(!core.mount_is_stopped(0), "the policy is pause now: the stop is not kept");
}

/// A `Snapshot` row of `id` saying it was stopped (and latched, with `latched`), and nothing else.
fn stopped_row(id: &str, latched: bool) -> vike_journal::JournalSnapshotMountAttribution {
    vike_journal::JournalSnapshotMountAttribution {
        mount_id: id.into(),
        stopped: true,
        latched,
        ..vike_journal::JournalSnapshotMountAttribution::default()
    }
}

/// A loss budget that arms a latch.
fn armed_budget() -> vike_model::MountBudget {
    vike_model::MountBudget {
        max_loss: Some(50.0),
        max_notional: None,
        loss_action: vike_model::MountLossAction::default(),
        max_leverage: None,
    }
}

/// Trades nothing; what a runtime mount of the factory below runs.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

/// **A mount that is not live keeps its stop and its latch** (decision 0305, verdict 8; the budget latch's gap too):
/// a journaled mount this core does not run (its file refused at the boot) is parked, every `Snapshot` carries a
/// row of its flags, and it comes back stopped and latched when it returns as a runtime mount, which takes them.
/// A mount whose policy is no longer `stop` (or the operator removed it from the profile) keeps no stop.
#[test]
fn a_mount_that_is_not_live_keeps_its_stop_and_latch_until_it_returns() {
    let mut base = CoreConfig {
        mount_attribution: vec![stopped_row("gone", true), stopped_row("dropped", false)],
        strategy_factory: Some(Box::new(|_: &vike_execution::MountSpec| {
            Ok((Box::new(Idle) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, None))
        })),
        ..CoreConfig::default()
    };
    base.mount_not_active_policies.insert(vike_model::MountId::new("gone"), NotActivePolicy::Stop);
    base.mount_budgets.insert(vike_model::MountId::new("gone"), armed_budget());
    let (mut core, _) = quoter_core(None, base);
    let carried = core.carried_mount_rows();
    assert_eq!(
        carried,
        vec![stopped_row("gone", true)],
        "carried, and `dropped` (no `stop` policy) is not"
    );
    core.dispatch(crate::runtime::runtime_mount_tests::mount_command(
        crate::runtime::runtime_mount_tests::spec("gone"),
    ));
    let back = core.hot.mount_ids.position_of("gone").expect("mounted at run time");
    assert!(
        core.mount_is_stopped(back) && core.hot.mount_latched[back],
        "it comes back as it was left"
    );
    assert!(core.carried_mount_rows().is_empty(), "live again: nothing is carried");
}

/// Panics in its `on_stop`.
struct PanicsOnStop;

impl Strategy<LiveBroker<'_>> for PanicsOnStop {
    fn on_tick_quote(&mut self, _broker: &mut LiveBroker, _q: &TickQuote) {}
    fn on_stop(&mut self, _broker: &mut LiveBroker) {
        panic!("this strategy's on_stop fails");
    }
}

/// **An `on_stop` that panics keeps the stop** (decision 0305): the `Snapshot` is asked for BEFORE the hook, and
/// the slot the panic left empty is carried as a stopped row until the mount returns.
#[test]
fn an_on_stop_that_panics_keeps_the_stop_and_asks_for_its_snapshot() {
    let mut config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1m",
            Box::new(PanicsOnStop),
        )),
        ..CoreConfig::default()
    };
    config
        .mount_not_active_policies
        .insert(vike_model::MountId::new(&mount_id()), NotActivePolicy::Stop);
    let mut core = core_with(config);
    tick(&mut core);
    command(&mut core, Command::SetTradingState(TradingState::Halted));
    core.run_guarded(|c| c.run_mount_policies());
    assert!(core.hot.mounts[0].is_none(), "the panic left the slot empty");
    assert!(core.rare & RARE_MOUNT_SNAP_DUE != 0, "its Snapshot was asked for before the hook");
    assert_eq!(core.carried_mount_rows(), vec![stopped_row(&mount_id(), false)]);
}

/// **A mount that never started hears no `on_stop`** (start ... stop, never stop before start): its pair has
/// been quiet since the boot, so no hook started it; the policy marks it stopped and hands no `on_stop`, and the
/// resume starts it with `on_start`.
#[test]
fn a_mount_stopped_before_its_first_hook_hears_no_on_stop_and_the_resume_starts_it() {
    let (mut core, heard) = quoter_core(Some(NotActivePolicy::Stop), CoreConfig::default());
    command(&mut core, Command::SetTradingState(TradingState::Halted));
    boundary(&mut core);
    assert!(core.mount_is_stopped(0));
    assert_eq!(heard.of(), (0, 0, 0), "no on_stop before an on_start");
    command(&mut core, Command::ResumeMount { mount_id: mount_id().into() });
    assert_eq!(heard.of(), (0, 0, 1), "the resume starts it");
}

/// What a mount heard, in order: its start (with the instant its broker read) and each hook after it.
#[derive(Default, Clone)]
struct Lanes(Arc<std::sync::Mutex<Vec<String>>>);

impl Lanes {
    fn said(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn push(&self, line: String) {
        self.0.lock().unwrap().push(line);
    }
}

impl Strategy<LiveBroker<'_>> for Lanes {
    fn on_start(&mut self, broker: &mut LiveBroker) {
        self.push(format!("start@{}", OrderBroker::now(broker)));
    }
    fn on_bar(&mut self, _broker: &mut LiveBroker, bar: &vike_marketdata::Bar) {
        self.push(format!("bar@{}", bar.timestamp));
    }
    fn on_tick_quote(&mut self, _broker: &mut LiveBroker, _q: &TickQuote) {
        self.push("tick".to_string());
    }
    fn on_fill(&mut self, _broker: &mut LiveBroker, _fill: &vike_model::Fill) {
        self.push("fill".to_string());
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, _event: &vike_model::OrderEvent) {
        self.push("event".to_string());
    }
}

/// A core running `lanes`, deliveries on (what `spawn_core` arms for a core with a mount).
fn lanes_core(lanes: &Lanes) -> Core {
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1m",
            Box::new(lanes.clone()),
        )),
        ..CoreConfig::default()
    });
    core.hot.engine.collect_applied_fills = true;
    core
}

/// The mount's own resting limit, minted without a hook (as a restored order is) under the strategy's id 1 (an order
/// no placing verb made would be heard by no event, decision 0313) and submitted (an event no hook hears), and its
/// order client id.
fn rest_without_a_hook(core: &mut Core) -> OrderClientId {
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        ..Default::default()
    };
    let first = vike_model::OrderStrategyId::new(1).expect("an id is above zero");
    let id = core
        .apply_strategy_intent_with_cancel_intent(
            vike_model::OrderIntent::Submit(Box::new(req)),
            0,
            0,
            vike_model::OrderCancelIntent::Unspecified,
            &[(first, "")],
        )
        .remove(0);
    let submitted = vike_model::events::OrderSubmitted {
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        timestamp: 1,
    };
    let _ = core.handle(Ingest::Event(Event::OrderSubmitted(submitted)));
    assert!(!core.hot.mount_policy[0].started, "precondition: no hook started it");
    id
}

/// **`on_start` comes before a mount's first hook on every lane** (the lifecycle, `mount_policy.rs`): a closed bar
/// (the start at the bar's own instant, so it judges no input later than the bar it precedes), an order event and a
/// fill (a restored order's, often the first word after a restart), each once.
#[test]
fn on_start_precedes_the_first_hook_on_the_bar_order_event_and_fill_lanes() {
    let lanes = Lanes::default();
    let mut core = lanes_core(&lanes);
    let bar = vike_marketdata::Bar::ohlcv(60_000, 100.0, 100.0, 100.0, 100.0, 1.0);
    core.dispatch(Ingest::BarClose(vike_execution::BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        bar,
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
    assert_eq!(
        lanes.said(),
        ["start@60000", "bar@60000"],
        "the bar lane starts it at the bar's open"
    );

    let lanes = Lanes::default();
    let mut core = lanes_core(&lanes);
    let id = rest_without_a_hook(&mut core);
    let accepted = vike_model::events::OrderAccepted {
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        venue_order_id: None,
        timestamp: 5,
    };
    let _ = core.handle(Ingest::Event(Event::OrderAccepted(accepted)));
    assert!(
        lanes.said()[0].starts_with("start@"),
        "the order-event lane starts it: {:?}",
        lanes.said()
    );
    assert_eq!(lanes.said()[1..], ["event"], "then the event, once: {:?}", lanes.said());

    let lanes = Lanes::default();
    let mut core = lanes_core(&lanes);
    let id = rest_without_a_hook(&mut core);
    let fill = FillEvent {
        trade_id: TradeId::prefixed("t-", format_args!("{id}")),
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 90.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 7,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    let _ = core.handle(Ingest::Event(Event::Fill(fill)));
    let said = lanes.said();
    assert!(said[0].starts_with("start@"), "started before the fill's hooks: {said:?}");
    assert!(said.iter().any(|l| l == "fill"), "then the fill: {said:?}");
    assert_eq!(said.iter().filter(|l| l.starts_with("start@")).count(), 1, "once: {said:?}");
}

/// A strategy whose `on_fill` panics.
struct PanicsOnFill;

impl Strategy<LiveBroker<'_>> for PanicsOnFill {
    fn on_fill(&mut self, _broker: &mut LiveBroker, _fill: &vike_model::Fill) {
        panic!("this strategy's on_fill fails");
    }
}

/// **A fill delivery whose hook panics empties its slot** (decision 0302): a delivery borrows the slot's mount and its
/// step broker IN their slots (`deliver_to_slot`, under `broker/slot.rs`'s `SlotHold`), and an unwind out of `on_fill`
/// must leave both gone, as taking the mount out of its slot for the call did: the guard enters the safe state and
/// the mount is never stepped again.
#[test]
fn a_fill_delivery_that_panics_empties_its_slot() {
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1m",
            Box::new(PanicsOnFill),
        )),
        ..CoreConfig::default()
    });
    core.hot.engine.collect_applied_fills = true;
    let id = rest_without_a_hook(&mut core);
    let fill = FillEvent {
        trade_id: TradeId::prefixed("t-", format_args!("{id}")),
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 90.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 7,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    let _ = core.handle(Ingest::Event(Event::Fill(fill)));
    assert!(core.cold.fault.is_some(), "the guard entered the safe state");
    assert!(core.hot.mounts[0].is_none(), "the unwind left the slot empty");
    assert!(
        core.hot.mount_brokers.first().is_none_or(Option::is_none),
        "...and took its step broker with it"
    );
}

/// **A fill after a hook's panic emptied its slot books into the mount's ledger as before**: the unwind empties the
/// slot with no plan writer (decision 0302), so the slot's step plan stays the row kept while it was live, and the next
/// fill of another of its orders reads that row (`dispatch_applied_fills_rounds`) with no debug compare refusing it.
#[test]
fn a_fill_after_a_panic_emptied_its_slot_books_into_its_ledger() {
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1m",
            Box::new(PanicsOnFill),
        )),
        ..CoreConfig::default()
    });
    core.hot.engine.collect_applied_fills = true;
    let first = rest_without_a_hook(&mut core);
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        ..Default::default()
    };
    let second_id = vike_model::OrderStrategyId::new(2).expect("an id is above zero");
    let second = core
        .apply_strategy_intent_with_cancel_intent(
            vike_model::OrderIntent::Submit(Box::new(req)),
            0,
            0,
            vike_model::OrderCancelIntent::Unspecified,
            &[(second_id, "")],
        )
        .remove(0);
    let submitted = vike_model::events::OrderSubmitted {
        order_client_id: vike_order_sessions::test_support::key(second.as_str()),
        timestamp: 1,
    };
    let _ = core.handle(Ingest::Event(Event::OrderSubmitted(submitted)));
    let fill_of = |id: &OrderClientId, timestamp: i64| FillEvent {
        trade_id: TradeId::prefixed("t-", format_args!("{id}")),
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 90.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    let _ = core.handle(Ingest::Event(Event::Fill(fill_of(&first, 7))));
    assert!(core.hot.mounts[0].is_none(), "precondition: the unwind left the slot empty");
    assert_eq!(
        core.hot.mount_attribution[0].size, 1.0,
        "the first fill booked before its hook ran"
    );
    let _ = core.handle(Ingest::Event(Event::Fill(fill_of(&second, 8))));
    assert_eq!(
        core.hot.mount_attribution[0].size, 2.0,
        "the second fill books into the emptied slot's ledger"
    );
}

/// **A runtime mount starts before its first hook too**, and so does a live RHAI mount: the language's
/// `fn on_start()` runs before its first tick (a throw is the witness, counted as that hook's failure).
#[test]
fn a_runtime_mount_and_a_rhai_mount_start_before_their_first_hook() {
    let lanes = Lanes::default();
    let made = lanes.clone();
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(Box::new(move |_: &vike_execution::MountSpec| {
            Ok((Box::new(made.clone()) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, None))
        })),
        ..CoreConfig::default()
    });
    core.dispatch(crate::runtime::runtime_mount_tests::mount_command(
        crate::runtime::runtime_mount_tests::spec("rt"),
    ));
    assert!(lanes.said().is_empty(), "a runtime mount starts at its first hook, not at the mount");
    tick(&mut core);
    let said = lanes.said();
    assert!(said[0].starts_with("start@") && said[1..] == ["tick"], "{said:?}");

    let script = "fn on_start() { throw \"started\"; } fn on_tick() {}";
    let rhai = vike_rhai::RhaiStrategy::compile(script).expect("the script compiles");
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1m",
            Box::new(rhai),
        )),
        ..CoreConfig::default()
    });
    tick(&mut core);
    let failures = core.hot.mounts[0].as_ref().expect("mounted").strategy.failures();
    assert_eq!(failures.count, 1, "on_start ran once: {failures:?}");
    assert!(failures.messages.iter().any(|m| m.contains("started")), "{failures:?}");
}

/// **`on_stop`'s orders meet the drain as a STOPPED mount's** (the rule the simulator, a sandboxed mount and a Rhai
/// script keep too): with a long of 1 from its filled quote, under an operator's `Reducing` and under a plain
/// `Halted` alike (decision 0305: a covered exit passes `Halted` but under a cause under which nothing leaves), the
/// opening buy it places there is refused in the stopped mount's words and its covered reduce-only exit is sent.
#[test]
fn on_stops_orders_open_nothing_and_a_covered_exit_passes() {
    for state in [TradingState::Reducing, TradingState::Halted] {
        on_stops_orders_under(state);
    }
}

fn on_stops_orders_under(state: TradingState) {
    let (mut core, _, opening) = quoting(Some(NotActivePolicy::Stop));
    // a core with a mount captures its fills, as `prepare_engines` arms it: the long is the mount's own share
    core.hot.engine.collect_applied_fills = true;
    // the long alone is what the exit closes: no other reduce-only order nets against it
    core.cold.held_orders.with(&mut core.rare, |s| s.clear());
    if let Some(f) =
        core.hot.orders.id_of(&oid("held-exit")).and_then(|id| core.hot.orders.get_mut(id))
    {
        f.mount = None;
    }
    let fill = FillEvent {
        trade_id: TradeId::prefixed("t-", format_args!("{opening}")),
        order_client_id: vike_order_sessions::test_support::key(opening.as_str()),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 90.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
    core.dispatch_applied_fills();
    let sent = core.hot.engine.client.submissions.len();
    command(&mut core, Command::SetTradingState(state));
    boundary(&mut core);
    assert!(core.mount_is_stopped(0), "{state:?}");
    let after = &core.hot.engine.client.submissions[sent..];
    assert!(
        after.iter().any(|r| r.side == -1 && r.reduce_only && r.qty == 1.0),
        "{state:?}: the covered exit is sent: {after:?}"
    );
    assert!(!after.iter().any(|r| r.side == 1), "{state:?}: nothing opening is sent: {after:?}");
    // the error the simulator's `Denied` carries too (`vike_simulator`'s `gate_order`): built from the one refusal
    let error = vike_risk::RefusalExecutionRisk::MountStopped.code();
    assert!(denied_with(&core, error), "{state:?}: the opening buy is refused by name");
}

/// `keep_running` cancels nothing and stops nothing; a LINK cause cancels nothing under `pause` (a cancel could not
/// leave), and resuming a mount that is not stopped is refused.
#[test]
fn keep_running_and_a_link_cause_do_nothing() {
    let (mut core, heard, _) = quoting(Some(NotActivePolicy::KeepRunning));
    command(&mut core, Command::SetTradingState(TradingState::Halted));
    boundary(&mut core);
    assert!(core.hot.engine.client.cancels.is_empty());
    assert!(!core.mount_is_stopped(0));
    assert_eq!(heard.of().1, 0);

    let (mut core, _, _) = quoting(None);
    core.dispatch(Ingest::TradeLink(Box::new(link(false))));
    let status = core.mount_status(0).expect("the mount's status");
    assert_eq!(status.cause(), Some(vike_model::TradingStatusCause::GatewayLinkDown));
    boundary(&mut core);
    assert!(core.hot.engine.client.cancels.is_empty(), "a link cause cancels nothing");
    command(&mut core, Command::ResumeMount { mount_id: mount_id().into() });
    let refused = said_note(&core, NoteCoreMountId::ResumeRefusedNotStopped.word());
    assert_eq!(
        refused.iter().map(|c| param(c, "mount")).collect::<Vec<_>>(),
        [mount_id()],
        "{:?}",
        core.hot.recent
    );
}

fn link(up: bool) -> vike_execution::TradeLinkUpdate {
    vike_execution::TradeLinkUpdate {
        route_key: vike_execution::testing::account_key("sim"),
        venue: vike_model::Venue::Sim,
        up,
        at_timestamp_ms: 0,
    }
}

fn cause_of(core: &Core) -> Option<vike_model::TradingStatusCause> {
    core.mount_status(0).expect("the mount's status").cause()
}

/// **A link blip and its reconcile wait stop no `stop` mount** (decision 0305, verdicts 8 and 10): on an account that
/// has had a pass, the gateway link down, then back having missed events (`Reducing` `AwaitingReconcile` until a pass
/// begun after it lands), then the pass: nothing is cancelled and the mount runs throughout.
#[test]
fn a_link_blip_and_its_reconcile_wait_leave_a_stop_mount_running() {
    use vike_model::TradingStatusCause as C;
    let (mut core, heard, _) = quoting(Some(NotActivePolicy::Stop));
    core.status_pass_landed(0, Some(0), false);
    core.dispatch(Ingest::TradeLink(Box::new(link(false))));
    assert_eq!(cause_of(&core), Some(C::GatewayLinkDown));
    boundary(&mut core);
    core.dispatch(Ingest::TradeLink(Box::new(link(true))));
    let missed = vike_execution::TradingStatusFact::EventsMissed {
        route_key: vike_execution::testing::account_key("sim"),
        at_ms: 1_000,
    };
    core.dispatch(Ingest::TradingStatusFact(missed));
    assert_eq!(cause_of(&core), Some(C::AwaitingReconcile));
    boundary(&mut core);
    core.status_pass_landed(0, Some(2_000), false);
    assert_eq!(cause_of(&core), None, "the pass lands: active");
    boundary(&mut core);
    assert!(!core.mount_is_stopped(0), "a blip stops nothing: {:?}", core.hot.recent);
    assert!(core.hot.engine.client.cancels.is_empty(), "and cancels nothing");
    assert_eq!(heard.of().1, 0, "no on_stop");
}

/// **A budget latch is answered by the mount's policy** (decision 0305; the simulator's twin is `vike-simulator`'s
/// `a_budget_latch_is_answered_by_the_runs_not_active_policy`): the latch takes the mount out of `Active`
/// (`MountBudgetLatch`), so under `stop` the mount is stopped and hears `on_stop` once, and under `pause` it keeps
/// running.
#[test]
fn a_budget_latch_is_answered_by_the_mounts_policy() {
    use vike_model::TradingStatusCause as C;
    for (policy, stops) in [(NotActivePolicy::Stop, true), (NotActivePolicy::Pause, false)] {
        let (mut core, heard, _) = quoting(Some(policy));
        // what `latch_mount` leaves the status at (its cancels are the budget suite's)
        core.hot.mount_latched[0] = true;
        core.refresh_status();
        assert_eq!(cause_of(&core), Some(C::MountBudgetLatch), "{policy:?}");
        boundary(&mut core);
        assert_eq!(core.mount_is_stopped(0), stops, "{policy:?}");
        assert_eq!(heard.of().1, usize::from(stops), "{policy:?}: on_stop once under stop alone");
    }
}

/// **An account coming UP stops no `stop` mount** (decision 0305, verdict 11): its first balance owed (`Reducing`
/// `AwaitingFirstBalance`), then its first pass: the mount is `Active` and running, and nothing was cancelled.
#[test]
fn an_account_coming_up_leaves_a_stop_mount_active_and_running() {
    use vike_model::TradingStatusCause as C;
    let (mut core, heard, _) = quoting(Some(NotActivePolicy::Stop));
    let owed = vike_execution::TradingStatusFact::FirstBalancePending {
        route_key: vike_execution::testing::account_key("sim"),
    };
    core.dispatch(Ingest::TradingStatusFact(owed));
    assert_eq!(cause_of(&core), Some(C::AwaitingFirstBalance));
    boundary(&mut core);
    core.status_pass_landed(0, Some(0), false);
    assert_eq!(cause_of(&core), None, "its first pass lands: active");
    boundary(&mut core);
    assert!(!core.mount_is_stopped(0));
    assert!(core.hot.engine.client.cancels.is_empty());
    assert_eq!(heard.of().1, 0, "no on_stop");
}
