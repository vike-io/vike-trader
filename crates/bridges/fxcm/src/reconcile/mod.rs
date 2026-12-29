//! FXCM `ReconcileClient` (ReconFactory seam) — the venue-facing report seam
//! (`vike_execution::recon::ReconcileClient`) over the ForexConnect O2G table snapshots, mapping them into the
//! normalized reports `recon::diff` reconciles against local state.
//!
//! ## What ForexConnect surfaces (and how it maps)
//! Unlike the JSON-REST venues (oanda/ig), FXCM has no wire payload: the source rows are O2G table
//! rows read over the native SDK. The [`sys`](crate::transport::sys) shim snapshots two tables into JSON arrays
//! (`forex_connect_orders` / `forex_connect_trades`, read-only, each a FRESH refresh-table request for the tradable
//! account: the login-time snapshot never holds Orders or Trades), and `transport::sys::FxcmSession::account`
//! (its balance refreshed the same way) gives balance. A read that fails is an `Err`, never an empty
//! array: an empty Trades snapshot is read as a FLAT position, so "empty" must mean the venue said
//! so. The mapping:
//! - orders — the **Orders** table (resting entry/limit/stop working orders) → [`OrderStatusReport`].
//!   A working order is unfilled by definition, so `filled_qty`/`average_price` are `0` and the status
//!   normalizes to `ACCEPTED` unless the row is terminal (the same "pending only" shape ig/bybit use).
//! - positions — the **Trades** table (open positions): each matched trade is one leg, netted per
//!   instrument by [`PositionStatusReport::from_legs`]: trades in one direction are ONE signed row
//!   (`PositionSide::Both`, sign in `qty`), `average_price` the size-weighted mean of their open rates; trades
//!   in both directions (a locked pair on a HEDGING account) are a `Long` and a `Short` row. No matched
//!   row → the flat row (load-bearing, see below).
//! - fills — the SAME **Trades** table, one [`FillReport`] per open trade. Each row's `trade_id` is
//!   the id the async fill lane ([`crate::execution::event_mapper`], `Trades(Insert)`) already reports, so the
//!   reconcile engine's `trade_id` dedup lines up: a fill the live lane already booked is dropped, a
//!   gap fill the live lane missed surfaces with its real venue id. (Closed/historical trades are
//!   deliberately NOT read — that would be a different id space and risk double-booking.) ⚠ One
//!   exception, on purpose: the REMAINDER of a trade a partial close split comes back under a NEW id
//!   (`trade_id_origin` names the old one), and the core folded the trade under the id the opening fill
//!   carried, so a remainder is reported under its ROOT's id ([`crate::execution::trade_roots`]); without that every
//!   partial close raised a `MissingFill` for a trade the core already held.
//!   ⚠ **Each row is stamped with the trade's OPEN time** (the SDK's `getOpenTime()`, the opening fill's execution time)
//!   in epoch ms. `forex_connect_trades` carries no time, so the pass reads `forex_connect_open_trades` too (the close
//!   planner's export, which does) and joins it by `trade_id` (`with_open_times`); no shim change. A row left without
//!   a time (that read failed, a shim without the export, a trade that closed between the two reads) is NOT REPORTED:
//!   an operator's confirm of a held `MissingFill` books the fill at its stamp, and a `0` booked it in 1970.
//! - balance — the tradable account's `balance` from the existing `forex_connect_account` read (home-currency
//!   cash truth `recon::diff_balance` reconciles against).
//!
//! ## Per-symbol, instrument-filtered (the oanda/ig shape)
//! One [`ReconcileClientFxcm`] per (account, USER name e.g. `EURUSD`, decision 0290). Every table row carries
//! its FXCM instrument (`"EUR/USD"`), named by its kept row (`crate::instrument::names::user_name`)
//! and filtered to the engine symbol, stamping that user name back onto each row so it matches
//! local state. When the symbol has no open trade the position parser synthesizes a FLAT zero row, so
//! `recon::diff` can still detect a stale LOCAL position the venue has since closed — the same
//! synthesize-flat contract oanda/ig/okx use.
//!
//! ## Admitted pairs (any-symbol, decision 0173)
//! The client is built on the MOUNTED symbol, and [`ReconcileClient::admit_symbol`] tells it every pair the account's
//! engine was admitted on demand (the price lane makes that reachable for this venue). The Orders and Trades
//! tables are whole-account snapshots, so ONE read per kind serves every symbol: each pass parses that body once
//! per symbol it was told (`parse_orders` / `parse_fills` / `parse_positions`, the mounted pair first), the flat-row
//! rule included, and a failed read fails the whole fetch (the restore planner reads an order a successful report
//! lacks as gone). Without this a lost-reply market order, or a restart with a position open, on an admitted pair
//! left the engine flat while the venue held the position. The list is [`ReconcileAdmittedSymbols`] (bounded by the
//! engine's own cap, its forwarding logged there) and `RECONCILE_READS_ADMITTED` names this venue.
//!
//! ## `order_client_id`: ours by the venue order id, else `None`
//! ForexConnect echoes no client-supplied id on the Orders/Trades rows (the exec side routes fills by
//! the venue order id it captured at placement, not by a round-tripped order client id). An Orders row whose id
//! the exec thread routes names OUR order client id ([`crate::execution::registry`], fed by the placement's answer), so a
//! resting order of ours matches its local order; every other row (a foreign order, or one an earlier
//! process placed) carries `None`, the "externally-placed order" convention every venue parser uses for an
//! absent client id. A Trades row is looked up the same way by its OPEN order's id, which names ours only while
//! the exec thread still routes that order: exactly the fill the exec lane missed (a fill it heard ends the route).
//! The SDK's `CustomID` would carry ours across a restart; the owner refused that shim change (2026-11-10).
//! The binding is TEXT (the registry's module doc says why); the parser parses it into the client's table, the host's
//! (`AdapterInputs::order_sessions`), so a report carries our order's KEY.
//!
//! ## `since` is a no-op
//! The Orders/Trades tables are point-in-time snapshots of the CURRENT open set — there is no time
//! filter — so the trait's `since` is ignored (the same no-op oanda's `/orders` and ig's
//! `/workingorders` take). A closed order/trade has already left the table; its execution was booked
//! live and is not re-reconciled here.
//!
//! ## No live commission lane
//! FXCM's cost is spread + per-trade commission (already carried on the fill report), with no
//! per-account maker/taker rate endpoint — so `fetch_commission_rates` stays the trait default (`Ok(None)`)
//! and the caller keeps the static [`vike_venues::commission_schedule_for`] default (fail-soft).
//!
//! ## Threading (why a dedicated session thread, not a shared handle)
//! A [`FxcmSession`] owns a native ForexConnect handle and is deliberately neither `Send` nor `Sync`,
//! but `ReconcileClient: Send`. So — exactly like the exec half ([`crate::execution`]) — the session lives on
//! ONE dedicated thread that is logged in AND used there (the live-verified threading model), and
//! [`ReconcileClientFxcm`] is a `Send` request/reply handle over an `mpsc` channel. No session handle
//! ever crosses a thread, so no `unsafe` is needed here (the crate's `unsafe` stays confined to the
//! FFI in [`sys`](crate::transport::sys)).
//!
//! Every wire→report mapping is a PURE free function (`parse_*`) over the shim's JSON array string,
//! fixture-tested offline in `tests/fxcm_reconcile_parse.rs` (synthetic bodies — no SDK, no network);
//! that pure layer is the proven deliverable. The live extraction (the C++ table snapshots + the FFI
//! calls) is exercised only by the `#[ignore]`d, SDK+cred-gated `tests/fxcm_smokes/fxcm_reconcile_smoke.rs`.

