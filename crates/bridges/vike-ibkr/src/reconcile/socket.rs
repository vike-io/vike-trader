//! IBKR's SOCKET `ReconcileClient` — the report seam (`vike_execution::recon::ReconcileClient`) over the ibapi
//! TWS protocol, on the SAME IB Gateway the socket exec dials, under its OWN API client id
//! (`crate::config::IbkrConfig::reconcile_client_id`, the account's `RECON_CLIENT_ID` field, default
//! `client_id + 2`). Decision 0140 (`docs/decisions/0140-ibkr-rides-one-session-one-product-one-tier.md`):
//! reconcile rides the exec's own product, so a socket start never opens a Client Portal session
//! beside its IB Gateway one. Extra API client ids on one gateway are ONE login, not a second
//! session. The cpapi twin is `crate::reconcile::cpapi::ReconcileClientIbkrCpapi`; `crate::adapter`'s `start_with`
//! picks between them by `config.backend`.
//!
//! ## Why its own client id, not the exec's `Client`
//!
//! The executions replay fans onto the exec's global order-update stream
//! (`crate::transport::socket::IbkrTransportSocket`'s `request_executions` doc), so reading reports
//! through the exec connection would feed the exec pump rows it did not ask for. A separate
//! connection keeps the two apart.
//!
//! ## What each fetch reads (per-symbol, conId-filtered, like the cpapi client)
//!
//! One client per (account, user name: `AAPL`, read through its kept row as the exec reads it,
//! `crate::instrument::contract::contract_of_user_name`). The conId is resolved ONCE at
//! [`ReconcileClientIbkrSocket::connect`] through `contract_details` on the exact contract the exec
//! places (`crate::transport::socket::build_contract`). That request carries the expiry, so this
//! client CAN pin a future (the cpapi one refuses: `IbkrContract::conid_search_is_ambiguous`).
//! An answer naming more than one conId is refused, never picked from.
//!
//! ## Admitted symbols (any-symbol, decision 0173)
//!
//! [`ReconcileClient::admit_symbol`] tells the client each symbol the account's engine was admitted on demand.
//! The three wire reads are account-wide, so a pass still makes ONE of each and parses it per instrument
//! ([`plan_targets`]: the mounted conId first, then each admitted symbol pinned to its conId on first use by
//! a bounded `contract_details`; [`order_reports_for`], [`fill_reports_for`], [`position_reports_for`]), and a
//! symbol that cannot be pinned FAILS the whole fetch (the restore planner reads an order a successful report
//! lacks as gone). With nothing admitted a pass reads exactly what it always read. The balance seed stays the
//! mounted contract's currency.
//!
//! ## The account is CHECKED, never assumed
//!
//! One IB Gateway login can hold several accounts, and every read below answers for all of them.
//! So `connect` refuses unless `config.account` is one of the login's `managed_accounts`
//! ([`require_managed_account`]), and the positions parser refuses a non-empty read in which the
//! account never appears ([`parse_socket_position_reports`]): a wrong `ACCOUNT` must never produce
//! a complete-looking FLAT report. The exec stamps the same account on every order it places
//! (`crate::transport::socket::build_order`), so on a multi-account login the two target one
//! account.
//!
//! - orders: `all_open_orders` (every API client's and TWS's open orders), filtered to the account
//!   and the conId; the `OrderStatus` rows are joined to their `OpenOrder` by `permId`.
//! - fills: `executions` filtered to the EXEC client id (server-side AND by the parser, which reads
//!   each row's `client_id`), the account and the conId; commissions joined by `execution_id`.
//! - positions: `positions` up to its `End`, filtered to the account and the conId. An
//!   absent symbol gets the FLAT zero row (`crate::reconcile::cpapi::parse_position_reports`' contract)
//!   — only when the read is empty or carries the account.
//! - balance: `account_summary` with the `$LEDGER:ALL` tag, the `CashBalance` row (CASH, not
//!   equity) in the contract's currency; the `BASE` block only when it declares the contract's
//!   currency as the base ([`parse_socket_balance`]), else no seed; the rows are read under the stamp the Gateway
//!   puts on them, `All`, and only on a login that manages just this account ([`ledger_account_for`]).
//!   **One subscription, kept** (`crate::reconcile::summary`'s module doc): it is NOT requested per pass, the pass
//!   reads its cache.
//!
//! Every fetch is bounded by [`READ_DEADLINE`]; a read that does not reach its end in time is an
//! `Err`, never a partial answer: a short list would look like orders or positions the venue no
//! longer holds.
//!
//! ## The connection is REPLACED when its summary allowance is spent (A33)
//!
//! The Gateway lets one SESSION (one TCP connection) make two `reqAccountSummary` requests in all, a cancelled one
//! included (`crate::reconcile::summary`), so a connection that has made both can never serve a balance again. This
//! client used to hold its `Client` for life and wait for the adapter to be rebuilt; it now replaces the whole
//! connection (`ReconcileLink`: the `Client` and the feed kept on it) itself: the pass that finds the feed spent
//! (`LedgerBalance::spent`) closes the old client (IB refuses a second client under an id in use, error 326), dials
//! a new one through the gate's turn (`gate_for`'s `dial`: after the previous dial, spaced by `CONNECT_GAP`) and
//! swaps it in, and the NEXT pass opens the new session's first request. The order half of the venue is untouched:
//! the exec and the data connections are other clients, and the mounted conId and the symbols resolved so far are
//! kept. The re-dial is paced (`Pace`): a minute after one that worked, and 1, 2, then 5 minutes after one that
//! failed; it is not made while the gate's rebuild schedule of a lost gateway link is armed
//! (`GatewayGate::permit_data`); a failed one leaves the client without a
//! connection, and every read says so (`LOST_WORDS`) until the schedule allows the next dial. Not measured
//! against a gateway (the attended paper-session proof is open item B04).
//!
//! Statuses go through the one IB-status classifier the cpapi client uses
//! (`crate::reconcile::cpapi::normalize_order_status`), so both backends read a status alike.
//!
//! ## ⚠ Unverified against a gateway
//!
//! Every parser here is pinned offline over CONSTRUCTED ibapi rows
//! (`crates/bridges/vike-ibkr/tests/ibkr_socket_reconcile_parse.rs`). Nothing has run against a gateway
//! yet; the vehicle is the read-only `crates/bridges/vike-ibkr/tests/ibkr_smokes/ibkr_socket_reconcile_smoke.rs`.
//! Three things only that run (or a fill) can settle (item 2 has been):
//!
//! 1. **Whose executions a non-master client id sees.** IB may answer `reqExecutions` with only the
//!    ASKING client's executions unless it is the Gateway's Master API client id. Then this client
//!    (id `client_id + 2`) sees none of the exec client's fills, and `fetch_fill_reports` is
//!    quietly empty. [`ReconcileClientIbkrSocket::executions_by_client_id`] asks with NO client filter
//!    and counts the rows per client id, so a smoke run after a fill shows directly whether the
//!    exec client's rows are visible. If they are not, the fix is the Gateway's Master API client
//!    id setting (decision 0140's "What would reopen this").
//! 2. **The `$LEDGER` tag names: OBSERVED 2026-10-20** (the ladder probe on the demo login: the raw bytes of 50 rows,
//!    decoded). `CashBalance` and `Currency` are the right tags, in the currencies `USD` and `BASE`. ⚠ EVERY row is
//!    stamped with the account `All` (the group the request names, `crate::reconcile::summary`'s `LEDGER_GROUP`), never the
//!    account's number: read under `config.account`, no row matched and every pass answered "not reported" with no error,
//!    so the engine never adopted the venue's cash. [`LedgerBalance`] reads the rows under the stamp
//!    [`ledger_account_for`] picks: `All` when the login manages only this account (IB's page says it sums the ledger
//!    over every account of the login; not a measurement here), then the account's own number; a several-account login
//!    reads only its own number, so it stays unreported. This number becomes the BALANCE seed under `quarantine`. NOT
//!    verified: that the demo login manages only its own account, that any login stamps its rows with the account's
//!    own number, and that a one-account login other than the demo one stamps `All` too.
//! 3. **The fill time.** `Execution.time` is a preformatted string whose timezone has never been
//!    seen (`crate::transport::socket`'s module doc). A fill report is stamped with the READ time,
//!    the same receive-time convention the exec path uses for `FillEvent.ts`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ibapi::accounts::{AccountSummary, Position, PositionUpdate};
use ibapi::client::blocking::Client;
use ibapi::contracts::ContractDetails;
use ibapi::orders::{Action, ExecutionFilter, ExecutionSide, Executions, Liquidity, Orders};
use ibapi::subscriptions::SubscriptionItem;
use vike_bridge_core::reconcile_admitted::ReconcileAdmittedSymbols;
use vike_execution::recon::{ReconcileClient, ReconcileFetchError};
use vike_model::events::{LiquiditySide, PositionSide, TradeId};
use vike_model::{FillReport, OrderStatusReport, OrderType, PositionStatusReport};
use vike_order_sessions::OrderSessions;
use vike_venues::IbkrBackend;

