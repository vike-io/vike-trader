//! The order-RESTORE hook of the reconcile pass (`crate::runtime::cold::restore`): after a restart, the
//! orders a previous session left resting go back into the engine registry at the first successful
//! pass, and their owning mounts hear what became of them.
//!
//! Every "restart" is the real one minus the process, as in `order_owners_tests`: boot 1 mints a
//! `q` order (the mount's id 1) through a mount and is DROPPED (the order stays "resting at the venue"), boot 2
//! is assembled over the same ownership file, and the venue's side of the story is a hand-built
//! `ReconcileReports` handed to `reconcile_reports` followed by `dispatch_applied_fills`, which is
//! exactly what the fold's `handle` does after a `Command::ReconcileReports`. The mounts are
//! `order_owners_tests::QuoteSpy`s, which record every lifecycle event they hear WITH the strategy's id it carries
//! (decision 0313).
//!
//! The venue gate (`CoreConfig::restore_venue_gate`) is opened by hand: the fixtures run on `sim`,
//! which is no roster venue and so no row of the declared table enables, so the default gate would
//! make every test below vacuous, and the one test that wants the default says so.

use super::order_owners_tests::{
    Events, NOW, NextQuote, QuoteSpy, assembled, binance_engine, cell, config_on, q_id, quote,
    restored_q, sid, spy_mount,
};
use super::runtime_mount_tests::{mount_command, spec, unmount_command};
use super::*;
use crate::runtime::test_support::{core_of, said_restore_lines};
use crate::scratch::Scratch;
use vike_execution::Account;
use vike_execution::order_owners::{OrderOwnerEntry, OrderOwnersHook};
use vike_execution::recon::{
    RESTORE_MIN_QUIET_SPAN_MS, RESTORE_QUIET_PASSES, ReconcileMode, ReconcilePolicy,
};
use vike_execution::testing::RecordingClient;
use vike_model::ReconcileDivergenceKind;
use vike_model::RiskLimits;
use vike_model::SymbolId;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::{LiquiditySide, OrderAccepted, OrderCanceled, TradeId};
use vike_model::{FillReport, OrderStatus, OrderStatusReport, OrderStrategyId};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::RiskGate;
use vike_tradehub_core::order_owners::{ORDER_OWNERS_FILE, OrderOwnerLog};

#[path = "restore/verdicts.rs"]
#[cfg(test)]
mod verdicts;

#[path = "restore/gates_and_accounts.rs"]
#[cfg(test)]
mod gates_and_accounts;

#[path = "restore/mounts_and_quotes.rs"]
#[cfg(test)]
mod mounts_and_quotes;

#[path = "restore/wire_ids.rs"]
#[cfg(test)]
mod wire_ids;

#[path = "restore/client_read_scope.rs"]
#[cfg(test)]
mod client_read_scope;

#[path = "restore/order_lists.rs"]
#[cfg(test)]
mod order_lists;

#[path = "restore/fills_while_down.rs"]
#[cfg(test)]
mod fills_while_down;

#[path = "restore/shutdown_seam.rs"]
#[cfg(test)]
mod shutdown_seam;

#[path = "restore/resumed_modify.rs"]
#[cfg(test)]
mod resumed_modify;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// How a restored order the venue no longer holds ends, as the spy writes its kind (`Debug`): a `Canceled` gone at
/// the restart (`vike_model::events::CancelCause::GoneAtRestart`).
const RESTORE_GONE: &str = "Canceled { cause: GoneAtRestart, error: None }";

/// `config` with the venue gate open: the declared table answers `false` for every venue today.
pub(super) fn open(mut config: CoreConfig) -> CoreConfig {
    config.restore_venue_gate = |_| true;
    config
}

/// What the spy of `events` heard so far: `(Debug of the kind, the strategy's id)`.
pub(super) fn heard(events: &Events) -> Vec<(String, Option<OrderStrategyId>)> {
    events.lock().unwrap().clone()
}

/// The `(kind, id)` an `Accepted` carrying the restored `q` order's id reads as.
fn accepted_q() -> (String, Option<OrderStrategyId>) {
    ("Accepted".to_string(), Some(q_id()))
}