// A session that failed to open is tried again for the life of the mount (the exec thread's pause schedule, and
// the reconcile client that retries behind a start's back).
pub(crate) mod redial;
// An operator's read of the account's resting orders, on its running reconcile session (`reads`).
pub(crate) mod venue_read;

mod client;
mod port;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use serde_json::Value;

use vike_bridge_core::json::{get_f64_number_only, get_str_borrowed};
use vike_bridge_core::order_status::OrderStatusTable;
use vike_bridge_core::reconcile_admitted::ReconcileAdmittedSymbols;
use vike_bridge_core::transport::ErrorKind;
use vike_execution::recon::ReconcileClient;
use vike_model::events::{LiquiditySide, TradeId};
use vike_model::{
    ContractValue, FillReport, OrderStatus, OrderStatusReport, OrderType, OrderVenueId,
    PositionLeg, PositionStatusReport,
};
use vike_order_sessions::OrderSessions;

use crate::account::reads::AccountReads;
use crate::config::FxcmConfig;
use crate::reconcile::redial::{
    Attempt, CREDENTIALS_REFUSED, ReconcileClientRedial, pause_to_a_login,
};
use crate::transport::sys::FxcmSession;
use port::{Port, Query, Reply, Request};

/// The venue key stamped on every report row.
pub const VENUE: vike_model::Venue = vike_model::Venue::Fxcm;

// --- pure field helpers (the shim emits every scalar as a native JSON number/string) -------------
// A string field is `vike_bridge_core::json::get_str_borrowed` (`""` when absent or not a string), a number
// `vike_bridge_core::json::get_f64_number_only` (a JSON NUMBER only: the shim writes numbers).

/// ForexConnect `BuySell` code → signed side: `"S"` → `-1`, anything else (`"B"`) → `+1`. The inverse
/// of [`crate::transport::sys::OrderSideWire::code`], case-insensitive to match the exec fill lane's `side == Some("S")`.
fn side_of(buysell: &str) -> i32 {
    if buysell.eq_ignore_ascii_case("S") { -1 } else { 1 }
}