use crate::config::IbkrConfig;
use crate::feed::price::redial::backoff;
use crate::instrument::contract::{SecType, contract_of_user_name};
use crate::reconcile::cpapi::{VENUE, normalize_order_status, normalize_order_type};
use crate::reconcile::summary::{LEDGER_GROUP, SummaryFeed, SummaryGateway, SummaryGatewayClient};
use crate::refusals::RefusalIbkrRead;
use crate::transport::error_codes::IbkrError;
use crate::transport::gateway_gate::gate_for;
use crate::transport::socket::{OPEN_DEADLINE, bounded, build_contract, order_type_code};

mod client;

/// How long one report read may take, end to end. A read past it is an `Err`, never a partial list.
pub const READ_DEADLINE: Duration = Duration::from_secs(10);

/// How long closing the spent connection may take before the re-dial goes on without waiting for it (the thread that
/// closes it is counted in the gate, which makes the dial wait for it for a few seconds more).
const CLOSE_DEADLINE: Duration = Duration::from_secs(5);

/// How long after a re-dial that WORKED the next one waits: a session that spends its two requests at once (two
/// `[1101]` in a row) must not turn the Gateway's socket into a loop.
const REDIAL_GAP: Duration = Duration::from_secs(60);

/// The words of a read made while the reconcile connection is closed and its re-dial has not worked: the same for
/// every such read, so the node's edge-triggered failure line is said once. The last dial error follows it.
const LOST_WORDS: &str = "ibkr reconcile: this client's connection was closed to begin a new account-summary session and \
                          its re-dial has not worked yet; it is retried on a spaced schedule (1, 2, then 5 minutes), \
                          or turn account.active off and on to rebuild the adapter";

/// The ledger row that is the account's cash in one currency.
const CASH_BALANCE: &str = "CashBalance";

// --- the bounded read --------------------------------------------------------------------------

/// How a subscription says it is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EndsBy {
    /// The stream closes (`all_open_orders`' `OpenOrderEnd`, `executions`' `ExecutionDataEnd`).
    Close,
    /// A data item marks the end (the positions' `End`, the summary's `End`); a close before it is a fault.
    Marker,
}

