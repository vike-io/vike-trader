//! Runtime-wiring tests for the held-alert STORE bound — the on-`CoreThread` half of
//! [`super::cold::recon_held`] (whose pure identity/announcement logic is unit-tested in that module).
//!
//! # The defect these gate
//!
//! `CoreThread::reconcile_reports` refreshed a held row in place only when the alert carried a
//! `vike_execution::recon::ReconAlert::dedup_key`. Everything else APPENDED a row per pass with a fresh
//! monotonic id, and nothing in this tree caps, prunes or retains `reconcile_alerts` —
//! `IndexMap::shift_remove` fires only on an operator confirm. So under
//! `VIKE_RECONCILE_POLICY=quarantine`, a divergence nothing heals grew the store forever. Measured
//! on the live production box 2026-08-25: alert id **337 at 00:00 → 815 at 06:59** (daemon up since
//! 08-24 18:24), ~65 rows/hour ≈ **1,560/day**, all describing the same TWO divergences
//! (`PositionOnlyExternal` + `MissingFill`) — each row holding its own `proposed_events` and each
//! projected into every published `CoreSnapshot` by `CoreThread::reconcile_block`.
//!
//! These drive a synchronous `CoreThread` (no OS thread) through `reconcile_reports` directly — the
//! same call `Command::ReconcileReports` makes — with the exact production shape: an un-keyed
//! `PositionOnlyExternal` whose synthesized legs re-mint their `ts`/`trade_id`/`order_client_id`
//! every pass. Zero wall-clock sleeps; the pass clock is an injected `ts`. White-box for the
//! reasons `crates/vike-core/src/runtime/tests/route_key.rs` states — `reconcile_reports`,
//! `confirm_reconcile` and the `reconcile_alerts` store are private to `super` and are precisely what is
//! under test.

use super::*;
use tracing_test::traced_test;
use vike_execution::Account;
use vike_execution::testing::RecordingClient;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::RiskGate;

// The runtime's shared white-box assembly; this file's own bybit/`1_000` engine is built below.
use crate::runtime::NoteCoreReconId;
use crate::runtime::test_support::{core_of, error_at, said_recon, uint_at};
use vike_errors::ErrorCode;
use vike_execution::ExecutionClient;
use vike_execution::testing::figure;

const VENUE: Venue = Venue::Bybit;
/// bybit's linear perpetual (decision 0290's user name; the bare `BTCUSDT` is the spot pair), whose balance is wallet cash.
const SYMBOL: &str = "BTCUSDT.P";
/// One reconcile pass's worth of clock (the `VIKE_RECONCILE_INTERVAL_MS` default).
const PASS_MS: i64 = 60_000;