/// Is this row's FXCM instrument (`"EUR/USD"`, `"USOil"`) the engine's USER name `symbol` (`"EURUSD"`,
/// `"USOIL.CFD"`)? The name the exec lane books a fill of it under (decision 0290): its kept row's user name
/// ([`booked_name`]), so the two agree.
fn matches_symbol(instrument: &str, symbol: &str) -> bool {
    booked_name(instrument) == symbol
}

/// The name a venue `instrument` is booked under: its kept row's USER name (`crate::instrument::names::user_name`),
/// else, with no kept row naming it, the venue's own name (`crate::instrument::names::user_name_or_wire`'s rule, unsaid
/// here: a pass reads every row of the table).
pub(crate) fn booked_name(instrument: &str) -> String {
    crate::instrument::names::user_name(instrument).unwrap_or_else(|| instrument.to_string())
}

/// Map an FXCM order `type` code onto [`OrderType`]: `LE`/`L` → `Limit`, `SE`/`S`/`STE` → `Stop`.
/// Any other code (market orders do not rest in the Orders table) has no twin and stays
/// [`OrderType::Unrecognized`] lower-cased as-is, as every report spelled it before the type
/// existed. Pure — fixture-tested.
pub fn normalize_order_type(code: &str) -> OrderType {
    match code {
        "LE" | "L" => OrderType::Limit,
        "SE" | "S" | "STE" => OrderType::Stop,
        other => OrderType::Unrecognized(other.to_ascii_lowercase()),
    }
}

/// Map an FXCM order `status` code onto the FSM [`OrderStatus`] `recon::diff` reads. The Orders table
/// holds WORKING orders, so the working/pending codes — `W` waiting, `P` in process, `I` dealer
/// intervention, `Q` requoted, `U` pending calculated, `D` — are `Accepted`; the terminal codes that
/// can momentarily appear are mapped out: `F` → `Filled`, `C` → `Canceled`, `R` → `Rejected`. Pure —
/// fixture-tested.
///
/// A code outside that list is WARNED and read as `Accepted`, a resting order
/// (`vike_bridge_core::order_status::unknown_status_word`).
pub fn normalize_order_status(code: &str) -> OrderStatus {
    ORDER_STATUS.status_of(VENUE.word(), code)
}

/// The codes of [`normalize_order_status`].
const ORDER_STATUS: OrderStatusTable = OrderStatusTable {
    words: &[
        ("W", OrderStatus::Accepted),
        ("P", OrderStatus::Accepted),
        ("I", OrderStatus::Accepted),
        ("Q", OrderStatus::Accepted),
        ("U", OrderStatus::Accepted),
        ("D", OrderStatus::Accepted),
        ("F", OrderStatus::Filled),
        ("C", OrderStatus::Canceled),
        ("R", OrderStatus::Rejected),
    ],
};

// --- pure parsers (over the shim's JSON array strings — the fixture-tested units) ----------------

/// The Orders-table snapshot JSON → [`OrderStatusReport`]s, filtered to `symbol` and stamped with the
/// canonical symbol. `order_id` → `venue_order_id`; `order_client_id` is OUR order client id for an order this
/// process routes ([`crate::execution::registry`]), else `None` (see the module doc); `buysell` → side; `type`
/// normalized; `amount` → `qty`; a working order is unfilled so `filled_qty`/`average_price` are `0`; `status`
/// normalized. `ts` is `0` (a table row carries no placement time here). A malformed body is a hard
/// `Err` (never a panic). Our order client id is parsed into `sessions`, the host's order table
/// (`AdapterInputs::order_sessions`): the report carries its key.
pub fn parse_orders(
    body: &str,
    symbol: &str,
    sessions: &OrderSessions,
) -> Result<Vec<OrderStatusReport>, String> {
    parse_orders_with(body, symbol, &crate::execution::registry::process(), sessions)
}

/// [`parse_orders`] over a given table of our orders: the pure form its tests drive.
pub(crate) fn parse_orders_with(
    body: &str,
    symbol: &str,
    ours: &crate::execution::registry::OrderClientIdLookup,
    sessions: &OrderSessions,
) -> Result<Vec<OrderStatusReport>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let rows = v.as_array().ok_or("expected a JSON array of order rows")?;
    Ok(rows
        .iter()
        .filter(|o| matches_symbol(get_str_borrowed(o, "instrument"), symbol))
        .map(|o| {
            // Built once: the listing's lookup, then the report's own id.
            let venue_order_id = OrderVenueId::from(get_str_borrowed(o, "order_id"));
            OrderStatusReport {
                venue: VENUE,
                symbol: symbol.into(),
                order_client_id: ours
                    .order_client_id_of(&venue_order_id)
                    .map(|c| sessions.parse(c.as_str())),
                venue_order_id,
                side: side_of(get_str_borrowed(o, "buysell")),
                order_type: normalize_order_type(get_str_borrowed(o, "type")),
                qty: get_f64_number_only(o, "amount"),
                filled_qty: 0.0,
                average_price: 0.0,
                status: normalize_order_status(get_str_borrowed(o, "status")),
                timestamp: 0,
                price: None,
                trigger_price: None,
                trail: None,
                trail_percent: None,
            }
        })
        .collect())
}