/// Drain one ibapi subscription into a list, bounded by `deadline`. `next` is the subscription's
/// `next_timeout`; `is_end` names the end-marker item (never included) for [`EndsBy::Marker`].
/// A notice is logged and skipped (the stream stays open, as ibapi documents). An error, a timeout,
/// or a close before the marker is an `Err` naming `what`: the reconcile engine must never read
/// a list that stopped early as the venue's whole answer.
pub(crate) fn drain<T>(
    mut next: impl FnMut(Duration) -> Option<Result<SubscriptionItem<T>, ibapi::Error>>,
    deadline: Duration,
    what: &str,
    ends_by: EndsBy,
    is_end: impl Fn(&T) -> bool,
) -> Result<Vec<T>, RefusalIbkrRead> {
    let start = Instant::now();
    let mut out = Vec::new();
    let no_end = || RefusalIbkrRead::NoEnd { what: what.to_string(), deadline };
    loop {
        let remaining = deadline.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(no_end());
        }
        match next(remaining) {
            Some(Ok(SubscriptionItem::Data(item))) => {
                if ends_by == EndsBy::Marker && is_end(&item) {
                    return Ok(out);
                }
                out.push(item);
            }
            Some(Ok(SubscriptionItem::Notice(n))) => {
                tracing::debug!(target: "vike_ibkr::reconcile", what, code = n.code, "notice: {}", n.message);
            }
            // ibapi 6 yields a gap only on an async lag or a `resubscribing` stream: never on these reads.
            Some(Ok(SubscriptionItem::Gap(gap))) => {
                tracing::debug!(target: "vike_ibkr::reconcile", what, "gap: {gap}");
            }
            Some(Err(e)) => {
                return Err(RefusalIbkrRead::Failed { what: what.to_string(), why: e.to_string() });
            }
            None => {
                return match ends_by {
                    EndsBy::Close if start.elapsed() < deadline => Ok(out),
                    EndsBy::Close => Err(no_end()),
                    EndsBy::Marker => {
                        Err(RefusalIbkrRead::CutBeforeMarker { what: what.to_string() })
                    }
                };
            }
        }
    }
}

// --- pure parsers (over constructed ibapi rows — the fixture-tested units) ----------------------

/// The ONE conId `contract_details` names for the contract. Rows that repeat one conId (a SMART
/// equity answered per exchange) are one contract; two DIFFERENT conIds are refused, never picked
/// from, because every report row is filtered to this id and `PositionDrift` is the kind `hybrid`
/// auto-applies. An empty answer is refused too.
pub fn resolve_conid(details: &[ContractDetails], symbol: &str) -> Result<i32, String> {
    let mut ids: Vec<i32> =
        details.iter().map(|d| d.contract.contract_id).filter(|id| *id != 0).collect();
    ids.sort_unstable();
    ids.dedup();
    match ids.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("IBKR contract_details named no conId for {symbol}")),
        many => Err(format!(
            "IBKR contract_details named {} contracts for {symbol} ({many:?}); reconcile pins \
             exactly one, so this venue-symbol stays unreconciled",
            many.len()
        )),
    }
}

/// Whether a row's account is this client's. An empty account on the row is accepted (IB fills it
/// for every report this client reads; a blank one says nothing against it).
fn same_account(row: &str, account: &str) -> bool {
    row.is_empty() || row == account
}

/// The join key of an open order and its status: IB's `permId`, unique per order across every
/// API client (an `order_id` is only unique per client), falling back to the order id when IB sent
/// no permId.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OrderKey {
    Perm(i64),
    Id(i32),
}

fn order_key(perm_id: i64, order_id: i32) -> OrderKey {
    if perm_id != 0 { OrderKey::Perm(perm_id) } else { OrderKey::Id(order_id) }
}

/// `all_open_orders` rows → `OrderStatusReport`, filtered to `account` and `conid`, stamped with
/// the canonical `symbol`. Each `OpenOrder` is one report; its `OrderStatus` (joined by permId,
/// the last one wins) supplies the status, filled quantity and average price, else the
/// `OpenOrder`'s own `order_state.status` with nothing filled. `order.order_id` → `venue_order_id` (the
/// number the exec path binds, `crate::execution::event_mapper`); `order_ref` → `order_client_id`, parsed into
/// `sessions` (the host's order table, `AdapterInputs::order_sessions`: the report carries its key);
/// `Buy` → +1 and every sell action → -1. An `OrderStatus` with no `OpenOrder` cannot be tied to a
/// contract and is not reported. `ts` is `0`: the rows carry no time. The order type is
/// [`socket_order_type`]'s, the terms [`socket_order_terms`]'.
pub fn parse_socket_order_reports(
    rows: &[Orders],
    account: &str,
    conid: i32,
    symbol: &str,
    sessions: &OrderSessions,
) -> Vec<OrderStatusReport> {
    let mut status = HashMap::new();
    for row in rows {
        if let Orders::OrderStatus(s) = row {
            status.insert(order_key(s.perm_id, s.order_id), s);
        }
    }
    rows.iter()
        .filter_map(|row| match row {
            Orders::OpenOrder(od) => Some(od),
            Orders::OrderStatus(_) => None,
        })
        .filter(|od| od.contract.contract_id == conid && same_account(&od.order.account, account))
        .map(|od| {
            let joined = status.get(&order_key(od.order.perm_id, od.order.order_id));
            let (raw, filled, remaining, avg_px) = match joined {
                Some(s) => (
                    s.status.as_str(),
                    s.filled,
                    Some(s.remaining),
                    s.average_fill_price.unwrap_or(0.0),
                ),
                None => (od.order_state.status.as_str(), 0.0, None, 0.0),
            };
            let qty = if od.order.total_quantity > 0.0 {
                od.order.total_quantity
            } else {
                remaining.map_or(0.0, |r| filled + r)
            };
            let (price, trigger_price, trail, trail_percent) = socket_order_terms(&od.order);
            OrderStatusReport {
                venue: VENUE,
                symbol: symbol.into(),
                venue_order_id: od.order.order_id.to_string().into(),
                order_client_id: Some(od.order.order_ref.as_str())
                    .filter(|r| !r.is_empty())
                    .map(|r| sessions.parse(r)),
                side: if matches!(od.order.action, Action::Buy) { 1 } else { -1 },
                order_type: socket_order_type(order_type_code(od.order.order_type.as_ref())),
                qty,
                filled_qty: filled,
                average_price: avg_px,
                status: normalize_order_status(raw, filled),
                timestamp: 0,
                price,
                trigger_price,
                trail,
                trail_percent,
            }
        })
        .collect()
}