/// Boot 1: a `q` quote rests under mount `maker-b` on `sim`/`BTCUSDT`, then the process "dies".
pub(super) fn rest_one(dir: &Scratch) -> (OrderClientId, NextQuote, Events) {
    let (nb, events) = (cell(), Events::default());
    let mut first = assembled(config_on(dir, vec![spy_mount(&nb, &events)]));
    let order_client_id = quote(&mut first, &nb, 1);
    drop(first);
    events.lock().unwrap().clear();
    (order_client_id, nb, events)
}

/// Boot 2 over the same file, gate open, same mount.
pub(super) fn restart(dir: &Scratch, nb: &NextQuote, events: &Events) -> Core {
    assembled(open(config_on(dir, vec![spy_mount(nb, events)])))
}

/// A venue open-order row for `order_client_id` on `venue`/`BTCUSDT`.
pub(super) fn report_on(
    venue: &str,
    order_client_id: &OrderClientId,
    status: OrderStatus,
) -> OrderStatusReport {
    OrderStatusReport {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        symbol: "BTCUSDT".into(),
        venue_order_id: format!("v-{order_client_id}").into(),
        order_client_id: Some(vike_order_sessions::test_support::key(order_client_id.as_str())),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

pub(super) fn report(order_client_id: &OrderClientId, status: OrderStatus) -> OrderStatusReport {
    report_on("sim", order_client_id, status)
}

/// A venue fill row echoing `order_client_id`, with a trade id local state has never folded.
pub(super) fn fill_of(order_client_id: &OrderClientId) -> FillReport {
    FillReport {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        trade_id: TradeId::prefixed("t-", format_args!("{order_client_id}")),
        venue_order_id: format!("v-{order_client_id}").into(),
        order_client_id: Some(vike_order_sessions::test_support::key(order_client_id.as_str())),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 5,
    }
}

/// One pass for `venue` (and `route_key`), `quarantine` so every divergence is HELD and visible.
pub(super) fn pass_for(
    venue: &str,
    route_key: Option<&str>,
    orders: Vec<OrderStatusReport>,
    fills: Vec<FillReport>,
) -> ReconcileReports {
    ReconcileReports {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        since: 0,
        orders,
        fills,
        positions: Vec::new(),
        policy: ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: route_key.map(vike_execution::testing::account_key),
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }
}

/// Fold one `sim` pass and deliver what it buffered, as `handle` does after the command.
pub(super) fn run(core: &mut Core, orders: Vec<OrderStatusReport>, fills: Vec<FillReport>) {
    core.reconcile_reports(pass_for("sim", None, orders, fills));
    core.dispatch_applied_fills();
}

/// [`run`] twice: a divergence is held only on its second pass in a row (decision 0043 as amended 2026-11-21).
pub(super) fn run_held(core: &mut Core, orders: Vec<OrderStatusReport>, fills: Vec<FillReport>) {
    run(core, orders.clone(), fills.clone());
    run(core, orders, fills);
}

/// How many silent passes turn a restored order's SILENCE into a proof (the audit's G2): the first
/// finds it absent and holds it UNPROVEN, each of the next [`RESTORE_QUIET_PASSES`] is a quiet pass
/// (these passes carry `since` 0, an unbounded fill window, which always counts), and the last of
/// them declares it gone.
pub(super) const PASSES_TO_PROOF: usize = RESTORE_QUIET_PASSES as usize + 1;

/// Run [`PASSES_TO_PROOF`] silent `sim` passes: a restored order the venue never lists ends gone.
pub(super) fn run_silence_until_gone(core: &mut Core) {
    for _ in 0..PASSES_TO_PROOF {
        run(core, Vec::new(), Vec::new());
    }
}

/// [`run`] for a pass whose client CLAIMS its open-order read lists trigger orders
/// (`ReconcileClient::lists_trigger_orders`, journaled as `ReconcileReports::lists_trigger_orders`).
pub(super) fn run_claiming_trigger_orders(
    core: &mut Core,
    orders: Vec<OrderStatusReport>,
    fills: Vec<FillReport>,
) {
    core.reconcile_reports(ReconcileReports {
        lists_trigger_orders: true,
        ..pass_for("sim", None, orders, fills)
    });
    core.dispatch_applied_fills();
}

/// The kinds of the held alerts.
fn alert_kinds(core: &Core) -> Vec<ReconcileDivergenceKind> {
    core.cold.reconcile_alerts.values().map(|a| a.kind).collect()
}

/// How many recent-events notes are restore notes: the lines that began `RESTORE `.
fn restore_notes(core: &Core) -> usize {
    said_restore_lines(core).len()
}

/// The order client ids the ownership file would hand a NEW boot, after `core` has been dropped (which drains
/// and joins its writer).
fn file_owns(core: Core, dir: &Scratch) -> Vec<OrderClientId> {
    drop(core);
    OrderOwnerLog::in_state_dir(dir)
        .start(NOW, &vike_order_sessions::test_support::face())
        .order_client_ids
        .into_iter()
        .map(|(_, o)| o.order_client_id)
        .collect()
}

/// Boot 1 of a STOP: a reduce-only `Stop` rests under mount `maker-b` on `sim`/`BTCUSDT` under the
/// id 1, labelled `q` (minted through the one writer, `own_order_client_id`), then the process "dies".
pub(super) fn rest_one_stop(dir: &Scratch) -> (OrderClientId, NextQuote, Events) {
    rest_stop(dir, None)
}

/// [`rest_one_stop`] that, given `ack`, lets the venue ACKNOWLEDGE the stop with that venue order id
/// (the accept the engine folds) before the process "dies"; without it the stop is simply resting.
fn rest_stop(dir: &Scratch, ack: Option<&str>) -> (OrderClientId, NextQuote, Events) {
    let (nb, events) = (cell(), Events::default());
    let mut first = assembled(config_on(dir, vec![spy_mount(&nb, &events)]));
    let order_client_id = oid("stop-q");
    let mut resting = vike_model::OrderRecord::new(vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(90.0),
        reduce_only: true,
        ..Default::default()
    });
    if ack.is_none() {
        resting.status = OrderStatus::Accepted;
    }
    first
        .hot
        .engine
        .registry
        .insert(vike_order_sessions::test_support::key(order_client_id.as_str()), resting);
    let order = first.numbered(order_client_id.as_str());
    first.own_order_client_id(order, 0, Some((q_id(), "q")));
    if let Some(venue_order_id) = ack {
        first.hot.bus.publish(
            Event::OrderAccepted(OrderAccepted {
                order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
                venue_order_id: Some(venue_order_id.into()),
                timestamp: 2,
            }),
            &mut first.hot.engine,
        );
        first.dispatch_applied_fills();
    }
    drop(first);
    events.lock().unwrap().clear();
    (order_client_id, nb, events)
}

/// A core with two accounts of `binance`: the default account (engine 0, mount `m-default`) and the
/// labelled `ALT` (engine 1, mount `m-alt`), each mount resting a `q` quote. Returns each mount's
/// events, the order client ids `(default, alt)`, and the boot-2 core over the same file.
fn two_accounts(dir: &Scratch) -> (Events, Events, (OrderClientId, OrderClientId), Core) {
    let (nd, na) = (cell(), cell());
    let (ed, ea) = (Events::default(), Events::default());
    let mount = |cid: &str, account: AccountLabel, next: &NextQuote, event: &Events| {
        let mut m = spy_mount(next, event);
        m.venue = vike_model::Venue::Binance;
        m.controller_id = Some(cid.to_string());
        m.account = Some(account);
        m
    };
    let build = {
        let (nd, na, ed, ea) = (Arc::clone(&nd), Arc::clone(&na), Arc::clone(&ed), Arc::clone(&ea));
        move |open_gate: bool| {
            let mut config = config_on(
                dir,
                vec![
                    mount("m-default", AccountLabel::Default, &nd, &ed),
                    mount("m-alt", AccountLabel::parse("ALT").unwrap(), &na, &ea),
                ],
            );
            config.seed_cash = 1_000.0;
            if open_gate {
                config = open(config);
            }
            core_of(
                binance_engine("binance", 1_000.0),
                vec![(2_000.0, binance_engine("binance#ALT", 2_000.0))],
                config,
            )
        }
    };
    let mut first = build(false);
    *nd.lock().unwrap() = Some(1);
    *na.lock().unwrap() = Some(1);
    first.drive_strategy_feed_status(
        vike_model::Venue::Binance,
        "BTCUSDT".into(),
        FeedStatus::Live,
    );
    let default_order_client_id =
        first.hot.engine.client.submissions.last().expect("default quoted").order_client_id;
    let alt_order_client_id =
        first.hot.extra_engines[0].1.client.submissions.last().expect("ALT quoted").order_client_id;
    drop(first);
    (
        ed,
        ea,
        (
            vike_order_sessions::test_support::name(default_order_client_id),
            vike_order_sessions::test_support::name(alt_order_client_id),
        ),
        build(true),
    )
}

/// A runtime-mount factory whose strategies are [`QuoteSpy`]s over `next` and `events`.
fn spy_factory(next: &NextQuote, events: &Events) -> StrategyFactory {
    let (next, events) = (Arc::clone(next), Arc::clone(events));
    Box::new(move |_spec| {
        Ok((Box::new(QuoteSpy { next: Arc::clone(&next), events: Arc::clone(&events) }), None))
    })
}

/// A boot-1 core with ONE runtime mount `rt-b` that rests a `q` order, then dies; returns the order client id.
fn rest_one_on_a_runtime_mount(dir: &Scratch, next: &NextQuote, events: &Events) -> OrderClientId {
    let mut config = config_on(dir, Vec::new());
    config.strategy_factory = Some(spy_factory(next, events));
    let mut first = assembled(config);
    first.dispatch(mount_command(spec("rt-b")));
    let order_client_id = quote(&mut first, next, 1);
    drop(first);
    events.lock().unwrap().clear();
    order_client_id
}

/// A boot-2 core with NO mount yet (the runtime mount is resurrected later), gate open.
fn restart_without_the_mount(dir: &Scratch, next: &NextQuote, events: &Events) -> Core {
    let mut config = open(config_on(dir, Vec::new()));
    config.strategy_factory = Some(spy_factory(next, events));
    assembled(config)
}

/// The restored journal's last record in these restarts: before [`fill_of`]'s stamp (5).
const JOURNAL_END: i64 = 4;

/// The downtime of a boot at `NOW` (the clock these cores read) whose restore folded a journal ending at
/// [`JOURNAL_END`] (`CoreConfig::restored_downtime_ms`).
const DOWNTIME: Option<(i64, i64)> = Some((JOURNAL_END, NOW));

/// `(size, average price)` of the engine's open position, `(0, 0)` while flat (one symbol trades here).
fn open_position(core: &Core) -> (f64, f64) {
    core.hot
        .engine
        .account
        .positions
        .values()
        .find(|p| p.size != 0.0)
        .map_or((0.0, 0.0), |p| (p.size, p.average_price))
}

/// The order client ids of the fills the held `MissingFill` rows propose.
fn held_fills(core: &Core) -> Vec<OrderClientId> {
    core.cold
        .reconcile_alerts
        .values()
        .filter(|a| a.kind == ReconcileDivergenceKind::MissingFill)
        .flat_map(|a| a.proposed_events.iter())
        .filter_map(|e| match e {
            Event::Fill(f) => Some(vike_order_sessions::test_support::name(f.order_client_id)),
            _ => None,
        })
        .collect()
}

/// The two `binance` accounts of [`two_accounts`] with their venue links started at boot + `default_s` and
/// boot + `alt_s` on the books `default_book` and `alt_book` (`None`: the table could not tell), the boot's restore
/// having folded the journal through [`JOURNAL_END`]; returns the order client ids `(default, alt)` and the core.
fn two_linked_accounts(
    dir: &Scratch,
    (default_s, default_book): (i64, Option<&str>),
    (alt_s, alt_book): (i64, Option<&str>),
) -> ((OrderClientId, OrderClientId), Core) {
    let (_ed, _ea, order_client_ids, mut core) = two_accounts(dir);
    core.hot.config.restored_downtime_ms = DOWNTIME;
    let book = |b: Option<&str>| b.and_then(|b| vike_model::BookId::new("binance", b));
    core.hot.engine.venue_link_started_ms = Some(NOW + default_s * 1_000);
    core.hot.engine.venue_book = book(default_book);
    core.hot.extra_engines[0].1.venue_link_started_ms = Some(NOW + alt_s * 1_000);
    core.hot.extra_engines[0].1.venue_book = book(alt_book);
    (order_client_ids, core)
}