/// The Trades-table snapshot JSON → `symbol`'s position rows. Every matched open trade is one
/// [`PositionLeg`] (`buysell` its sign, `amount` its size, `open_rate` its price; a row states no open
/// time, so `ts` is `0`), netted by [`PositionStatusReport::from_legs`]:
///
/// - trades in ONE direction are one `PositionSide::Both` row, the sign in `qty`, at the size-weighted
///   mean of their open rates (load-bearing: the exec fill lane publishes `position_side == "BOTH"`, so
///   local net positions are keyed `(symbol, "BOTH")`, and `recon::diff` matches on that exact key);
/// - trades in BOTH directions (a locked pair: the demo is a HEDGING account, where a plain opposite
///   order opens a second trade) are a `Long` and a `Short` row, each at its own trades' rates, which
///   reconcile holds; one net row priced at the unsigned mean of every rate was a cost basis no trade
///   has (owner, 2026-11-11: the locked-pair rule);
/// - no matched trade is the flat row, so a stale local position stays detectable.
pub fn parse_positions(body: &str, symbol: &str) -> Result<Vec<PositionStatusReport>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let rows = v.as_array().ok_or("expected a JSON array of trade rows")?;
    let legs: Vec<PositionLeg> = rows
        .iter()
        .filter(|t| matches_symbol(get_str_borrowed(t, "instrument"), symbol))
        .map(|t| PositionLeg {
            size: f64::from(side_of(get_str_borrowed(t, "buysell")))
                * get_f64_number_only(t, "amount").abs(),
            price: get_f64_number_only(t, "open_rate"),
            timestamp_ms: 0,
        })
        .collect();
    // FX is linear: an average reads only the contract's kind.
    Ok(PositionStatusReport::from_legs(VENUE, symbol, &legs, ContractValue::default()))
}

/// The Trades-table snapshot JSON → [`FillReport`]s (one per open trade), filtered to `symbol`.
/// `trade_id` (the id the async fill lane reports, so the reconcile dedup aligns) → `trade_id`;
/// `order_id` → `venue_order_id`, and our order client id while the exec thread routes it
/// ([`crate::execution::registry`]); `buysell` → side; `amount` → `last_qty`; `open_rate` → `last_price`;
/// `commission` → `commission`. `commission_asset` is empty (the row carries no currency — same as
/// the exec fill lane) and `liquidity_side` is `Unknown` (FX has no maker/taker flag). `open_time` (OLE days,
/// merged in by `with_open_times`) → `timestamp` in epoch ms (`epoch_ms_of_ole`).
///
/// ⚠ **A row with no usable `open_time` is SKIPPED, in words** (the module doc): never stamped `0` and never
/// "now". The position report still carries the trade, so a fill this leaves out shows as the position's drift.
///
/// A row with no `trade_id` is **SKIPPED**, not reported with an empty id — the same decision
/// `crate::execution::event_mapper` makes for a shim fill envelope, and for a sharper reason. This module's own
/// doc is that the Trades-table `trade_id` is the SAME id the async fill lane reports, so the
/// reconcile dedup lines up; an id-less row has nothing to line up with. It cannot match
/// `seen_trade_ids`, so it does not merely fail to dedup — it FABRICATES a `MissingFill` divergence,
/// and `MissingFill` is one of the two kinds the `hybrid` policy AUTO-APPLIES, which books the trade
/// again unattended. Nothing is synthesized: `order_id` is per-ORDER, and JForex-style FX rows share
/// an order across trades, so an order-keyed report would collapse distinct trades into one.
///
/// ⚠ **A REMAINDER is reported under its ROOT's id.** A partial close splits a trade and the rest returns under a
/// new id whose `trade_id_origin` is the old one; the core folded the trade under the id the opening fill carried, so
/// a row that names an origin is reported as the root of its chain ([`crate::execution::trade_roots`]: the origin links this row,
/// and a split the exec lane watched is linked at any depth). The row's size, rate and open order are the remainder's
/// own. A shim older than the key reports no origin and every row keeps its own id.
///
/// Our order client id is parsed into `sessions`, the host's order table (`AdapterInputs::order_sessions`), as in
/// [`parse_orders`].
pub fn parse_fills(
    body: &str,
    symbol: &str,
    sessions: &OrderSessions,
) -> Result<Vec<FillReport>, String> {
    parse_fills_with(
        body,
        symbol,
        &mut crate::execution::trade_roots::process(),
        &crate::execution::registry::process(),
        sessions,
    )
}