/// The terms an open order's row STATES, in `OrderRequest`'s meaning, as `(price, trigger_price, trail,
/// trail_percent)`: `crate::execution::order::map_order_request` read back by the row's TWS code.
/// - `lmtPrice` is the limit of `LMT`, `LOC`, `STP LMT` and `LIT` only. IB echoes the unset `lmtPrice` of a code with no
///   limit as 0 (`crate::transport::socket`'s `has_no_limit`), and the limit of a `TRAIL LIMIT`, a `TRAIL LIT` and an
///   `MTL` is the venue's (off the moving stop, or the first fill), which a vike trailing or market-to-limit order never
///   states. A code that has two prices states both or neither: a take-profit with a trigger alone is a market-if-touched.
/// - `auxPrice` is the trigger of `STP`, `STP LMT`, `MIT` and `LIT`, and the trail AMOUNT of the four trailing codes unless
///   the row trails by `trailingPercent`, which is then the trail, as a percent.
/// - Never stated: `trailStopPrice` (the MOVING stop), a trailing order's activation (a price condition on the order, not
///   read here), a peg's offset (`auxPrice` in IB's sign), and every term of a code this bridge does not build.
///
/// A figure that is not finite and above zero is not stated (ibapi already reads IB's unset `f64::MAX` as none).
fn socket_order_terms(
    order: &ibapi::orders::Order,
) -> (Option<f64>, Option<f64>, Option<f64>, Option<f64>) {
    let stated = |v: Option<f64>| v.filter(|v| v.is_finite() && *v > 0.0);
    let (limit, aux) = (stated(order.limit_price), stated(order.aux_price));
    let percent = stated(order.trailing_percent);
    match order_type_code(order.order_type.as_ref()).to_ascii_uppercase().as_str() {
        "LMT" | "LOC" => (limit, None, None, None),
        "STP" | "MIT" => (None, aux, None, None),
        "STP LMT" | "LIT" if limit.is_some() && aux.is_some() => (limit, aux, None, None),
        "TRAIL" | "TRAIL LIMIT" | "TRAIL MIT" | "TRAIL LIT" => {
            (None, None, aux.filter(|_| percent.is_none()), percent)
        }
        _ => (None, None, None, None),
    }
}

/// An open order's TWS order type as a vike kind: the trailing if-touched pair only the socket builds
/// (`TRAIL MIT`, `TRAIL LIT`: `crate::execution::order`'s module doc) is a `trailing_take_profit`, every other code
/// [`normalize_order_type`]'s. A percent trail is the same code with `trailingPercent` in place of the
/// amount, so it reads as its kind (the percent is a term: [`socket_order_terms`]).
fn socket_order_type(raw: &str) -> OrderType {
    if raw.eq_ignore_ascii_case("TRAIL MIT") || raw.eq_ignore_ascii_case("TRAIL LIT") {
        OrderType::TrailingTakeProfit
    } else {
        normalize_order_type(raw)
    }
}

/// `executions` rows → `FillReport`, filtered to the EXEC client's id (`execution_client_id`, each row's
/// `client_id`), `account` and `conid`, stamped with the canonical `symbol`. `execution_id` →
/// `trade_id`; `order_id` → `venue_order_id`; `order_ref` → `order_client_id`, parsed into `sessions` (as
/// [`parse_socket_order_reports`]); `Bought` → +1;
/// `shares`/`price` → qty/px; the commission is the `CommissionAndFeesReport` with the same
/// `execution_id` (either order), else `0.0` in the contract's currency, the cpapi parser's
/// best-effort default. `last_liquidity` → maker/taker when IB said. `ts` is `read_ms` (module doc).
///
/// A row with no `execution_id` is SKIPPED, for the reason `crate::reconcile::cpapi::parse_fill_reports`
/// gives: an id-less report cannot match `seen_trade_ids`, so it would manufacture a `MissingFill`
/// that `hybrid` auto-applies. So is a row with no quantity or no price
/// (`vike_bridge_core::event_map::fill_report_is_bookable`): ibapi reads an empty field as `0.0`, and a fill row of
/// our order is what reconcile books or holds for an operator.
pub fn parse_socket_fill_reports(
    rows: &[Executions],
    execution_client_id: i32,
    account: &str,
    conid: i32,
    symbol: &str,
    read_ms: i64,
    sessions: &OrderSessions,
) -> Vec<FillReport> {
    let mut commissions = HashMap::new();
    for row in rows {
        if let Executions::CommissionAndFeesReport(c) = row {
            commissions.insert(c.execution_id.as_str(), c);
        }
    }
    let mut skipped = 0usize;
    let out: Vec<FillReport> = rows
        .iter()
        .filter_map(|row| match row {
            Executions::ExecutionData(ed) => Some(ed),
            Executions::CommissionAndFeesReport(_) => None,
        })
        .filter(|ed| {
            ed.execution.client_id == execution_client_id
                && ed.contract.contract_id == conid
                && same_account(&ed.execution.account, account)
        })
        .filter_map(|ed| {
            let e = &ed.execution;
            let Ok(trade_id) = TradeId::new(&e.execution_id) else {
                skipped += 1;
                return None;
            };
            let report = commissions.get(e.execution_id.as_str());
            let commission_asset = vike_model::Asset::from_word(
                report
                    .map(|c| c.currency.as_str())
                    .filter(|c| !c.is_empty())
                    .unwrap_or(ed.contract.currency.0.as_str()),
            );
            Some(FillReport {
                venue: VENUE,
                symbol: symbol.into(),
                trade_id,
                venue_order_id: e.order_id.to_string().into(),
                order_client_id: Some(e.order_ref.as_str())
                    .filter(|r| !r.is_empty())
                    .map(|r| sessions.parse(r)),
                side: if matches!(e.side, ExecutionSide::Bought) { 1 } else { -1 },
                last_qty: e.shares,
                last_price: e.price,
                commission: report.map_or(0.0, |c| c.commission_and_fees),
                commission_asset,
                liquidity_side: match e.last_liquidity {
                    Liquidity::AddedLiquidity => LiquiditySide::Maker,
                    Liquidity::RemovedLiquidity => LiquiditySide::Taker,
                    _ => LiquiditySide::Unknown,
                },
                timestamp: read_ms,
            })
            // ibapi reads an empty `shares`/`price` as 0.0: refused, never a fill of our order at 0 (the cpapi twin's check)
            .filter(vike_bridge_core::event_map::fill_report_is_bookable)
        })
        .collect();
    if skipped > 0 {
        tracing::warn!(
            venue = VENUE.word(),
            skipped,
            conid,
            "reconcile executions rows carry no `execution_id` — skipped; an id-less FillReport \
             cannot match `seen_trade_ids` and would manufacture a MissingFill divergence"
        );
    }
    out
}