/// A single-venue synchronous core. The `Account` is labelled with the canonical venue because
/// `Account::apply_fill` refuses a fill whose `venue` is not `self.venue`, and a reconcile pass's synthesized
/// legs carry the venue off the venue's own position report.
fn core() -> CoreThread<RecordingClient<OrderSessions>> {
    let mut engine = Engine::new(
        Account::new(1_000.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        SYMBOL,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    core_of(engine, Vec::new(), CoreConfig::default())
}

/// A venue position row with NO local counterpart ⇒ `diff` emits `PositionOnlyExternal`, which
/// `resolve` holds UN-KEYED (`dedup_key: None`) with synthesized
/// position legs. The the CI box divergence, exactly.
fn position(symbol: &str, qty: f64, ts: i64) -> vike_model::PositionStatusReport {
    vike_model::PositionStatusReport {
        venue: VENUE,
        symbol: symbol.into(),
        position_side: vike_model::events::PositionSide::Both,
        qty,
        average_price: 100.0,
        timestamp: ts,
        margin_mode: Default::default(),
        isolated_margin: None,
        delta: None,
        collateral_rate: None,
    }
}

/// One pass's reports under the `quarantine` policy the CI box runs (`default: Quarantine`, empty
/// `per_kind` — nothing folds, everything is held for an operator).
fn pass(positions: Vec<vike_model::PositionStatusReport>) -> ReconcileReports {
    ReconcileReports {
        venue: VENUE,
        since: 0,
        orders: Vec::new(),
        fills: Vec::new(),
        positions,
        policy: vike_execution::recon::ReconcilePolicy {
            default: vike_execution::recon::ReconcileMode::Quarantine,
            ..Default::default()
        },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }
}

/// `reports` as TWO passes in a row, the way a divergence reaches the held store (decision 0043 as amended
/// 2026-11-21, `vike_execution::recon::persist`): the first pass only starts its streak and says nothing.
fn hold(c: &mut CoreThread<RecordingClient<OrderSessions>>, reports: ReconcileReports) {
    c.reconcile_reports(reports.clone());
    c.reconcile_reports(reports);
}

/// Signed `BOTH` size the engine holds for `symbol`.
fn held_quantity(core: &CoreThread<RecordingClient<OrderSessions>>, symbol: &str) -> f64 {
    crate::runtime::test_support::held_at(core, 0, VENUE.word(), symbol)
}

/// Overwrite the engine's signed `BOTH` size for `symbol` — a stand-in for "a fill landed since".
fn set_local_quantity(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    symbol: &str,
    qty: f64,
) {
    core.engine_mut(0)
        .account
        .positions
        .get_mut(&(
            vike_model::InstrumentKey::new(VENUE, symbol),
            vike_model::events::PositionSide::Both,
        ))
        .expect("the engine holds the position")
        .size = qty;
}

/// A held row announced, new or refreshed (the notes that opened `RECON alert`).
const ALERT: [NoteCoreReconId; 2] = [NoteCoreReconId::AlertHeld, NoteCoreReconId::AlertRefreshed];
/// A cash move folded (the notes that said `absorbed`).
const ABSORBED: [NoteCoreReconId; 3] = [
    NoteCoreReconId::BalanceAbsorbed,
    NoteCoreReconId::BalanceAbsorbedDeposit,
    NoteCoreReconId::BalanceAbsorbedLeftOut,
];
/// A held row cleared (the notes that opened `RECON cleared`).
const CLEARED: [NoteCoreReconId; 2] =
    [NoteCoreReconId::ClearedNotRaised, NoteCoreReconId::ClearedFillFolded];

/// How many recent-events ring notes announce a row of the held-alert store.
fn reconcile_notes<C: ExecutionClient>(core: &CoreThread<C>) -> usize {
    said_recon(core, &ALERT).len()
}

/// Whether the ring says the reconcile note `id` of the held row (the confirm id) `row`: every such note carries the
/// row's id as its first param.
fn said_on_row<C: ExecutionClient>(c: &CoreThread<C>, id: NoteCoreReconId, row: u64) -> bool {
    said_recon(c, &[id]).iter().any(|note| uint_at(note, 0) == Some(row))
}

/// Why the ring says the confirm of `row` was REFUSED (`NoteCoreRecon::ConfirmRefused`'s `why`), if it says so.
fn refused_why<C: ExecutionClient>(c: &CoreThread<C>, row: u64) -> Option<ErrorCode> {
    let refused = said_recon(c, &[NoteCoreReconId::ConfirmRefused]);
    refused.iter().find(|note| uint_at(note, 0) == Some(row)).and_then(|note| error_at(note, 2))
}

/// What the ring's confirm notes say the fold did beside what its row proposed (their `outcome`), oldest first.
fn confirm_outcomes<C: ExecutionClient>(c: &CoreThread<C>) -> Vec<ErrorCode> {
    let with =
        [NoteCoreReconId::ConfirmAppliedWith, NoteCoreReconId::ConfirmAppliedReregisteredWith];
    let notes = said_recon(c, &with);
    notes
        .iter()
        .filter_map(|note| (0..note.params().len()).find_map(|at| error_at(note, at)))
        .collect()
}

/// Whether a confirm's fold said `outcome` of the local `symbol` (an orphan dropped or shrunk).
fn confirm_said<C: ExecutionClient>(
    c: &CoreThread<C>,
    outcome: crate::runtime::NoteCoreReconOutcomeId,
    symbol: &str,
) -> bool {
    let id = crate::runtime::test_support::word_id(outcome.word());
    let symbol_of = |o: &ErrorCode| crate::runtime::test_support::text_at(o, 0);
    confirm_outcomes(c).iter().any(|o| o.id == id && symbol_of(o).as_deref() == Some(symbol))
}

/// The fill counts of the ring's `RECON booked` notes, oldest first.
fn booked<C: ExecutionClient>(c: &CoreThread<C>) -> Vec<u64> {
    let notes = crate::runtime::test_support::booked_own_fills(c);
    notes.iter().filter_map(|note| uint_at(note, 0)).collect()
}

fn count(lines: &[&str], needle: &str) -> usize {
    lines.iter().filter(|l| l.contains(needle)).count()
}

/// Advance the core clock and run one pass, the way a live interval pass arrives: the announcer
/// reads `engine.now_ms`, so a test that left it at zero could never reach the periodic cadence.
fn tick(c: &mut CoreThread<RecordingClient<OrderSessions>>, ts: i64, reports: ReconcileReports) {
    c.hot.engine.now_ms = ts;
    c.reconcile_reports(reports);
}

/// [`tick`] twice at `ts`: two passes in a row, as [`hold`].
fn tick_held(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    ts: i64,
    reports: ReconcileReports,
) {
    tick(c, ts, reports.clone());
    tick(c, ts, reports);
}

/// `crate::runtime::cold::recon_held`'s `warn_newly_held` message — the anchor for the WARN count.
const HELD_LINE: &str = "reconcile divergence HELD";
/// The folded crossing's `tracing::warn!` message prefix.
const ABSORBED_LINE: &str = "cash reconcile ABSORBED";

/// Lines carrying `needle` that were emitted at `level` (the fmt layer prints `WARN`/`ERROR`).
fn count_at(lines: &[&str], level: &str, needle: &str) -> usize {
    lines.iter().filter(|l| l.contains(needle) && l.contains(level)).count()
}

/// The held-alert store's confirm ids, in insertion order.
fn alert_ids(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<u64> {
    c.cold.reconcile_alerts.keys().copied().collect()
}

/// A pass reporting only `balance`, with cash reconcile ON, under the policy an operator NAMES.
fn balance_pass(policy: &str, balance: f64) -> ReconcileReports {
    ReconcileReports {
        policy: vike_execution::recon::ReconcilePolicy::of(
            vike_model::ReconcilePolicyName::from_word(policy)
                .expect("an operator-nameable policy"),
        ),
        balance: Some(balance),
        reconcile_balance: true,
        ..pass(Vec::new())
    }
}

/// Hold 0.5 BTC @ 100 in the book (confirming the external-position row), and return the figures a
/// no-PnL close must leave alone: `(balance, realized, fees, closed trades)`.
fn seed_half_btc(c: &mut CoreThread<RecordingClient<OrderSessions>>) -> (f64, f64, f64, usize) {
    hold(c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(id);
    assert_eq!(held_quantity(c, SYMBOL), 0.5, "PREMISE: local holds it");
    let a = &c.engine(0).account;
    (a.balance, a.realized_pnl, a.commissions_paid, a.closed_pnls.len())
}

/// The id of the held row of `kind`.
fn held_id_of(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    kind: ReconcileDivergenceKind,
) -> Option<u64> {
    c.cold.reconcile_alerts.iter().find(|(_, h)| h.kind == kind).map(|(&id, _)| id)
}

/// A bare external fill on `VENUE`/`SYMBOL` (no order client id): the shape of a position's closing fill that
/// reaches the book after the pass whose cash already carried it.
fn bare_fill(tid: &str, side: i32, qty: f64, px: f64) -> vike_model::events::Event {
    vike_model::events::Event::Fill(vike_model::events::FillEvent {
        trade_id: vike_model::events::TradeId::new(tid).expect("a non-empty trade id"),
        order_client_id: Default::default(),
        venue: VENUE,
        symbol: SYMBOL.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: vike_model::events::LiquiditySide::Taker,
        timestamp: 1,
        mark_price: Some(px),
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// A venue fill on `VENUE`/`SYMBOL` the book never folded, of an order no order client id names: a `MissingFill`
/// `quarantine` holds, and a row no pass clears by absence (`reconcile_pass`'s module doc).
fn missed_fill(trade_id: &'static str) -> vike_model::FillReport {
    vike_model::FillReport {
        venue: VENUE,
        symbol: SYMBOL.into(),
        trade_id: trade_id.into(),
        venue_order_id: "v9".into(),
        order_client_id: None,
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Taker,
        timestamp: 5,
    }
}

/// An on-demand symbol a pass's client was NOT told about (`ReconcileReports::admitted_symbols`).
const ETH: &str = "ETHUSDT.P";

/// Admit [`ETH`] on demand, so a pass that does not name it leaves it unread.
fn admit_eth(c: &mut CoreThread<RecordingClient<OrderSessions>>) {
    admit(c, VENUE, ETH);
}

/// Admit `symbol` on demand on `venue`'s sole account, so a pass that does not name it leaves it unread.
fn admit(c: &mut CoreThread<RecordingClient<OrderSessions>>, venue: Venue, symbol: &str) {
    let outcome = c.hot.engine.admit_symbol(&vike_execution::SymbolAdmission {
        route_key: vike_execution::testing::account_key(venue.word()),
        symbol: symbol.into(),
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.01),
            lot_size: Some(0.001),
            ..Default::default()
        },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    });
    assert!(matches!(outcome, vike_execution::AdmitOutcome::Admitted), "{outcome:?}");
}

/// `reports` from a client told [`ETH`] (`true`) or not (`false`).
fn told_eth(told: bool, reports: ReconcileReports) -> ReconcileReports {
    let admitted = if told { vec![ETH.to_string()] } else { Vec::new() };
    ReconcileReports { admitted_symbols: Some(admitted), ..reports }
}

/// A pass under the policy an operator NAMES, reporting cash `cash` beside `positions`.
fn cash_pass(
    policy: &str,
    cash: f64,
    positions: Vec<vike_model::PositionStatusReport>,
) -> ReconcileReports {
    ReconcileReports { positions, ..balance_pass(policy, cash) }
}

/// A core whose cash is synced to 9_999 by the FIRST pass (the anchor every later pass diffs).
fn synced_core(policy: &str) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core();
    tick(&mut c, 1_000, balance_pass(policy, 9_999.0));
    assert_eq!(c.engine(0).account.balance, 9_999.0, "PREMISE: the first sync adopted the figure");
    c
}

/// The ring notes that say a cash move was folded.
fn absorbed_notes(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<ErrorCode> {
    said_recon(c, &ABSORBED)
}

/// The held kinds, sorted (`ReconcileDivergenceKind` orders by declaration).
fn held_kinds(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<ReconcileDivergenceKind> {
    let mut kinds: Vec<ReconcileDivergenceKind> =
        c.cold.reconcile_alerts.values().map(|h| h.kind).collect();
    kinds.sort();
    kinds
}

#[path = "recon_held/unfolded_cash.rs"]
mod unfolded_cash;

#[path = "recon_held/terms_and_late_fills.rs"]
mod terms_and_late_fills;

#[path = "recon_held/ext_ids.rs"]
mod ext_ids;

#[path = "recon_held/persist.rs"]
mod persist;

#[path = "recon_held/one_row_per_divergence.rs"]
#[cfg(test)]
mod one_row_per_divergence;

#[path = "recon_held/log_lines.rs"]
#[cfg(test)]
mod log_lines;

#[path = "recon_held/operator_confirm.rs"]
#[cfg(test)]
mod operator_confirm;

#[path = "recon_held/freshness.rs"]
#[cfg(test)]
mod freshness;

#[path = "recon_held/deposits.rs"]
#[cfg(test)]
mod deposits;

#[path = "recon_held/paid_holdings.rs"]
#[cfg(test)]
mod paid_holdings;

#[path = "recon_held/paid_read.rs"]
#[cfg(test)]
mod paid_read;