/// [`parse_fills`] over a given table of trade roots and of our orders: the pure form its tests drive.
pub(crate) fn parse_fills_with(
    body: &str,
    symbol: &str,
    roots: &mut crate::execution::trade_roots::TradeRoots,
    ours: &crate::execution::registry::OrderClientIdLookup,
    sessions: &OrderSessions,
) -> Result<Vec<FillReport>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let rows = v.as_array().ok_or("expected a JSON array of trade rows")?;
    let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut unstamped = 0usize;
    let out: Vec<FillReport> = rows
        .iter()
        .filter(|t| matches_symbol(get_str_borrowed(t, "instrument"), symbol))
        .filter_map(|t| {
            let own = TradeId::new(get_str_borrowed(t, "trade_id")).ok()?;
            roots.link(get_str_borrowed(t, "trade_id_origin"), &own.text());
            let trade_id = TradeId::new(roots.root_of(&own.text())).ok()?;
            // Two open rows never share a root (a split closes its parent), so a repeat is a table that disagrees with
            // itself: the first stands, because a second report under one id would be booked twice by `hybrid`.
            if !seen_ids.insert(trade_id.to_string()) {
                tracing::warn!(
                    venue = VENUE.word(),
                    trade_id = %own,
                    root = %trade_id,
                    "reconcile Trades rows share one root trade id — the later row is skipped"
                );
                return None;
            }
            let Some(timestamp) = epoch_ms_of_ole(get_f64_number_only(t, "open_time")) else {
                unstamped += 1;
                return None;
            };
            let order_id = OrderVenueId::from(get_str_borrowed(t, "order_id"));
            Some(FillReport {
                venue: VENUE,
                symbol: symbol.into(),
                trade_id,
                order_client_id: ours
                    .order_client_id_of(&order_id)
                    .map(|c| sessions.parse(c.as_str())),
                venue_order_id: order_id,
                side: side_of(get_str_borrowed(t, "buysell")),
                last_qty: get_f64_number_only(t, "amount").abs(),
                last_price: get_f64_number_only(t, "open_rate"),
                commission: crate::execution::commission::charge(
                    vike_bridge_core::json::get_commission_f64(t, "commission", VENUE.word()),
                ),
                commission_asset: None,
                liquidity_side: LiquiditySide::Unknown,
                timestamp,
            })
            .filter(vike_bridge_core::event_map::fill_report_is_bookable)
        })
        .collect();
    if unstamped > 0 {
        tracing::warn!(
            venue = VENUE.word(),
            unstamped,
            symbol,
            "reconcile Trades rows carry no open time — not reported as fills: a confirm books a fill at its \
             stamp, and an unstamped one would be booked in 1970 (the position report still carries the trade)"
        );
    }
    let skipped = rows
        .iter()
        .filter(|t| {
            matches_symbol(get_str_borrowed(t, "instrument"), symbol)
                && get_str_borrowed(t, "trade_id").is_empty()
        })
        .count();
    if skipped > 0 {
        tracing::warn!(
            venue = VENUE.word(),
            skipped,
            symbol,
            "reconcile Trades rows carry no `trade_id` — skipped; an id-less FillReport cannot \
             match `seen_trade_ids` and would manufacture a MissingFill divergence that `hybrid` \
             auto-applies (double-booking the trade)"
        );
    }
    Ok(out)
}

/// Days from the OLE epoch (1899-12-30) to the Unix epoch (1970-01-01).
const OLE_DAYS_AT_UNIX_EPOCH: f64 = 25_569.0;

/// A ForexConnect `DATE` (OLE days since 1899-12-30, UTC, as the SDK's table rows state times) as epoch MILLISECONDS.
/// `None` for a time at or before 1970 (the shim writes `0.0` for a time it could not read), not finite, or past `i64`.
fn epoch_ms_of_ole(days: f64) -> Option<i64> {
    let ms = ((days - OLE_DAYS_AT_UNIX_EPOCH) * vike_model::MS_PER_DAY_F64).round();
    (ms.is_finite() && ms > 0.0 && ms < i64::MAX as f64).then_some(ms as i64)
}

/// The Trades snapshot `trades` with each row's `open_time` copied in from `open` (`forex_connect_open_trades`, read by
/// [`crate::execution::close::parse_open_trades`]), joined by `trade_id`. A row `open` does not list keeps none, and
/// [`parse_fills`] then refuses it as unstamped. `Err` for a body either parser refuses.
pub(crate) fn with_open_times(trades: &str, open: &str) -> Result<String, String> {
    let mut times = std::collections::HashMap::new();
    for t in crate::execution::close::parse_open_trades(open)? {
        times.insert(t.trade_id, t.open_time);
    }
    let mut rows: Vec<Value> = serde_json::from_str(trades).map_err(|e| e.to_string())?;
    for row in rows.iter_mut().filter_map(Value::as_object_mut) {
        let id = row.get("trade_id").and_then(Value::as_str).unwrap_or_default();
        if let Some(&time) = times.get(id) {
            row.insert("open_time".to_string(), time.into());
        }
    }
    serde_json::to_string(&rows).map_err(|e| e.to_string())
}