/// `positions` rows → `PositionStatusReport`, filtered to `account` (exactly: a row must NAME it)
/// and `conid`, stamped with the canonical `symbol`. `position` is signed (net, one-way:
/// `PositionSide::Both`, as the cpapi parser reads it). `average_cost` is per CONTRACT, so it is
/// divided by the contract's multiplier when the row states one above zero (an option's cost is the
/// premium times 100).
///
/// When NO row matches, the answer is the FLAT zero row — the reconcile diff needs the row present
/// to see a stale local position the venue has closed (`crate::reconcile::cpapi::parse_position_reports`)
/// — but ONLY when that absence is believable: the read is empty (the login holds no position
/// anywhere), or some row carries `account`. A NON-empty read in which `account` never appears is
/// an `Err`: that is the shape of a wrong `ACCOUNT` (or a login that does not hold it), and a
/// synthesized flat would hand the diff a complete-looking report for an account nobody read. The
/// cost is a multi-account login whose configured account is flat while another holds positions:
/// it stays unreconciled (an `Err` each pass), never wrongly flat.
pub fn parse_socket_position_reports(
    rows: &[Position],
    account: &str,
    conid: i32,
    symbol: &str,
) -> Result<Vec<PositionStatusReport>, String> {
    if !rows.is_empty() && !rows.iter().any(|p| p.account == account) {
        return Err(format!(
            "ibkr positions: {} row(s) and none for the configured account; refusing to report \
             it flat",
            rows.len()
        ));
    }
    let matched: Vec<PositionStatusReport> = rows
        .iter()
        .filter(|p| p.contract.contract_id == conid && p.account == account)
        .map(|p| {
            // An unsent multiplier (ibapi 6's `None`, 5.x's `""`) is a share's `1`, as before.
            let multiplier = p.contract.multiplier.filter(|m| *m > 0.0).unwrap_or(1.0);
            PositionStatusReport {
                venue: VENUE,
                symbol: symbol.into(),
                position_side: PositionSide::Both,
                qty: p.position,
                average_price: p.average_cost / multiplier,
                timestamp: 0,
                margin_mode: vike_model::MarginMode::default(),
                isolated_margin: None,
                delta: None,
                collateral_rate: None,
            }
        })
        .collect();
    Ok(if matched.is_empty() { vec![PositionStatusReport::flat(VENUE, symbol)] } else { matched })
}

/// The ledger tag whose value names a block's currency; in the `BASE` block it is the account's
/// base currency code in IB's documented `$LEDGER` vocabulary. OBSERVED 2026-10-20 (the demo login): it said `USD`
/// in the `USD` block and `BASE` in the `BASE` block, so there the `BASE` block declares no currency and is never
/// the seed.
const CURRENCY_TAG: &str = "Currency";

/// `account_summary` `$LEDGER:ALL` rows → this `account`'s `CashBalance` in `currency`: CASH
/// (settled and unsettled) in that one currency, NOT equity — no position value is in it. This is
/// the figure the BALANCE seed is written from.
///
/// The `BASE` block (every currency converted into the account's base currency) is read ONLY when
/// the `currency` block is absent AND the BASE block's `Currency` row names `currency` as the
/// base. Otherwise `Ok(None)`: no seed, because a converted total is not this currency's cash. A
/// matched row whose value is not a number is an `Err`, never a guess.
pub fn parse_socket_balance(
    rows: &[AccountSummary],
    account: &str,
    currency: &str,
) -> Result<Option<f64>, String> {
    let row = |tag: &str, currency_value: &str| {
        rows.iter().find(|r| r.tag == tag && r.currency == currency_value && r.account == account)
    };
    let base_is_currency = row(CURRENCY_TAG, "BASE").is_some_and(|r| {
        let named = r.value.trim();
        !named.eq_ignore_ascii_case("BASE") && named.eq_ignore_ascii_case(currency)
    });
    let found = row(CASH_BALANCE, currency)
        .or_else(|| if base_is_currency { row(CASH_BALANCE, "BASE") } else { None });
    match found {
        None => Ok(None),
        Some(row) => row.value.trim().parse::<f64>().map(Some).map_err(|e| {
            format!("ibkr ledger {CASH_BALANCE} ({}) is not a number: {e}", row.currency)
        }),
    }
}

/// Whether the login's `managed_accounts` include `account`: the connect-time refusal that keeps a
/// wrong `ACCOUNT` (or a login holding another account) from reconciling anything. The error
/// names how many accounts the login holds, never their numbers.
pub fn require_managed_account(managed: &[String], account: &str) -> Result<(), String> {
    if managed.iter().any(|m| m.trim() == account) {
        Ok(())
    } else {
        Err(format!(
            "the IB Gateway login does not manage the configured IBKR account ({} managed \
             account(s)); reconcile stays unwired rather than report another account's book",
            managed.len()
        ))
    }
}

/// The `account` [`parse_socket_balance`] reads the kept `$LEDGER:ALL` rows under first. The Gateway stamps EVERY row
/// of that ledger with the group the request names, [`LEDGER_GROUP`] (`All`), never the account's number (observed
/// 2026-10-20), and IB's page says it sums the ledger over every account of the login (IB's page, not a measurement
/// here). So the rows are this account's own only when the login manages just this one: then `All`, and only when the
/// one entry IS `account` (`trim()` equal, as [`require_managed_account`] compares). On a login that manages several
/// the figure would mix the accounts, so the account's own number is returned, which no row carries: the balance is
/// not reported, and the journal says so once, here (a pass answers "not reported" with no error and says nothing).
/// The warning names how many accounts the login holds, never their numbers. A blank entry in `managed` is no account.
pub fn ledger_account_for<'a>(managed: &[String], account: &'a str) -> &'a str {
    let held: Vec<&str> = managed.iter().map(|m| m.trim()).filter(|m| !m.is_empty()).collect();
    match held.as_slice() {
        [only] if *only == account => LEDGER_GROUP,
        [] | [_] => account,
        many => {
            tracing::warn!(
                target: "vike_ibkr::reconcile",
                "the IB Gateway login manages {} accounts, and IB's page says its cash ledger adds up over every one of \
                 them, so this account's own cash cannot be read from it: the IBKR balance is NOT adopted and the engine \
                 stays on its configured seed_cash (a login that manages only this account would be read)",
                many.len()
            );
            account
        }
    }
}

