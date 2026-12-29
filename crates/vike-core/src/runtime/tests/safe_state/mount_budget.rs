//! Per-mount fill attribution and the optional per-mount loss/notional budget latch, the budget's
//! leverage arm (a pre-trade refusal at the drain, never a latch), and (at the bottom) the
//! attribution ledger of a mount trading a symbol QUOTED IN ANOTHER CURRENCY than the account's: it
//! must book what the account booked, at the rate in force when each fill folded.

use super::*;
use crate::runtime::test_support::order_client_id_of;
use vike_model::SymbolId;
use vike_model::Venue;
use vike_model::{OrderBroker, OrderPlacement};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

#[path = "mount_budget/budget_latch.rs"]
#[cfg(test)]
mod budget_latch;

#[path = "mount_budget/leverage_arm.rs"]
#[cfg(test)]
mod leverage_arm;

#[path = "mount_budget/clock_flatten.rs"]
#[cfg(test)]
mod clock_flatten;

#[path = "mount_budget/currency_ledger.rs"]
#[cfg(test)]
mod currency_ledger;

// ---- steal/core-per-mount-budget: per-mount fill ATTRIBUTION + optional loss/notional BUDGET ----

/// A mount that submits ONE market order per hook call. Under [`RecordingClient`] the order is
/// RECORDED but never fills, so it RESTS — a mount whose resting order the budget latch can cancel
/// and whose post-latch intents `drain_broker` discards. It names `""`, the mount's own symbol
/// (another is refused at the drain), so this one strategy serves every mount.
struct BudgetSubmit;
impl Strategy<LiveBroker<'_>> for BudgetSubmit {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
    }
}

pub(super) fn budget_mount(symbol: &str) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        interval: "1m".into(),
        strategy: Box::new(BudgetSubmit).into(),
    }
}

/// One `mount_id -> budget` entry — the [`CoreConfig::mount_budgets`] shape. These mounts carry no
/// `controller_id`, so their id is the legacy `{venue}__{symbol}__{interval}` derivation.
pub(super) fn one_budget(
    symbol: &str,
    b: MountBudget,
) -> std::collections::HashMap<vike_model::MountId, MountBudget> {
    let mut m = std::collections::HashMap::new();
    let id = vike_model::mount_id_with(None, "sim", symbol, "1m");
    m.insert(vike_model::MountId::new(&id), b);
    m
}

/// A fill for `order_client_id` on (sim, symbol). Distinct `trade_id` per (order client id, side, px) so the account's
/// per-trade dedup never collapses two injected fills. `mark_price: None` on purpose — a fill with a
/// mark writes the `PriceBoard` mark slot (engine `on_event`), which would then dominate the crash
/// price the sweep tests set via `set_mark`; leaving it `None` keeps the board reflecting only what
/// each test explicitly sets.
pub(super) fn order_client_id_fill(
    order_client_id: &str,
    symbol: &str,
    side: i32,
    qty: f64,
    px: f64,
) -> FillEvent {
    FillEvent {
        // No static prefix to hoist, so this is `new` + `expect` rather than `prefixed`: keeping the
        // id byte-identical matters more than the shape, and `order_client_id` is a caller literal here.
        trade_id: TradeId::new(format!("{order_client_id}-{side}-{px}"))
            .expect("order client id is never empty"),
        order_client_id: key(order_client_id),
        venue: Venue::Sim,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 0,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

/// A scratch journal directory for the margin-budget lane, removed when the guard drops. The
/// journal's own `open` calls `create_dir_all`, so this reserves the path without creating it.
pub(super) fn budget_journal_dir() -> crate::scratch::Scratch {
    crate::scratch::Scratch::reserved("mb")
}

/// The loss action a test's `flatten` flag names.
pub(super) fn loss_action(flatten: bool) -> vike_model::MountLossAction {
    if flatten {
        vike_model::MountLossAction::Flatten
    } else {
        vike_model::MountLossAction::CancelOnly
    }
}

/// A budgeted mount on a node whose risk clock is armed (`venues` empty: every venue is mounted).
pub(super) fn clock_budget_core(
    flatten: bool,
    journal: Option<JournalConfig>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    clock_budget_core_sized(10_000.0, 1.0, None, flatten, journal)
}

/// Latch the budgeted mount (a long 1 at 100 marked at 40: a loss of 60 against a budget of 50) on the
/// clock's first sweep. Its flatten (when the budget flattens) goes out whole and stays `Initialized`
/// (the client folds nothing).
pub(super) fn latched_core(flatten: bool) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = clock_budget_core(flatten, None);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(core.hot.mount_latched[0], "precondition, latched: {:?}", core.hot.recent);
    core
}

/// [`clock_budget_core`] with the account's `seed`, the mount's long of `qty` at 100 and, when
/// `margin_call` is set, the margin-call watchdog beside the budget.
fn clock_budget_core_sized(
    seed: f64,
    qty: f64,
    margin_call: Option<vike_model::MarginCallConfig>,
    flatten: bool,
    journal: Option<JournalConfig>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let config = CoreConfig {
        seed_cash: seed,
        margin_call,
        strategy: Some(budget_mount("BTCUSDT")),
        mount_budgets: one_budget(
            "BTCUSDT",
            MountBudget {
                max_loss: Some(50.0),
                max_notional: None,
                loss_action: loss_action(flatten),
                max_leverage: None,
            },
        ),
        price_only: Some(PriceOnlyConfig {
            venues: Default::default(),
            sweep_interval: std::time::Duration::from_secs(30),
            max_price_age: std::time::Duration::from_secs(60),
            price_source: Default::default(),
        }),
        journal_fence_waits_out_stalls: true,
        journal,
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    // the mount rests an order and takes a long `qty` @ 100
    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id = order_client_id_of(&core, 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id.as_str(), "BTCUSDT", 1, qty, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    core.arm_boundary_timers(0);
    core
}

/// `(number of reduce-only orders sent, their total quantity)`.
pub(super) fn reduce_only_sent(core: &CoreThread<RecordingClient<OrderSessions>>) -> (usize, f64) {
    let sent: Vec<f64> = core
        .hot
        .engine
        .client
        .submissions
        .iter()
        .filter(|r| r.reduce_only)
        .map(|r| r.qty)
        .collect();
    (sent.len(), sent.iter().sum())
}

/// The live reduce-only order a flatten left in engine 0's registry.
pub(super) fn live_flatten(core: &CoreThread<RecordingClient<OrderSessions>>) -> OrderClientId {
    core.hot
        .engine
        .registry
        .iter()
        .find(|(_, mo)| mo.request.reduce_only && mo.status.is_live())
        .map(|(order_client_id, _)| vike_order_sessions::test_support::name(order_client_id))
        .expect("a live reduce-only flatten is out")
}

/// The venue refuses `order_client_id` (`RecordingClient` emits no accept, so a rejection is the one terminal the FSM
/// takes straight from `Initialized`).
pub(super) fn venue_rejects(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &OrderClientId,
) {
    core.hot.bus.publish(
        Event::OrderRejected(vike_model::events::OrderRejected {
            cause: None,
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 0,
            error: None,
        }),
        &mut core.hot.engine,
    );
}