// --- the client (session on one dedicated thread; a Send request/reply handle) -------------------

/// Serve `rx` until its senders are gone, answering each request with `answer`; a request whose asker has
/// already given up is dropped unanswered. The body of the session thread, apart from the login, so a
/// scripted `answer` can drive it.
fn serve(rx: &Receiver<Request>, mut answer: impl FnMut(Query) -> Result<Reply, String>) {
    while let Ok(req) = rx.recv() {
        if req.expires.is_some_and(|by| Instant::now() >= by) {
            continue;
        }
        // The requester may have given up (dropped its receiver) — that is not our error.
        let _ = req.reply.send(answer(req.query));
    }
}

/// The dedicated session-thread body: log in ONCE, then serve reconcile queries until the handle
/// (and thus the request sender) drops. Login failure — bad creds OR no shim loaded (no
/// ForexConnect SDK; the "stub build" this named until #1720) — exits immediately; the
/// pending/next request then sees a disconnected reply channel, which is how
/// [`ReconcileClientFxcm::connect`]'s probe returns `None`. The session drops at end of scope →
/// `forex_connect_logout`. Retrying a login that failed is NOT this thread's business but the caller's
/// ([`crate::reconcile::redial::ReconcileClientRedial`] opens a fresh client per attempt); `retry` only says that this attempt is
/// one of those, so that a failure is told at `warn` and not again at `error`. A login the venue refused
/// over its CREDENTIALS (`crate::transport::sys::FxcmError::CredentialsRefused`) is told at `error` either way. Every
/// failed login's kind (`crate::transport::sys::FxcmError::kind`, `Auth` for that refusal) is reported on `failed`
/// before the thread ends, so that the caller does not retry a refusal and a start can tell a host it never
/// reached from a refusal.
fn run_session(config: FxcmConfig, rx: Receiver<Request>, retry: bool, failed: Sender<ErrorKind>) {
    let login_password = config.password.expose();
    let session =
        match FxcmSession::login(&config.user, login_password, &config.url, &config.connection) {
            Ok(s) => s,
            // No session → the balance probe in `connect` fails → this venue-symbol's reconcile
            // stays unwired. ⚠ The `Err(_)` used to discard the error entirely, so a reconcile that
            // never ran and a reconcile that ran clean were the same thing in the log. The exec
            // half answers a dead session with a reject an operator can see; this half has no
            // command lane to answer on, so the log line IS the answer.
            Err(e) if e.credentials_refused() => {
                tracing::error!(
                    target: "vike_fxcm",
                    venue = VENUE.word(),
                    reason = %e,
                    "fxcm reconcile: the ForexConnect session did not open — {CREDENTIALS_REFUSED}"
                );
                // Sent BEFORE this thread ends: the probe's `Err` (the request queue dropping) can
                // only follow it.
                let _ = failed.send(e.kind());
                return;
            }
            Err(e) if retry => {
                tracing::warn!(
                    target: "vike_fxcm",
                    venue = VENUE.word(),
                    reason = %e,
                    "fxcm reconcile: the ForexConnect session still did not open; the next attempt \
                     follows the growing pause"
                );
                let _ = failed.send(e.kind());
                return;
            }
            Err(e) => {
                tracing::error!(
                    target: "vike_fxcm",
                    venue = VENUE.word(),
                    reason = %e,
                    "fxcm reconcile: the ForexConnect session did not open, so this venue-symbol \
                     reconciles NOTHING until a login succeeds (a start retries it with a growing \
                     pause; exec is unaffected)"
                );
                let _ = failed.send(e.kind());
                return;
            }
        };
    serve(&rx, |query| match query {
        Query::Orders => session.orders_json().map(Reply::Json).map_err(|e| e.to_string()),
        Query::Trades => session.trades_json().map(Reply::Json).map_err(|e| e.to_string()),
        Query::OpenTrades => session.open_trades_json().map(Reply::Json).map_err(|e| e.to_string()),
        Query::Balance => {
            session.account().map(|(_, balance)| Reply::Balance(balance)).map_err(|e| e.to_string())
        }
        Query::SystemProperties => session
            .system_properties_json()
            .map(|json| json.map_or(Reply::Missing("forex_connect_system_properties"), Reply::Json))
            .map_err(|e| e.to_string()),
        Query::Offers => Ok(match session.offers_json() {
            Ok(json) => json.map_or(Reply::Missing("forex_connect_offers"), Reply::Json),
            Err(error) => Reply::Failed(error),
        }),
        Query::Subscribe(instrument) => Ok(Reply::Subscribed(session.subscribe_tradable(
            &instrument,
            crate::instrument::subscription::RECONCILE_BUDGET_MS,
        ))),
    });
    // `session` drops here → forex_connect_logout
}