/// What [`LedgerBalance`] is built from at connect: the login's `managed_accounts` must include `account`
/// ([`require_managed_account`]), and the stamp the ledger rows are read under first is [`ledger_account_for`].
pub(crate) fn login_ledger_account(managed: &[String], account: &str) -> Result<String, String> {
    require_managed_account(managed, account)?;
    Ok(ledger_account_for(managed, account).to_string())
}

/// The reconcile connection's client id must differ from the exec's (`client_id`) and the data
/// connection's (`data_client_id`) on the one gateway: IB refuses a second connection under an id
/// already in use. (Ids must also be unique across EVERY account on that gateway — config.rs's
/// `IbkrConfig::reconcile_client_id` — which no single config can check.)
pub fn require_distinct_reconcile_id(config: &IbkrConfig) -> Result<(), String> {
    let clash = if config.reconcile_client_id == config.client_id {
        Some("the exec's (`CLIENT_ID`)")
    } else if config.reconcile_client_id == config.data_client_id {
        Some("the data connection's (`DATA_CLIENT_ID`)")
    } else {
        None
    };
    match clash {
        None => Ok(()),
        Some(whose) => Err(format!(
            "IBKR reconcile client id {} is {whose}; set `RECON_CLIENT_ID` to an id no other \
             connection on this gateway uses",
            config.reconcile_client_id
        )),
    }
}

// --- the instruments a pass reads ----------------------------------------------------------------

/// One instrument a pass reads: IB's contract id and the engine symbol its reports are stamped with.
pub type Target = (i32, String);

/// The instruments a pass reads: the mounted one FIRST, then every symbol the engine admitted, in the order
/// told, each resolved to its conId by `resolve`. A symbol whose conId is already in the list (two spellings
/// of one contract) is read once, under the first spelling. The first symbol that cannot be resolved FAILS
/// the plan: the restore planner reads an order a successful report lacks as gone, so a symbol that was not
/// read must never look like one that was.
pub fn plan_targets(
    mounted: (i32, &str),
    admitted: &[String],
    mut resolve: impl FnMut(&str) -> Result<i32, String>,
) -> Result<Vec<Target>, String> {
    let mut targets = vec![(mounted.0, mounted.1.to_string())];
    for symbol in admitted {
        let conid = resolve(symbol)?;
        if !targets.iter().any(|(c, _)| *c == conid) {
            targets.push((conid, symbol.clone()));
        }
    }
    Ok(targets)
}

/// [`parse_socket_order_reports`] for every target, out of the ONE account-wide read.
pub fn order_reports_for(
    rows: &[Orders],
    account: &str,
    targets: &[Target],
    sessions: &OrderSessions,
) -> Vec<OrderStatusReport> {
    targets
        .iter()
        .flat_map(|(conid, symbol)| {
            parse_socket_order_reports(rows, account, *conid, symbol, sessions)
        })
        .collect()
}

/// [`parse_socket_fill_reports`] for every target, out of the ONE account-wide read.
pub fn fill_reports_for(
    rows: &[Executions],
    execution_client_id: i32,
    account: &str,
    targets: &[Target],
    read_ms: i64,
    sessions: &OrderSessions,
) -> Vec<FillReport> {
    targets
        .iter()
        .flat_map(|(conid, symbol)| {
            parse_socket_fill_reports(
                rows,
                execution_client_id,
                account,
                *conid,
                symbol,
                read_ms,
                sessions,
            )
        })
        .collect()
}

/// [`parse_socket_position_reports`] for every target, out of the ONE account-wide read: each target with no
/// row gets its own FLAT row, and a read that never names the account fails the whole answer.
pub fn position_reports_for(
    rows: &[Position],
    account: &str,
    targets: &[Target],
) -> Result<Vec<PositionStatusReport>, String> {
    let mut reports = Vec::new();
    for (conid, symbol) in targets {
        reports.extend(parse_socket_position_reports(rows, account, *conid, symbol)?);
    }
    Ok(reports)
}

/// The login's positions, every account's, up to their `End`, bounded by `within`. During an outage IB answers 2151
/// ("Positions info is not available yet") and nothing more: ibapi 6 ends the read with it at once, where 5.x let it
/// run to `within`; a failed read either way, never a short list.
fn positions_read(client: &Client, within: Duration) -> Result<Vec<Position>, String> {
    let sub = client.positions().map_err(|e| format!("ibkr positions: {e}"))?;
    let rows = drain(
        |t| sub.next_timeout(t),
        within,
        "positions",
        EndsBy::Marker,
        |u| matches!(u, PositionUpdate::End),
    )
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|u| match u {
            PositionUpdate::Position(p) => Some(p),
            PositionUpdate::End => None,
        })
        .collect())
}

/// What `account` holds of `contract` now, net and signed: the read a close that waited asks on the EXEC client
/// (`crate::transport::socket`'s `IbkrTransportSocket`), pinned and parsed as a reconcile pass does it. `contract` is the
/// one the exec places, so a stock's several listings cannot be mistaken for each other. `reqPositions` answers for every
/// client of the login, and its rows do not reach the order-update stream.
pub(crate) fn held_on(
    client: &Client,
    contract: &ibapi::contracts::Contract,
    account: &str,
    within: Duration,
) -> Result<f64, String> {
    let conid = if contract.contract_id != 0 {
        contract.contract_id
    } else {
        let details = client
            .contract_details(contract)
            .fetch()
            .map_err(|e| format!("ibkr contract details: {e}"))?;
        resolve_conid(&details, &contract.symbol.to_string())?
    };
    let rows = positions_read(client, within)?;
    let reports = parse_socket_position_reports(&rows, account, conid, "")?;
    Ok(reports.iter().map(|row| row.qty).sum())
}