/// One reconcile client for a started (account, canonical symbol). Holds a `Send` request sender to
/// the dedicated session thread (see the module doc's threading note) and that thread's
/// [`JoinHandle`](std::thread::JoinHandle); dropping it drops the sender, which ends the thread and
/// logs the session out, and then WAITS for that to finish. `ReconcileClient`'s methods take `&self` —
/// the sender is `Send + Sync`, so no lock is needed.
///
/// ## ⚠ Why the handle is kept, and why dropping the sender is not enough
///
/// The handle used to be discarded (`.spawn(…).ok()?`) and this type had no `Drop`, so the session
/// thread was DETACHED. `tests/fxcm_smokes/fxcm_reconcile_smoke.rs` then SIGSEGV'd at teardown, 100%
/// reproducibly, after every assertion had passed — `cargo test` exiting 101 on a test that
/// succeeded — while `fxcm_live_smoke`, whose exec client joins its thread through
/// `ExecutionClientActor::stop`, exited 0 in the same session against the same account.
///
/// The backtrace (gdb on the CI box with the SDK staged) is what settles it, and it is a three-thread
/// picture:
///
/// * **the main thread** was inside `_dl_call_fini` → `__cxa_finalize` →
///   `httplib::CertificateTrustedStorageGuard::~CertificateTrustedStorageGuard()` — i.e. `main` had
///   returned and the process was running the SDK libraries' own static destructors;
/// * **this session thread** was still inside `forex_connect_logout` → `StatusListener::wait`, waiting for the
///   logout's `Disconnected` callback;
/// * **the thread that actually faulted** was one of ForexConnect's OWN workers
///   (`gstool3::AThread::threadRunner`), inside `log4cplus::Logger::isEnabledFor` — still logging,
///   against a `log4cplus` whose static state the finalizers above were tearing down.
///
/// So the crash is not "a detached Rust thread races the exit"; it is **the SDK's internal worker
/// threads outliving `main` because the logout that stops them had not finished**. The exec half
/// never showed it because joining is exactly what orders the two: `forex_connect_logout` completes, the
/// session releases, ForexConnect's workers are gone, and only then does `main` return. The join
/// below buys that same ordering here, which is why it is a fix rather than a way to make the smoke
/// look green — the hypothesis it replaces (a race with static destructors that a join would merely
/// hide) is disproven by the middle bullet: this thread had not finished logging out.
///
/// ⚠ The ORDER inside `drop` is load-bearing: the sender must go FIRST. `run_session` loops on
/// `rx.recv()` and only leaves it when every sender is gone, so joining while still holding one
/// deadlocks forever. That is why `tx` is an `Option` — there is no other way to drop a field early
/// — and the only place it becomes `None`.
pub struct ReconcileClientFxcm {
    /// The request port of the session thread: the ONE holder of the sender (a query clones it for the
    /// instant of its `send` and drops the clone before it waits), shared with the registry
    /// ([`crate::account::reads`]) so the gatewayhub's facts lane can ask the same session. `Drop` closes it first.
    port: Arc<Port>,
    /// The session thread, kept so [`Drop`] can wait for `forex_connect_logout` to finish. See the type doc.
    session: Option<std::thread::JoinHandle<()>>,
    /// Canonical vike symbol (e.g. `EURUSD`) every report row is filtered to and stamped with.
    symbol: String,
    /// The registry row this client put in [`crate::account::reads`] under its account's label, taken back out in
    /// `Drop` (only if it is still the registered one).
    registered: Option<(String, Arc<AccountReads>)>,
    /// The pairs the account's engine was admitted on demand and told this client (`admit_symbol`): every pass
    /// reads them beside `symbol` (the module doc's "Admitted pairs").
    admitted: ReconcileAdmittedSymbols,
    /// The host's order table (`AdapterInputs::order_sessions`), the one a report's order client id is parsed into.
    sessions: Arc<OrderSessions>,
}

// --- the factory ---------------------------------------------------------------------------------

/// The venue → `ReconcileClient` factory (the ReconFactory seam) for FXCM: opens [`ReconcileClientFxcm`]'s
/// own dedicated reconcile session (never the exec side's) from an already-resolved [`FxcmConfig`].
/// `None` on any login failure (bad creds / unreachable / no shim loaded, i.e. no ForexConnect SDK)
/// — reconcile stays unwired for this venue-symbol, exec unaffected.
///
/// [`crate::adapter::VenueAdapterFxcm`]'s start calls it, LAZILY behind reconciliation; it was
/// `vike_tradehub_core::make_engine`'s `("fxcm", _)` arm until the venue-adapter contract
/// (docs/decisions/0096) moved that arm into this crate.
/// ⚠ This said "**Not yet wired into `vike_tradehub_core::make_engine`** — that (and the live demo
/// validation) is a separate follow-up" until 2026-09-28; the arm has called it since FXCM joined
/// the reconciled set, and `tests/fxcm_smokes/fxcm_reconcile_smoke.rs` is the live demo proof, run by hand on
/// a box with the SDK staged. (A "stub build" in the failure list above became "no shim loaded"
/// the same day: #1720 deleted the stub on 2026-09-09.)
///
/// `sessions` is the host's order table (`AdapterInputs::order_sessions`) the reports' order client ids are parsed into.
pub fn recon_client(
    config: &FxcmConfig,
    symbol: &str,
    sessions: &Arc<OrderSessions>,
) -> Option<Box<dyn ReconcileClient>> {
    ReconcileClientFxcm::connect(config, symbol, Arc::clone(sessions))
        .map(|c| Box::new(c) as Box<dyn ReconcileClient>)
}

/// [`recon_client`] for the account labelled `account` (`""` = the default): the client also registers its
/// session with [`crate::account::reads`] so the gatewayhub's facts lane can read the account's currency and the
/// current Offers table off this same session (see [`ReconcileClientFxcm::connect_for`]). The adapter's start
/// calls this one.
pub fn reconcile_client_for(
    config: &FxcmConfig,
    symbol: &str,
    account: &str,
    sessions: &Arc<OrderSessions>,
) -> Option<Box<dyn ReconcileClient>> {
    ReconcileClientFxcm::connect_for(config, symbol, account, Arc::clone(sessions))
        .map(|c| Box::new(c) as Box<dyn ReconcileClient>)
}

/// [`reconcile_client_for`] for a LIVE START: a login that fails does not leave the account without
/// reconciliation until a restart. The first attempt is [`reconcile_client_for`]'s, and its failure is
/// the one `error` line; a client is then returned anyway, answering every read with an error (a
/// failed pass changes nothing, and the node says so once) while a thread tries the login again at
/// `crate::reconcile::redial::pause_after`'s growing pauses (held to the FX open while the FX market is closed:
/// `crate::reconcile::redial::pause_to_a_login`), one `warn` line per attempt. The attempt that
/// opens registers the session in [`crate::account::reads`] and reads the account's currency exactly as a
/// start that opened first time does (`crate::reconcile::redial` has the contract).
///
/// `None` when the box has no ForexConnect shim (that answer is cached for the whole process, the loader
/// opens the shim once, so there is nothing to retry), and when the venue REFUSED the login credentials
/// (`crate::reconcile::redial::refuses_credentials`: a retry cannot cure a rotated password and each one is another
/// failed login): reconcile stays unwired for the mount, as before any retry existed. A retry that later
/// meets a refused credential ends the retrying and keeps answering the error.
/// [`reconcile_client_for`] stays the ONE-SHOT form the live smokes use, so a dead demo account still
/// reddens them at the connect.
///
/// Beside the client, the FIRST attempt's failure kind (`None` when it opened): a start that must read over this
/// session tells by it a host the login never reached (asked again by itself) from a refusal (`crate::adapter`'s
/// `mount_value`).
pub fn reconcile_client_redialing_for(
    config: &FxcmConfig,
    symbol: &str,
    account: &str,
    sessions: &Arc<OrderSessions>,
) -> (Option<Box<dyn ReconcileClient>>, Option<ErrorKind>) {
    // This start's place in the order of starts, taken BEFORE its first attempt (which can take 30 s) and
    // used by every retry: a retry that opens after a newer start registered does not replace it.
    let generation = crate::account::reads::next_generation();
    let opened = ReconcileClientFxcm::open(
        config,
        symbol,
        Some(account),
        false,
        generation,
        Arc::clone(sessions),
    );
    let first = match opened {
        Ok(client) => return (Some(Box::new(client)), None),
        Err(ErrorKind::Auth) => return (None, Some(ErrorKind::Auth)),
        Err(kind) => kind,
    };
    if !crate::sdk_available() {
        return (None, Some(first));
    }
    let fx_clock = config.fx_clock.clone();
    let (config, mount, account) = (config.clone(), symbol.to_string(), account.to_string());
    let sessions = Arc::clone(sessions);
    let redial = ReconcileClientRedial::start(
        symbol,
        move || {
            let retried = ReconcileClientFxcm::open(
                &config,
                &mount,
                Some(&account),
                true,
                generation,
                Arc::clone(&sessions),
            );
            match retried {
                Ok(client) => Attempt::Opened(client),
                Err(ErrorKind::Auth) => Attempt::GiveUp,
                Err(_) => Attempt::TryAgain,
            }
        },
        move |failures| pause_to_a_login(fx_clock.as_ref(), failures),
    );
    (Some(Box::new(redial)), Some(first))
}

#[path = "reconcile_tests.rs"]
#[cfg(test)]
mod tests;