/// Whether any of the user names the engine `admitted` is, by its kept row's contract
/// (`crate::instrument::contract::contract_of_user_name`), quoted in another currency than `mounted_currency` (the
/// currency of the contract this client reads the cash of), a forex pair or a future: then the engine's ledger holds a
/// symbol whose position moves the account's cash in a way the one-currency cash figure of
/// [`ReconcileClientIbkrSocket::fetch_balance`] does not follow (MEASURED 2026-10-30 on the paper account: a 20000
/// EUR.USD buy took 22337.40 USD out of the USD cash row and put 20000 into a EUR row, while the `BASE` total moved by
/// the commission alone; a future settles its variation into cash daily), and the figure is withheld. A name no kept
/// row reads withholds it too: what its position moves is not known.
fn holds_foreign_stock(admitted: &[String], mounted_currency: &str) -> bool {
    admitted.iter().any(|name| {
        contract_of_user_name(name).map_or(true, |contract| {
            matches!(contract.sec_type, SecType::Cash | SecType::Fut)
                || !contract.currency.eq_ignore_ascii_case(mounted_currency)
        })
    })
}

/// **The gate of [`ReconcileClientIbkrSocket::fetch_balance`]**, a function so a test can drive it with no gateway:
/// the cash figure `read` returns is reported only while the engine holds no stock quoted in another currency than
/// the mount's ([`holds_foreign_stock`]); with one, `Ok(None)` ("not reported") and `read` is never called, so
/// nothing is spent on a figure that would be adopted into a ledger it does not count. `withheld` runs instead of
/// `read` in that case: it keeps the kept account-summary subscription folding its pushes, which no pass would drain
/// meanwhile, and CANCELS nothing, because a cancelled request still counts against the session's allowance of two
/// (`SummaryFeed::fold_only`). ⚠ `admitted` is what THIS client was told: it is empty in a fresh daemon until the node
/// tells it again, which the node covers by not asking for the balance meanwhile
/// (`vike_gatewayhub_client::trade::RECONCILE_BALANCE_COUNTS_ADMITTED`).
pub(crate) fn balance_unless_foreign_stock(
    admitted: &[String],
    mounted_currency: &str,
    read: impl FnOnce() -> Result<Option<f64>, String>,
    withheld: impl FnOnce(),
) -> Result<Option<f64>, String> {
    if holds_foreign_stock(admitted, mounted_currency) {
        withheld();
        return Ok(None);
    }
    read()
}

/// **The reconcile balance of one connection**, generic over the gateway so a test drives the very code
/// [`ReconcileClientIbkrSocket::fetch_balance`] runs: the kept `$LEDGER:ALL` feed ([`SummaryFeed::read`]), the foreign-stock
/// gate ([`balance_unless_foreign_stock`]) and the stamps the rows are read under.
///
/// The mounted currency's cash is read under the stamp [`ledger_account_for`] picked (`All` on a login that manages
/// just this account) and, when that finds nothing there, under the account's own number (NOT VERIFIED that any login
/// stamps its rows so; the cost of trying is nil). ⚠ A feed with rows of which none carries either stamp is the shape
/// of the original silent failure (every pass answered "not reported" with no error), so it is said ONCE per
/// connection, in the journal.
pub(crate) struct LedgerBalance<G: SummaryGateway> {
    feed: SummaryFeed<G>,
    /// The configured account's own number.
    account: String,
    /// The stamp read first ([`login_ledger_account`]): `All` on a one-account login, else `account`.
    ledger_account: String,
    /// The mounted contract's currency: the cash row asked for.
    currency: String,
    /// Whether the journal has said that no row carries either stamp (once per connection).
    unmatched_said: AtomicBool,
}

impl<G: SummaryGateway> LedgerBalance<G> {
    /// `managed` is the login's `managed_accounts`: it must include `account` ([`login_ledger_account`]).
    pub(crate) fn open(
        feed: SummaryFeed<G>,
        managed: &[String],
        account: &str,
        currency: String,
    ) -> Result<Self, String> {
        Ok(Self {
            feed,
            account: account.to_string(),
            ledger_account: login_ledger_account(managed, account)?,
            currency,
            unmatched_said: AtomicBool::new(false),
        })
    }

    /// Whether this connection's session has no request left and none open ([`SummaryFeed::spent`]): the connection can
    /// serve no balance again and is to be replaced.
    pub(crate) fn spent(&self) -> bool {
        self.feed.spent()
    }

    /// The cash figure for one pass: `None` ("not reported") and nothing read once `admitted` holds a stock in another
    /// currency than the mount's ([`balance_unless_foreign_stock`]), else the ledger's.
    pub(crate) fn fetch(&self, admitted: &[String]) -> Result<Option<f64>, String> {
        balance_unless_foreign_stock(
            admitted,
            &self.currency,
            || self.read(),
            || self.feed.fold_only(),
        )
    }

    fn read(&self) -> Result<Option<f64>, String> {
        let rows = self.feed.read()?;
        let all = self.ledger_account != self.account;
        if all
            && !rows.is_empty()
            && !rows.iter().any(|r| r.account == self.ledger_account || r.account == self.account)
            && !self.unmatched_said.swap(true, Ordering::Relaxed)
        {
            tracing::warn!(
                target: "vike_ibkr::reconcile",
                "the IB Gateway answered the account summary with {} rows and none is stamped `{}` or with this \
                 account's own number, so no cash balance can be read from it: the IBKR balance is NOT adopted (every \
                 pass answers \"not reported\", no error) and the engine stays on its configured seed_cash. Said once \
                 per connection",
                rows.len(),
                self.ledger_account
            );
        }
        match parse_socket_balance(&rows, &self.ledger_account, &self.currency)? {
            None if all => parse_socket_balance(&rows, &self.account, &self.currency),
            found => Ok(found),
        }
    }
}

// --- the client ----------------------------------------------------------------------------------

/// One socket reconcile client per (account, canonical vike symbol): its own ibapi connection on
/// `reconcile_client_id`, the symbol's pinned conId, and the exec client id whose fills it reports. It also
/// reads every symbol the engine admitted on demand (`ReconcileClient::admit_symbol`, decision 0173), each
/// pinned to its conId on first use.
pub struct ReconcileClientIbkrSocket {
    /// The connection, replaced when its summary allowance is spent (the module doc, "REPLACED"). Shared, weakly, with
    /// an operator's read of the account (`venue_read`), which opens no connection of its own.
    pub(super) conn: Arc<Mutex<ReconcileConnection>>,
    /// Held across every `all_open_orders` request and its drain on this client's connection, the pass's and an
    /// operator's read's alike: two at once on one `Client` would each see the other's rows and end at the first
    /// `OpenOrderEnd`, so one of them would read a SHORT list as the whole.
    pub(super) orders_turn: Arc<Mutex<()>>,
    /// What a re-dial dials: the gateway, the ids, the account.
    pub(super) config: IbkrConfig,
    /// The mounted contract's currency: the cash row the balance is read for, on every connection.
    currency: String,
    account: String,
    execution_client_id: i32,
    symbol: String,
    conid: i32,
    /// The symbols the engine admitted (the engine's spelling, upper case).
    admitted: ReconcileAdmittedSymbols,
    /// Each admitted symbol's conId, resolved once.
    resolved: Mutex<HashMap<String, i32>>,
    /// The host's order table (`AdapterInputs::order_sessions`), the one a report's order client id is parsed into.
    sessions: Arc<OrderSessions>,
}

/// One reconcile CONNECTION, which is one SESSION to the Gateway: the ibapi client under `reconcile_client_id` and the ONE
/// `$LEDGER:ALL` account-summary subscription kept on it (`crate::reconcile::summary`) with the stamps its rows are read under.
pub(super) struct ReconcileLink {
    /// Declared before `client` so the subscription is dropped (cancelled) while the client is still up.
    balance: LedgerBalance<SummaryGatewayClient>,
    pub(super) client: Arc<Client>,
}

/// When the reconcile connection may be dialled again: [`REDIAL_GAP`] after a dial that worked, `crate::feed::price::redial::backoff`
/// (1, 2, then 5 minutes) after each that failed in a row.
#[derive(Debug, Default)]
struct Pace {
    next_ok: Option<Instant>,
    /// Failed dials since the last one that worked.
    failures: u32,
}

impl Pace {
    /// `Err(wait)` while the schedule does not allow a dial at `now`.
    fn due(&self, now: Instant) -> Result<(), Duration> {
        match self.next_ok {
            Some(at) if now < at => Err(at - now),
            _ => Ok(()),
        }
    }

    /// A dial ended at `now`, `worked` or not.
    fn dialled(&mut self, now: Instant, worked: bool) {
        if worked {
            self.failures = 0;
            self.next_ok = Some(now + REDIAL_GAP);
        } else {
            self.failures = self.failures.saturating_add(1);
            self.next_ok = Some(now + backoff(self.failures));
        }
    }
}

/// What the client's mutex guards: the connection (`None` between a close and a re-dial that worked), the schedule of
/// the next dial and the last dial's error.
pub(crate) struct ReconcileConnection {
    pub(super) link: Option<Arc<ReconcileLink>>,
    pace: Pace,
    last_err: String,
}

/// Dial and CHECK one reconcile connection: the notice stream is bound BEFORE the connect (as the exec's is), the login
/// must manage `config.account` ([`login_ledger_account`], refused BEFORE anything is asked), and the kept summary feed is
/// built over it (building it sends nothing: the first pass opens the subscription). Blocking, with no timeout of its
/// own: callers run it inside `GatewayGate::dial`.
fn connect_link(config: &IbkrConfig, currency: &str) -> Result<ReconcileLink, IbkrError> {
    let addr = format!("{}:{}", config.host, config.port);
    // `ibapi` delivers `[1101]` (data lost, so the kept account-summary subscription is void) only to a stream bound
    // before the connect.
    let (client, notices) = Client::builder()
        .address(addr.clone())
        .client_id(config.reconcile_client_id)
        .connect_with_notice_stream()
        .map_err(|e| {
            IbkrError::Connect(format!(
                "recon {addr} (client_id={}): {e}",
                config.reconcile_client_id
            ))
        })?;
    let managed = client
        .managed_accounts()
        .map_err(|e| IbkrError::Connect(format!("recon managed_accounts: {e}")))?;
    let client = Arc::new(client);
    let balance = LedgerBalance::open(
        SummaryFeed::new(SummaryGatewayClient::new(Arc::clone(&client), notices)),
        &managed,
        &config.account,
        currency.to_string(),
    )
    .map_err(IbkrError::Unsupported)?;
    Ok(ReconcileLink { balance, client })
}

// --- the factory ---------------------------------------------------------------------------------

/// The socket twin of `crate::reconcile::cpapi::recon_client`: `None` on any connect failure (one
/// `warn!`, exec unaffected), so the venue-symbol stays unreconciled. Wired by `crate::adapter`'s
/// `start_with` for a socket (or `oauth`, which dials the socket today) config. `sessions` is the host's order
/// table (`AdapterInputs::order_sessions`).
pub fn socket_reconcile_client(
    config: &IbkrConfig,
    symbol: &str,
    sessions: &Arc<OrderSessions>,
) -> Option<Box<dyn ReconcileClient>> {
    match ReconcileClientIbkrSocket::connect(config, symbol, Arc::clone(sessions)) {
        Ok(c) => Some(Box::new(c) as Box<dyn ReconcileClient>),
        Err(e) => {
            tracing::warn!(target: "vike_ibkr::reconcile", symbol, error = %e, "IBKR socket recon client unwired");
            None
        }
    }
}

#[path = "socket_tests.rs"]
#[cfg(test)]
mod socket_tests;
