//! VenueRestBybit — signed V5 LINEAR perp submit/cancel + set-leverage. Exact
//! port of `exec/bybit/perp_client.py` (+ the shared crypto_client flow + spot unwrap).
//!
//! Linear deltas: category=linear, positionIdx=0 (one-way; hedge 1/2 is 5f), reduceOnly
//! as a JSON BOOL, qtyStep filters, set-leverage swallowing 110043 ("leverage not
//! modified").
//!
//! Positions, open orders and balance are read by `crate::reconcile`'s `ReconcileClientBybit`,
//! not here.

pub mod per_symbol;

use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{Value, json};

use vike_bridge_core::confirm::{ConfirmByOrderClientId, found_by_state, resolve_confirm};
use vike_bridge_core::rest::{OrderCancelAck, VenueRest, modify_not_sent, refused};
use vike_execution::render_order_key;
use vike_model::events::{Event, OrderAccepted, OrderModified, OrderRejected, OrderSubmitted};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    AccountTier, Contract, OrderClientId, OrderRequest, OrderType, OrderVenueId, SymbolProperties,
    TriggerBy,
};
use vike_order_sessions::OrderSessions;
use vike_venues::venue_delivery_guard::{DeliveryGuardVerdict, delivery_verdict};
use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlRefusal, UrlType, VenueUrls};

use crate::catalog::{derivative_contract, derivative_properties};
use crate::execution::event_mapper::map_order;
use crate::history::Category;
use crate::refusals::RefusalBybitOrder;
use crate::signer::BybitV5Signer;
use crate::transport::client::{FailedRequest, unwrap_envelope};
use crate::transport::error_codes::{
    TAXONOMY, cancel_failed, cancel_says_gone, server_had_trouble,
};
use vike_bridge_core::format::format_to_step_f;
use vike_bridge_core::json::{json_number, json_text};
use vike_bridge_core::refusals::{RefusalBridgeCoreOrder, VenueFailure};
use vike_bridge_core::transport::json::RestTransportJson;
use vike_bridge_core::transport::{E_TIMEOUT_AMBIGUOUS, VenueApiError};

/// A row's venue order id, or `None` when it names none (absent, `null` or empty): where a reply's `orderId`
/// becomes an [`OrderVenueId`], once.
fn order_id_of(row: &Value) -> Option<OrderVenueId> {
    row.get("orderId")
        .filter(|id| !id.is_null())
        .map(json_text)
        .filter(|id| !id.is_empty())
        .map(OrderVenueId::from)
}

/// Canonical venue id — the bybit `venue_time_in_force` row key (tif step-2).
pub const VENUE: vike_model::Venue = vike_model::Venue::Bybit;

pub const PATH_ORDER_CREATE: &str = "/v5/order/create";
/// Single-order status query (open + recently-closed) — used by the audit-T1 requery.
pub const PATH_ORDER_REALTIME: &str = "/v5/order/realtime";
/// Recent CLOSED orders + executions — used by the audit-A3 history replay.
pub const PATH_ORDER_HISTORY: &str = "/v5/order/history";
pub const PATH_EXECUTION_LIST: &str = "/v5/execution/list";
pub const PATH_ORDER_CANCEL: &str = "/v5/order/cancel";
pub const PATH_ORDER_AMEND: &str = "/v5/order/amend";
pub const PATH_ORDER_CREATE_BATCH: &str = "/v5/order/create-batch";
/// Bybit v5 linear batch cap: 20 orders per create-batch request.
pub const BATCH_MAX: usize = 20;
pub const PATH_POSITION_LIST: &str = "/v5/position/list";
pub const PATH_SET_LEVERAGE: &str = "/v5/position/set-leverage";
pub const PATH_ACCOUNT: &str = "/v5/account/wallet-balance";
pub const PATH_INSTRUMENTS: &str = "/v5/market/instruments-info";
pub const PATH_TICKERS: &str = "/v5/market/tickers";
/// What THIS key may do (`result.permissions`, `readOnly`): the live start's withdraw-gate read,
/// [`crate::execution::fetch_key_permissions`].
pub const PATH_QUERY_API: &str = "/v5/user/query-api";
/// PUBLIC (keyless) server clock. The startup preflight's clock leg reads it through
/// `crate::adapter`'s `VenueAdapterBybit::server_time_ms` (the venue-adapter contract's clock read,
/// docs/decisions/0096): bybit stamps `X-BAPI-TIMESTAMP` on every private request
/// and rejects one outside [`BybitV5Signer`]'s `recv_window` with `10002`
/// ([`crate::transport::error_codes`]), so this endpoint answers "would our signed orders be rejected now".
///
/// ⚠ The stamp is the v5 envelope's TOP-LEVEL `"time"` — a JSON NUMBER in epoch ms.
/// `result.timeNano` is a nanosecond STRING and `result.timeSecond` a seconds STRING, so a naive
/// `as_i64()` on either reads the wrong unit or nothing. Measured from the CI box on 2026-08-08, both
/// hosts: `{"retCode":0,…,"result":{"timeSecond":"1786218814","timeNano":"1786218814374677738"},
/// "retExtInfo":{},"time":1786218814374}`.
pub const PATH_TIME: &str = "/v5/market/time";

/// The private socket's path on the `user` `ws` base (`wss://stream.bybit.com` + this).
pub const PATH_PRIVATE_WEBSOCKET: &str = "/v5/private";

/// **The hosts one bybit account dials, resolved ONCE from its `venue_url` rows** ([`endpoints`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BybitUrls {
    /// The account is `live` (mainnet). The account's TYPE, never read off a host: the account-mode
    /// rule (`crate::account::modes::Modes::writes_modes`) and the reject wording decide by it.
    pub mainnet: bool,
    /// The signed REST base: `trade` `rest` at the account's type.
    pub rest: String,
    /// The private socket, [`PATH_PRIVATE_WEBSOCKET`] included: `user` `ws` at the account's type.
    pub ws: String,
}

/// **The hosts this venue's private exec/user-data path binds to**, looked up ONCE per start in the
/// account's rows (`vike_venues::venue_urls::VenueUrls::url`) at the type its tier names
/// (`UrlType::of_tier`: `live` is mainnet, every lower tier demo). Bybit has no
/// `x-simulated-trading`-style header — demo is a wholly separate host — so the type is the entire
/// switch, and a `demo` `trade`/`user` lookup never falls back to a live row.
///
/// ⚠ **The account's tier IS the network for this venue** (decision 0095, as amended) —
/// `crate::adapter`'s `VenueAdapterBybit::start` resolves this from `AdapterInputs::tier` ONCE per
/// start; the resolved [`BybitUrls`] is then threaded into every adapter site that needs it (the
/// grid pre-fetch, the exec spawn, the funding poller, the recon client) instead of each spawned
/// thread reading anything for itself, and the start's clock read takes the same answer.
///
/// # Errors
/// The refusal naming the missing row: the account does NOT RUN.
pub fn endpoints(urls: &VenueUrls, tier: AccountTier) -> Result<BybitUrls, UrlRefusal> {
    let ty = UrlType::of_tier(tier);
    Ok(BybitUrls {
        mainnet: ty == UrlType::Live,
        rest: urls.url(ty, UrlChannel::Trade, UrlProtocol::Rest, "")?.to_string(),
        ws: format!(
            "{}{PATH_PRIVATE_WEBSOCKET}",
            urls.url(ty, UrlChannel::User, UrlProtocol::Websocket, "")?
        ),
    })
}

/// The release seed's [`endpoints`] at `tier`: the rows a fresh box holds, for a test or a smoke.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn seed_endpoints(tier: AccountTier) -> BybitUrls {
    endpoints(&VenueUrls::seed(VENUE.word()), tier).expect("the seed holds every bybit row")
}

#[path = "endpoint_switch_tests.rs"]
#[cfg(test)]
mod endpoint_switch_tests;

const LEVERAGE_NOT_MODIFIED: i64 = 110043; // already at target — benign

/// One row of [`parse_bybit_perp_instruments`]: the grid and the typed contract
/// (`crates/bridges/bybit/src/catalog.rs`'s `derivative_properties`/`derivative_contract`, the same
/// two calls the picker's rows are built from), plus base_asset from baseCoin.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BybitInstrument {
    pub properties: SymbolProperties,
    /// **What this row IS**, read off its own fields — margining from `contractType`, the settle
    /// asset from `settleCoin`, a dated future's expiry from `deliveryTime`. `None` when the row
    /// names no contract this crate can type (a spot row, an unknown `contractType`, no
    /// `settleCoin`). Decided by `crates/bridges/bybit/src/catalog.rs`'s `derivative_contract`,
    /// which the catalog's picker rows call too, so the two planes cannot disagree about it.
    pub contract: Option<Contract>,
    pub base_asset: String,
    /// The venue's published account-leverage CEILING for this symbol —
    /// `leverageFilter.maxLeverage`, a decimal STRING (`"100.00"` for BTCUSDT, verified live
    /// 2026-08-05). `None` when the row carries no `leverageFilter` or an unparseable value.
    ///
    /// Deliberately NOT a [`SymbolProperties`] field, following `vike_hyperliquid`'s explicit
    /// precedent ("`max_leverage` is NOT a `SymbolProperties` field — it stays on the
    /// `InstrumentRef`"): `SymbolProperties` is persisted in the `kind=properties` PIT series, so
    /// a field there costs a Parquet codec-column decision, and nothing downstream ROUNDS with a
    /// leverage. Its ONE consumer is `vike_bridge_core::leverage::clamp_to_venue_cap`, at the
    /// exec thread's startup `set_leverage`.
    ///
    /// The sibling `leverageFilter.minLeverage` (`"1"`) and `leverageStep` (`"0.01"`) are
    /// deliberately NOT parsed: nothing clamps upward or snaps a leverage to a step today, and an
    /// unused parsed field reads as a supported capability. Add them with their consumer.
    pub max_leverage: Option<f64>,
    /// **The venue's own `contractType` for this row, verbatim** — `"LinearPerpetual"`,
    /// `"InversePerpetual"`, `"LinearFutures"`, `"InverseFutures"`. `None` when the row carries
    /// none (a spot row, or a shape the venue changed).
    ///
    /// ⚠ **It names the BOOK, and the request's category does not.** MEASURED 2026-09-16:
    /// `instruments-info?category=linear&symbol=XRPUSD` ANSWERS, with
    /// `contractType: "InversePerpetual"` and `settleCoin: "XRP"` — so the exec grid fetch's
    /// `category: "linear"` literal does not fail loudly on an inverse symbol, it succeeds and
    /// returns a coin-settled grid (`qtyStep=1`, `minOrderQty=1` — USD contracts). Its consumers are
    /// `crates/bridges/bybit/src/execution/mod.rs`'s `non_linear_perpetual_refusal` (a word no book is signed
    /// for), `mount_money` (a coin-margined mount: the inverse book and contract value) and
    /// `crate::instrument::class::category_of_contract_type` (the book of an admitted symbol).
    pub contract_type: Option<String>,
}

/// Every row of one `instruments-info` `{result:{list}}` page, keyed by its upper-cased symbol —
/// the exec plane's grid map. Unlike the catalog it gates on NOTHING (no `status`, no
/// `contractType`): the exec thread asks for one symbol and must see whatever the venue answered,
/// which is what lets [`crate::execution::mount_money`] read an `InversePerpetual` row the
/// `category: "linear"` request was answered with.
///
/// The grid and the [`BybitInstrument::contract`] are `crates/bridges/bybit/src/catalog.rs`'s
/// `derivative_properties`/`derivative_contract` — the class of the grid is the contract's
/// (`Contract::class`), so the stored class, the typed contract and the picker row are one
/// decision. Its doc records why the margining is the ROW's `contractType`, never the request's
/// `category`.
pub fn parse_bybit_perp_instruments(payload: &Value) -> IndexMap<String, BybitInstrument> {
    let mut out = IndexMap::new();
    let rows = payload.get("result").and_then(|r| r.get("list")).and_then(|l| l.as_array());
    for entry in rows.unwrap_or(&vec![]) {
        let symbol = entry.get("symbol").and_then(|s| s.as_str()).unwrap_or("").to_uppercase();
        if symbol.is_empty() {
            continue;
        }
        let contract = derivative_contract(entry);
        out.insert(
            symbol,
            BybitInstrument {
                properties: derivative_properties(entry, contract.as_ref()),
                contract,
                base_asset: entry
                    .get("baseCoin")
                    .and_then(|b| b.as_str())
                    .unwrap_or("")
                    .to_string(),
                // The account-leverage ceiling. `Option`, NOT the `number` closure's absent-is-0.0
                // convention: `0.0` here would be indistinguishable from "the venue says you may
                // not use leverage at all", and the ONE consumer
                // (`vike_bridge_core::leverage::clamp_to_venue_cap`) must be able to tell
                // "unknown, change nothing" from a real ceiling.
                max_leverage: entry
                    .get("leverageFilter")
                    .and_then(|d| d.get("maxLeverage"))
                    .and_then(json_number),
                // Carried, never interpreted here. Its one consumer is the exec thread's refusal.
                contract_type: entry
                    .get("contractType")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            },
        );
    }
    out
}

#[path = "leverage_cap_tests.rs"]
#[cfg(test)]
mod leverage_cap_tests;

#[path = "asset_class_tests.rs"]
#[cfg(test)]
mod asset_class_tests;

pub struct VenueRestBybit<T: RestTransportJson> {
    pub signer: BybitV5Signer,
    pub transport: T,
    pub base_url: String,
    /// The account is `live` ([`BybitUrls::mainnet`], the account's type): a refusal is worded for an
    /// account whose modes the bridge never changes (`crate::account::modes::order_reject_reason`).
    pub mainnet: bool,
    /// The VENUE's name of the instrument (`BTCUSDT`, `BTCPERP`, never the user's `BTCUSDT.P` or `BTCUSDC.P`): what
    /// goes on the wire.
    pub symbol: String,
    pub properties: SymbolProperties,
    pub leverage: f64,
    /// **The V5 book every per-symbol call of this client names** (decision 0231): `linear` for the mounted
    /// symbol and a dated linear future, `inverse` for a coin-margined contract, `spot` for a pair. A client is
    /// one book, built from the venue's own `contractType` word (or, with no grid fetched, from the user name's
    /// kept row: `crate::instrument::class::venue_symbol`), so no call can sign in a book its symbol is not in.
    pub category: Category,
    /// The host's order table (`AdapterInputs::order_sessions`): every `orderLinkId` the venue answers is read back
    /// here into the key its events carry, and the inherent builders and the batch render a request's key here (a
    /// `VenueRest` door renders in the table it is handed).
    pub sessions: Arc<OrderSessions>,
}

/// The lent grid (G4), as it is: the cell is filled from the same `instruments-info` row parser the client was built on.
impl<T: RestTransportJson> vike_bridge_core::grid_cell::GridBorrower for VenueRestBybit<T> {
    fn regrid(&mut self, grid: SymbolProperties) {
        self.properties = grid;
    }
}

impl<T: RestTransportJson> VenueRestBybit<T> {
    /// The `(category, venue symbol)` a USER name is read in when this client is asked about ANOTHER symbol of the
    /// account (the replay of an admitted symbol runs on the mounted client): its KEPT row's
    /// (`crate::instrument::class::venue_symbol`), or the refusal in words, never this client's book (a read in
    /// the wrong book answers an empty list).
    fn book_of(symbol: &str) -> Result<(&'static str, String), VenueApiError> {
        crate::instrument::class::venue_symbol(symbol)
            .map(|(wire, book)| (book.wire(), wire))
            .map_err(|msg| VenueApiError {
                code: crate::execution::E_NO_INSTRUMENT_ROW,
                msg,
                http_status: None,
            })
    }

    /// One history list (`order/history`, `execution/list`) of one `(category, wire)`, on the short-timeout
    /// requery transport: the raw `result.list` array.
    fn history_list(
        &self,
        path: &str,
        category: &str,
        wire: &str,
        limit: u32,
    ) -> Result<Value, VenueApiError> {
        let params: Vec<(&str, Value)> =
            vec![("category", json!(category)), ("symbol", json!(wire)), ("limit", json!(limit))];
        let response =
            self.transport.signed_requery(&self.base_url, path, "GET", &params, &self.signer)?;
        Ok(unwrap_envelope(response)?.get("list").cloned().unwrap_or(json!([])))
    }

    /// The order a cancel, a modify and a by-id query name, and the one a failed create is named by
    /// ([`FailedRequest`]: the order's own terms are on the order).
    fn order_scope(&self, order_client_id: &str) -> [(&'static str, Value); 3] {
        [
            ("category", json!(self.category.wire())),
            ("symbol", json!(self.symbol)),
            ("orderLinkId", json!(order_client_id)),
        ]
    }

    fn call(
        &self,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
    ) -> Result<Value, VenueApiError> {
        let response = self.transport.signed(&self.base_url, path, method, params, &self.signer)?;
        unwrap_envelope(response)
    }

    /// Audit A3 resync: recent CLOSED orders (`GET /v5/order/history`) for the post-reconnect
    /// history replay, on the short-timeout requery transport. Returns the raw `result.list` array.
    pub fn get_order_history(&self, limit: u32) -> Result<Value, VenueApiError> {
        self.history_list(PATH_ORDER_HISTORY, self.category.wire(), &self.symbol, limit)
    }

    /// [`Self::get_order_history`] for ANOTHER symbol of the account, by its USER name (an admitted one: the
    /// resync and the gap-sentinel replay each symbol the engine trades, `crate::execution::bybit_history_events_of`).
    /// The request is the mounted symbol's, byte for byte, with that symbol's book and venue name ([`Self::book_of`]).
    pub fn get_order_history_for(&self, symbol: &str, limit: u32) -> Result<Value, VenueApiError> {
        let (category, wire) = Self::book_of(symbol)?;
        self.history_list(PATH_ORDER_HISTORY, category, &wire, limit)
    }

    /// Audit A3 resync: recent executions (`GET /v5/execution/list`) for the history replay.
    pub fn get_execution_history(&self, limit: u32) -> Result<Value, VenueApiError> {
        self.history_list(PATH_EXECUTION_LIST, self.category.wire(), &self.symbol, limit)
    }

    /// [`Self::get_execution_history`] for ANOTHER symbol of the account (see
    /// [`Self::get_order_history_for`]).
    pub fn get_execution_history_for(
        &self,
        symbol: &str,
        limit: u32,
    ) -> Result<Value, VenueApiError> {
        let (category, wire) = Self::book_of(symbol)?;
        self.history_list(PATH_EXECUTION_LIST, category, &wire, limit)
    }

    /// Audit T1: re-query one order by orderLinkId (= our idempotent order_client_id) on the
    /// short-timeout requery transport, to resolve an ambiguous submit into a NON-phantom outcome.
    /// TWO-STAGE, because `/v5/order/realtime` only retains OPEN + recently-closed orders: a submit
    /// that FILLED-AND-CLOSED just outside that retention window returns EMPTY there, so concluding
    /// "absent" from realtime alone would phantom-reject a REAL live position. We therefore FALL BACK
    /// to `/v5/order/history` (the CLOSED/filled endpoint) on an empty realtime, and only report
    /// absent when BOTH are empty. `Ok(Some((id, row)))` = venue HAS the order (live, or filled/closed):
    /// its venue id and its row, which the active confirm reads by state and the submit-timeout path by
    /// the id alone (a fill, if any, follows on the user-data / A3 lane); `Ok(None)` =
    /// both endpoints confirm absent → the true terminal reject (the active confirm: only for a dispatched order client id);
    /// `Err` = the query itself failed → silence on both paths, never a false terminal; the stuck-order
    /// ladder decides. The history fallback rides the same
    /// gate-exempt short-timeout requery transport and only ever fires on the rare ambiguous submit.
    fn query_order_orderlinkid(
        &self,
        order_client_id: &str,
    ) -> Result<Option<(OrderVenueId, Value)>, VenueApiError> {
        match self.query_order_status(PATH_ORDER_REALTIME, order_client_id)? {
            Some(found) => Ok(Some(found)),
            // realtime is an OPEN-orders view — empty ≠ absent for a filled-and-closed order that
            // dropped off its retention window. Confirm against history before concluding absent.
            None => self.query_order_status(PATH_ORDER_HISTORY, order_client_id),
        }
    }

    /// Signed by-orderLinkId single-order lookup against a status endpoint (`/v5/order/realtime` OR
    /// `/v5/order/history`), on the short-timeout requery transport. `Ok(Some((id, row)))` = the first
    /// matching row and its venue `orderId`; `Ok(None)` = a real, EMPTY `result.list` (Bybit returns no
    /// not-found error code for a by-id miss); `Err` = the re-query itself failed, or the answer has
    /// no `list` or names no order, which says nothing about it. Both endpoints
    /// share the `{category, symbol, orderLinkId}` request and the `result.list` reply shape. A failed request's
    /// message is [`FailedRequest`]'s words (its code kept).
    fn query_order_status(
        &self,
        path: &str,
        order_client_id: &str,
    ) -> Result<Option<(OrderVenueId, Value)>, VenueApiError> {
        let params = self.order_scope(order_client_id);
        let result = self
            .transport
            .signed_requery(&self.base_url, path, "GET", &params, &self.signer)
            .and_then(unwrap_envelope)
            .map_err(|e| FailedRequest::new("GET", path, &params, e).into_venue_error())?;
        let says_nothing = |what: &str| VenueApiError {
            code: E_TIMEOUT_AMBIGUOUS,
            msg: format!("GET {path} answered 2xx with no {what}"),
            http_status: None,
        };
        let list =
            result.get("list").and_then(|l| l.as_array()).ok_or_else(|| says_nothing("list"))?;
        let Some(row) = list.first() else { return Ok(None) };
        let id = order_id_of(row).ok_or_else(|| says_nothing("orderId"))?;
        Ok(Some((id, row.clone())))
    }

    /// Resolve an ambiguous (timed-out) submit into a NON-phantom event (audit T1). `code` is what left
    /// it unknown: after a code that says the server had trouble ([`server_had_trouble`]) a query that
    /// FAILS too says nothing, because a restarting venue most likely took nothing and an id-less accept
    /// is a phantom no sweep ever finds; the order stays pre-ack for the watchdog's confirm and backstop.
    /// `order_link_id` is the `orderLinkId` the submit was sent under ([`Self::order_params`]), asked by.
    fn resolve_ambiguous_submit(
        &self,
        request: &OrderRequest,
        order_link_id: &OrderClientId,
        code: i64,
    ) -> Vec<Event> {
        let query = self.query_order_orderlinkid(order_link_id.as_str());
        if server_had_trouble(code)
            && let Err(e) = &query
        {
            tracing::warn!(
                target: "vike_bybit::execution::rest", order_client_id = %order_link_id, code,
                query_code = e.code, "the venue had trouble and the re-query failed too; saying nothing"
            );
            return Vec::new();
        }
        let id = query.map(|found| found.map(|(id, _row)| id));
        vike_bridge_core::resolve_ambiguous_submit(request.order_client_id, request.timestamp, id)
            .into_iter()
            .collect()
    }

    /// POST set-leverage (one-way: buy == sell). Swallows 110043 (already at target).
    pub fn set_leverage(&self) -> Result<(), FailedRequest> {
        // A spot pair has no leverage to set (decision 0231): nothing is sent.
        if self.category == Category::Spot {
            return Ok(());
        }
        // Python str(self._leverage) — a float formats as "2.0"
        let leverage = vike_bridge_core::format::py_f64_str(self.leverage);
        let params: Vec<(&str, Value)> = vec![
            ("category", json!(self.category.wire())),
            ("symbol", json!(self.symbol)),
            ("buyLeverage", json!(leverage)),
            ("sellLeverage", json!(leverage)),
        ];
        match self.call(PATH_SET_LEVERAGE, "POST", &params) {
            Ok(_) => Ok(()),
            Err(exc) if exc.code == LEVERAGE_NOT_MODIFIED => Ok(()),
            Err(exc) => Err(FailedRequest::new("POST", PATH_SET_LEVERAGE, &params, exc)),
        }
    }

    /// **What a SPOT pair's conditional order cannot say is refused whole, with the reason** (decision 0231).
    /// The spot book's conditional is `orderFilter=StopOrder` with a `triggerPrice`, and it takes neither
    /// `triggerDirection` nor `triggerBy` ("valid for `linear` & `inverse`",
    /// https://bybit-exchange.github.io/docs/v5/order/create-order), so [`Self::build_order_params`] builds the
    /// spot stop-limit and the two take-profits on it, and these stay refused:
    ///
    /// - a `stop` (a conditional `Market` closing at a loss): the spot conditional was built for the stop-limit and
    ///   the take-profits (wave 2 of the order kinds), and the stop's opening is a one-line change here once a demo
    ///   pass has placed one;
    /// - a conditional asked to trigger on the mark or the index price: the spot wire names no source, so the
    ///   venue's own (the last price, as the derivatives' `LastPrice` default) would be a silent substitute.
    ///
    /// The terminal `OrderRejected` is the one `deny_unsupported_time_in_force` shapes use.
    fn spot_stop_refusal(&self, request: &OrderRequest) -> Option<Event> {
        if self.category != Category::Spot {
            return None;
        }
        let (kind, symbol) = (request.order_type.clone(), self.symbol.clone());
        let why = match (&request.order_type, request.trigger_by) {
            (OrderType::Stop, _) => RefusalBybitOrder::SpotStopUnbuilt { kind, symbol },
            (trigger, Some(by @ (TriggerBy::Mark | TriggerBy::Index))) if trigger.is_trigger() => {
                RefusalBybitOrder::SpotTriggerSource { kind, symbol, by: format!("{by:?}") }
            }
            _ => return None,
        };
        Some(Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: why.checked_error().map(vike_errors::NestedError::new),
        }))
    }

    /// **A kind [`Self::build_order_params`] does not build is refused whole, by name**: a `market_to_limit` or a
    /// word outside the known kinds would otherwise go out as a plain `Market` (the builder's `orderType` has two
    /// words), filling at once an order its sender meant to wait or bound. The capability row refuses both before
    /// an order reaches a bridge; this is the bridge's own floor under it, and a kind added to the model later is
    /// refused here until it is built.
    fn unbuilt_kind_refusal(request: &OrderRequest) -> Option<Event> {
        let built = matches!(
            request.order_type,
            OrderType::Market
                | OrderType::Limit
                | OrderType::Stop
                | OrderType::StopLimit
                | OrderType::TakeProfit
        );
        (!built).then(|| {
            let why = RefusalBybitOrder::UnbuiltKind { kind: request.order_type.clone() };
            Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id: request.order_client_id,
                timestamp: request.timestamp,
                error: why.checked_error().map(vike_errors::NestedError::new),
            })
        })
    }

    /// **A conditional order whose lifetime it cannot carry is refused whole, by name**, never sent with no
    /// `timeInForce`, which silently changes the order. `deny_unsupported_time_in_force` judges a plain limit's only; the
    /// core's preflight refuses these first, and this is the bridge's own floor under it.
    ///
    /// - A stop-limit or a limit-if-touched: the limit's `timeInForce` is bybit's `venue_time_in_force` row, and a lifetime
    ///   the row says `Unsupported` (`Gtd`, `Day`, `AtOpen`, `AtClose`) would rest as the venue's GTC.
    /// - A stop or a market-if-touched (a conditional `Market`, which carries no lifetime): an AUCTION lifetime
    ///   (`AtOpen`, `AtClose`), since bybit has none and the order would fire as a plain conditional. A stop's
    ///   `Gtd`/`Day` keep their old path (sent with no lifetime, as before the auction lifetimes existed).
    fn conditional_time_in_force_refusal(request: &OrderRequest) -> Option<Event> {
        let tif = request.time_in_force;
        let (kind, word) = (request.order_type.clone(), format!("{tif:?}"));
        let why = match (&request.order_type, request.price.is_some()) {
            (OrderType::StopLimit, _) | (OrderType::TakeProfit, true)
                if vike_venues::venue_time_in_force::venue_time_in_force(VENUE, tif)
                    == vike_venues::venue_time_in_force::TimeInForceOutcome::Unsupported =>
            {
                RefusalBybitOrder::ConditionalLimitLifetime { kind, tif: word }
            }
            (OrderType::Stop, _) | (OrderType::TakeProfit, false) if tif.is_auction() => {
                RefusalBybitOrder::ConditionalAuction { kind, tif: word }
            }
            _ => return None,
        };
        Some(Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: why.checked_error().map(vike_errors::NestedError::new),
        }))
    }

    /// **The delivery guard, per order** (`vike_venues::venue_delivery_guard::delivery_verdict`, okx's rule for every
    /// venue): on a dated contract (the delivery day its USER name states) an OPENING order is refused inside the last
    /// day and every order once it was delivered; a reduce-only order is taken until then, so no position is trapped
    /// at the delivery the venue settles and this adapter does not fold.
    fn delivery_refusal(request: &OrderRequest, now_ms: i64) -> Option<Event> {
        let why = match delivery_verdict(VENUE.word(), &request.symbol, now_ms, request.reduce_only)
        {
            DeliveryGuardVerdict::Taken => return None,
            DeliveryGuardVerdict::OpeningInsideWindow { left_ms } => {
                RefusalBybitOrder::DeliveryWindow {
                    symbol: request.symbol,
                    hours: left_ms / vike_model::MS_PER_HOUR,
                }
            }
            DeliveryGuardVerdict::Delivered => {
                RefusalBybitOrder::Delivered { symbol: request.symbol }
            }
        };
        Some(Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: why.checked_error().map(vike_errors::NestedError::new),
        }))
    }

    /// Pure, golden-gated: Buy/Sell + Limit/Market casing, orderLinkId as the client id,
    /// positionIdx 0 (int), reduceOnly BOOL. A `stop_limit` is a conditional `Limit`: the limit's
    /// `timeInForce` and `price`, plus the stop's trigger words. A `take_profit` is the same conditional
    /// firing the OTHER way (a BUY on a fall): a `Limit` at its `price` when it has one (limit-if-touched),
    /// else a `Market` (market-if-touched). On a spot pair the trigger words are `triggerPrice` and
    /// `orderFilter StopOrder` alone ([`Self::spot_stop_refusal`] says why).
    /// The `orderLinkId` is the request's key rendered by this client's table ([`Self::sessions`]).
    pub fn build_order_params(&self, request: &OrderRequest) -> Vec<(&'static str, Value)> {
        self.order_params(request, &self.sessions.render(request.order_client_id))
    }

    /// [`Self::build_order_params`] with the order named `order_link_id` on the wire: its key rendered by a session
    /// table (plan D's N5″; bybit's `orderLinkId` is that text as it is).
    fn order_params(
        &self,
        request: &OrderRequest,
        order_link_id: &OrderClientId,
    ) -> Vec<(&'static str, Value)> {
        let is_limit = match request.order_type {
            OrderType::Limit | OrderType::StopLimit => true,
            OrderType::TakeProfit => request.price.is_some(),
            _ => false,
        };
        let spot = self.category == Category::Spot;
        let mut params: Vec<(&'static str, Value)> = vec![
            ("category", json!(self.category.wire())),
            ("symbol", json!(self.symbol)),
            ("side", json!(if request.side > 0 { "Buy" } else { "Sell" })),
            ("orderType", json!(if is_limit { "Limit" } else { "Market" })),
            ("qty", json!(format_to_step_f(request.qty, self.properties.step_size))),
            ("orderLinkId", json!(order_link_id)),
        ];
        if spot {
            // SPOT (decision 0231, MEASURED on the demo host 2026-10-30): a spot order has no position index and
            // no reduce-only word; and a MARKET order's `qty` is read as QUOTE currency on a buy unless
            // `marketUnit` says base (13 USDT of DOGE bought for `qty 13`, the echo says `marketUnit
            // quoteCoin`), so a market order always states the base coin: the engine's quantity is the base's.
            // (A reduce-only request needs no flag: a spot sale cannot exceed the coin held, the venue answers
            // 170131 otherwise.)
            if !is_limit {
                params.push(("marketUnit", json!("baseCoin")));
            }
        } else {
            params.push(("positionIdx", json!(0)));
            params.push(("reduceOnly", json!(request.reduce_only)));
        }
        if is_limit {
            // tif step-2 (FLIPPED): the Limit path consumes bybit's `venue_time_in_force` row —
            // GTC/IOC/FOK map 1:1 (a default/GTC request emits the same timeInForce=GTC bytes
            // as the pre-flip hardcode, pinned in `r6_bybit_parity.rs`). An Unsupported TIF
            // (GTD/Day, gated at submit by `deny_unsupported_time_in_force`) that reaches this builder
            // anyway emits NO timeInForce — the venue's server default rules, and the submit
            // gate is the loud guard.
            match vike_venues::venue_time_in_force::venue_time_in_force(
                VENUE,
                request.time_in_force,
            ) {
                vike_venues::venue_time_in_force::TimeInForceOutcome::Mapped(w)
                | vike_venues::venue_time_in_force::TimeInForceOutcome::Coerced {
                    wire: w, ..
                } => {
                    params.push(("timeInForce", json!(w)));
                }
                vike_venues::venue_time_in_force::TimeInForceOutcome::Ignored { wire } => {
                    params.push(("timeInForce", json!(wire)));
                }
                vike_venues::venue_time_in_force::TimeInForceOutcome::NotEmitted
                | vike_venues::venue_time_in_force::TimeInForceOutcome::Unsupported => {}
            }
            params.push((
                "price",
                json!(format_to_step_f(request.price.unwrap_or(0.0), self.properties.tick_size)),
            ));
        }
        // `order_type:"stop"` (bracket SL) → a native conditional (trigger) order on the SAME create
        // endpoint: a Market that fires at triggerPrice; a `stop_limit` is the same conditional firing
        // as the Limit above. Direction from the side — a BUY stop (closing a short) fires as price
        // RISES (1); a SELL stop (closing a long) as it FALLS (2); a `take_profit` the opposite way (a
        // BUY on a fall, a SELL on a rise).
        // Additive: the golden limit/market cases never carry a trigger, so their bytes are unchanged.
        if !matches!(
            request.order_type,
            OrderType::Stop | OrderType::StopLimit | OrderType::TakeProfit
        ) {
            return params;
        }
        params.push((
            "triggerPrice",
            json!(format_to_step_f(
                request.trigger_price.unwrap_or(0.0),
                self.properties.tick_size
            )),
        ));
        if spot {
            // The spot conditional (https://bybit-exchange.github.io/docs/v5/order/create-order: "`StopOrder`:
            // Spot conditional order, the assets will not be occupied until the price of the underlying asset
            // reaches the trigger price"): no direction and no source word, the venue reads both itself.
            // ⚠ Unmeasured: the page states no spot direction rule. Read off the derivative one ("triggerPrice >
            // market price" to fire on a rise), the venue fires a spot conditional toward the side of the market
            // its trigger sat on when placed, so a trigger already crossed at placement (a BUY take-profit above
            // the market) waits for a RISE, where the derivative wire states the fall its kind means.
            params.push(("orderFilter", json!("StopOrder")));
        } else {
            let rises = (request.side > 0) != (request.order_type == OrderType::TakeProfit);
            params.push(("triggerDirection", json!(if rises { 1 } else { 2 })));
            // Trigger-source law: a requested `trigger_by` consumes bybit's
            // `vike_bridge_core::trigger::venue_trigger_by` row — V5 `triggerBy` expresses all
            // three sources, so nothing is ever denied here. `None` keeps the historical
            // "LastPrice" hardcode byte-identically (the venue's own default is also last, but
            // the explicit param is the pinned pre-field wire shape — never dropped).
            let trigger_by = request
                .trigger_by
                .and_then(|s| vike_bridge_core::trigger::venue_trigger_by(VENUE, s).wire())
                .unwrap_or("LastPrice");
            params.push(("triggerBy", json!(trigger_by)));
        }
        params
    }

    /// Native modify (POST /v5/order/amend): re-price and/or re-size a resting order in place.
    /// `qty`/`price` are step/tick-formatted like submit; the client id is `orderLinkId`. Returns
    /// `[OrderModified]` on the venue's ack; a non-terminal `OrderModifyRejected` (venue reason) on failure (order keeps its terms). RUST-NATIVE,
    /// no Python twin. A text door: the events name the order by its key in [`Self::sessions`].
    pub fn modify_order(
        &self,
        order_client_id: &OrderClientId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Vec<Event> {
        self.modify(order_client_id, new_qty, new_price, None)
    }

    /// [`Self::modify_order`] that may also move a conditional order's TRIGGER: `new_trigger_price` is the
    /// modify's `triggerPrice`, tick-formatted, which the venue's page gives perps, futures AND spot ("For spot,
    /// it is the TP/SL and Conditional order trigger price", https://bybit-exchange.github.io/docs/v5/order/amend-order).
    /// The `OrderModified` echoes the three as given: `vike_model::modified_prices` folds them on the order.
    /// With `None` it is `modify_order` byte for byte.
    pub fn modify(
        &self,
        order_client_id: &OrderClientId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
    ) -> Vec<Event> {
        let key = self.sessions.parse(order_client_id.as_str());
        self.amend(key, order_client_id, new_qty, new_price, new_trigger_price)
    }

    /// [`Self::modify`] of the order keyed `key`, named `order_link_id` on the wire (its key rendered): every event
    /// names it by `key`.
    fn amend(
        &self,
        key: OrderIdKey,
        order_link_id: &OrderClientId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
    ) -> Vec<Event> {
        let mut params: Vec<(&str, Value)> = self.order_scope(order_link_id.as_str()).to_vec();
        if let Some(q) = new_qty {
            params.push(("qty", json!(format_to_step_f(q, self.properties.step_size))));
        }
        if let Some(p) = new_price {
            params.push(("price", json!(format_to_step_f(p, self.properties.tick_size))));
        }
        if let Some(t) = new_trigger_price {
            params.push(("triggerPrice", json!(format_to_step_f(t, self.properties.tick_size))));
        }
        // `Self::call`, with the envelope's `time` (epoch ms, the venue's stamp of its answer, a refusal's
        // too) read first.
        let reply =
            self.transport.signed(&self.base_url, PATH_ORDER_AMEND, "POST", &params, &self.signer);
        let stated = reply.as_ref().ok().and_then(|r| r.get("time")).and_then(Value::as_i64);
        match reply.and_then(unwrap_envelope) {
            Ok(result) => vec![Event::OrderModified(OrderModified {
                order_client_id: key,
                venue_order_id: result
                    .get("orderId")
                    .and_then(|v| match v {
                        Value::String(s) => Some(s.clone()),
                        _ => None,
                    })
                    .map(Into::into),
                new_qty,
                new_price,
                new_trigger_price,
                timestamp: vike_bridge_core::rest::modify_answer_time(stated),
            })],
            // A refused modify keeps the order's terms, but the refusal must not vanish: a
            // NON-terminal advisory carrying the venue's reason (same shape as binance/aster perp), in
            // `FailedRequest`'s words.
            Err(exc) => {
                let refused = FailedRequest::new("POST", PATH_ORDER_AMEND, &params, exc);
                let err = refused
                    .error
                    .clone()
                    .outcome_unknown_when(|code| TAXONOMY.submit_outcome_unknown(code));
                // the shared modify rule over `FailedRequest`'s words, which are OURS: never the venue's `Said`
                let why: Box<dyn vike_errors::ErrorEnum> =
                    match RefusalBridgeCoreOrder::modify_failed(&VenueApiError {
                        msg: refused.to_string(),
                        ..err.clone()
                    }) {
                        RefusalBridgeCoreOrder::Said { .. } => Box::new(refused.refusal()),
                        unknown => Box::new(unknown),
                    };
                let ts = vike_bridge_core::rest::modify_answer_time(stated);
                vec![vike_bridge_core::rest::modify_refused(key, err.refusal(), why, ts)]
            }
        }
    }

    /// Native batch-submit (POST /v5/order/create-batch). The body is `{category, request:[…]}` —
    /// an object wrapping the order array, so it rides the flat param map (no raw-body signer
    /// needed). Emits OrderSubmitted per order, then per-order Accepted|Rejected: the top-level
    /// `retCode` gates the whole batch; individual outcomes come from `retExtInfo.list[i].code`
    /// (0 = ok, orderId from `result.list[i]`), matched by request order. Chunks at BATCH_MAX.
    /// RUST-NATIVE, no Python twin.
    pub fn submit_batch(&self, requests: &[OrderRequest]) -> Vec<Event> {
        let mut events: Vec<Event> = Vec::with_capacity(requests.len() * 2);
        for r in requests {
            events.push(Event::OrderSubmitted(OrderSubmitted {
                order_client_id: r.order_client_id,
                timestamp: r.timestamp,
            }));
        }
        // tif step-2 gate, per order: a TIF bybit cannot express (GTD/Day) is a LOUD terminal
        // reject and its order never enters a wire chunk; the supported rest batch as before.
        // Each order goes with its `orderLinkId`, its key rendered by this client's table.
        let mut sendable: Vec<(&OrderRequest, OrderClientId)> = Vec::with_capacity(requests.len());
        let now = vike_model::now_ms();
        for r in requests {
            match vike_venues::venue_time_in_force::deny_unsupported_time_in_force(VENUE, r)
                .or_else(|| self.spot_stop_refusal(r))
                .or_else(|| Self::unbuilt_kind_refusal(r))
                .or_else(|| Self::conditional_time_in_force_refusal(r))
                .or_else(|| Self::delivery_refusal(r, now))
            {
                Some(reject) => events.push(reject),
                None => match render_order_key(&self.sessions, r.order_client_id) {
                    Ok(order_link_id) => sendable.push((r, order_link_id)),
                    // the reject alone: its `OrderSubmitted` is above
                    Err(_) => events.extend(refused(r, vike_execution::execution_engine::RefusalExecutionOrder::OrderKeyNotInTable).pop()),
                },
            }
        }
        for chunk in sendable.chunks(BATCH_MAX) {
            let order_objs: Vec<Value> = chunk
                .iter()
                .map(|(r, order_link_id)| {
                    Value::Object(
                        self.order_params(r, order_link_id)
                            .into_iter()
                            // `category` is the top-level batch field, not a per-order one
                            .filter(|(k, _)| *k != "category")
                            .map(|(k, v)| (k.to_string(), v))
                            .collect(),
                    )
                })
                .collect();
            let params: Vec<(&str, Value)> = vec![
                ("category", json!(self.category.wire())),
                ("request", Value::Array(order_objs)),
            ];
            // raw envelope (not `call`): per-order status lives in retExtInfo, a sibling of result
            match self.transport.signed(
                &self.base_url,
                PATH_ORDER_CREATE_BATCH,
                "POST",
                &params,
                &self.signer,
            ) {
                Ok(envelope) => {
                    // a body with no `retCode` says nothing about the chunk: it may rest, so ask
                    let Some(ret_code) = envelope.get("retCode").and_then(|c| c.as_i64()) else {
                        for (r, order_link_id) in chunk {
                            events.extend(self.resolve_ambiguous_submit(
                                r,
                                order_link_id,
                                E_TIMEOUT_AMBIGUOUS,
                            ));
                        }
                        continue;
                    };
                    if ret_code != 0 {
                        // HTTP 200 + a status-unknown retCode: the batch may have landed — re-query each.
                        if TAXONOMY.submit_outcome_unknown(ret_code) {
                            for (r, order_link_id) in chunk {
                                events.extend(self.resolve_ambiguous_submit(
                                    r,
                                    order_link_id,
                                    ret_code,
                                ));
                            }
                            continue;
                        }
                        let msg = envelope.get("retMsg").and_then(|m| m.as_str()).unwrap_or("");
                        for (r, order_link_id) in chunk {
                            let error = VenueApiError {
                                code: ret_code,
                                msg: msg.to_string(),
                                http_status: None,
                            };
                            events.push(self.order_refused(
                                r,
                                order_link_id,
                                PATH_ORDER_CREATE_BATCH,
                                error,
                            ));
                        }
                        continue;
                    }
                    let result_list = envelope
                        .get("result")
                        .and_then(|r| r.get("list"))
                        .and_then(|l| l.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let ext_list = envelope
                        .get("retExtInfo")
                        .and_then(|r| r.get("list"))
                        .and_then(|l| l.as_array())
                        .cloned()
                        .unwrap_or_default();
                    for (i, (r, order_link_id)) in chunk.iter().enumerate() {
                        let ext_code =
                            ext_list.get(i).and_then(|e| e.get("code")).and_then(|c| c.as_i64());
                        let id = result_list
                            .get(i)
                            .and_then(|o| o.get("orderId"))
                            .and_then(|o| o.as_str())
                            .filter(|id| !id.is_empty());
                        if ext_code.unwrap_or(0) == 0 {
                            match id {
                                Some(id) => events.push(Event::OrderAccepted(OrderAccepted {
                                    order_client_id: r.order_client_id,
                                    venue_order_id: Some(id.into()),
                                    timestamp: r.timestamp,
                                })),
                                // a 2xx that names no order: it may rest, so ask
                                None => events.extend(self.resolve_ambiguous_submit(
                                    r,
                                    order_link_id,
                                    E_TIMEOUT_AMBIGUOUS,
                                )),
                            }
                        } else if TAXONOMY.submit_outcome_unknown(ext_code.unwrap_or(0)) {
                            events.extend(self.resolve_ambiguous_submit(
                                r,
                                order_link_id,
                                ext_code.unwrap_or(0),
                            ));
                        } else {
                            let msg =
                                ext_list.get(i).and_then(|e| e.get("msg")).and_then(|m| m.as_str());
                            let error = VenueApiError {
                                code: ext_code.unwrap_or(0),
                                msg: msg.unwrap_or("").to_string(),
                                http_status: None,
                            };
                            events.push(self.order_refused(
                                r,
                                order_link_id,
                                PATH_ORDER_CREATE_BATCH,
                                error,
                            ));
                        }
                    }
                }
                // audit T1: an ambiguous whole-batch timeout may have been accepted — re-query each.
                Err(exc) if TAXONOMY.submit_outcome_unknown(exc.code) => {
                    for (r, order_link_id) in chunk {
                        events.extend(self.resolve_ambiguous_submit(r, order_link_id, exc.code));
                    }
                }
                Err(exc) => {
                    for (r, order_link_id) in chunk {
                        events.push(self.order_refused(
                            r,
                            order_link_id,
                            PATH_ORDER_CREATE_BATCH,
                            exc.clone(),
                        ));
                    }
                }
            }
        }
        events
    }

    /// The terminal reject of `request`, which the venue refused at `path` with `error`: [`FailedRequest`]'s words of
    /// the order (`crate::account::modes::order_reject_reason`). One body for the single and the batch submit paths.
    /// `order_link_id` is the `orderLinkId` it was sent under ([`Self::order_params`]).
    fn order_refused(
        &self,
        request: &OrderRequest,
        order_link_id: &OrderClientId,
        path: &str,
        error: VenueApiError,
    ) -> Event {
        let refused =
            FailedRequest::new("POST", path, &self.order_scope(order_link_id.as_str()), error);
        let why = crate::account::modes::order_reject_reason(&refused, self.mainnet, &self.symbol);
        Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: why.checked_error().map(vike_errors::NestedError::new),
        })
    }

    /// Signed GET returning the unwrapped `result` — the seam the funding poller and
    /// smoke probes reuse.
    pub fn call_public(
        &self,
        path: &str,
        params: &[(&str, Value)],
    ) -> Result<Value, VenueApiError> {
        self.call(path, "GET", params)
    }

    /// Last price from /v5/market/tickers (signed transport works for public GETs too).
    pub fn last_price(&self) -> Result<f64, VenueApiError> {
        let result = self.call(
            PATH_TICKERS,
            "GET",
            &[("category", json!(self.category.wire())), ("symbol", json!(self.symbol))],
        )?;
        let lst = result.get("list").and_then(|l| l.as_array());
        Ok(lst
            .and_then(|l| l.first())
            .and_then(|t| t.get("lastPrice"))
            .and_then(json_number)
            .unwrap_or(0.0))
    }
}

/// The active confirm over the by-orderLinkId re-query ([`VenueRestBybit::query_order_orderlinkid`]:
/// realtime, then history), in the shared form of `vike_bridge_core::confirm`: found is read by its
/// state through the stream's own [`map_order`] (a fill rides the `execution` topic, so `Filled` is the
/// accept alone), absent on BOTH endpoints -> the "venue confirms absent" reject only for an order client id
/// the exec thread finished dispatching, a FAILED query -> nothing.
impl<T: RestTransportJson + Send> ConfirmByOrderClientId for VenueRestBybit<T> {
    // `/v5/order/history` keeps a Cancelled, Rejected or Deactivated order only for the past 24 hours (bybit's docs):
    // past it, an unfilled order that ended reads absent on both endpoints, which must not reject it.
    const LOOKUP_WINDOW: Option<std::time::Duration> =
        Some(std::time::Duration::from_secs(24 * 60 * 60));

    fn confirm_when(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
        ts: i64,
        absent_rejects: bool,
    ) -> Vec<Event> {
        render_order_key(sessions, key).map_or_else(
            |_| Vec::new(),
            |order_link_id| self.confirm_as(key, sessions, &order_link_id, ts, absent_rejects),
        )
    }
}

impl<T: RestTransportJson + Send> VenueRestBybit<T> {
    /// The confirm of the order keyed `key` in `sessions`, asked by `order_link_id` (its key rendered): every event
    /// names it by `key`.
    fn confirm_as(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
        order_link_id: &OrderClientId,
        ts: i64,
        absent_rejects: bool,
    ) -> Vec<Event> {
        let query = self.query_order_orderlinkid(order_link_id.as_str());
        resolve_confirm(key, ts, query, absent_rejects, |(id, mut row)| {
            // asked by this order's id, so the answer is about it: the mapper reads it off the row, in `key`'s table
            row["orderLinkId"] = json!(order_link_id);
            let mapped = map_order(&row, VENUE, &self.symbol, sessions);
            found_by_state(key, ts, Some(id), mapped)
        })
    }
}

impl<T: RestTransportJson> VenueRestBybit<T> {
    /// The submit of `request` with the order named `order_link_id` on the wire ([`Self::order_params`]): its key
    /// rendered ([`VenueRest::submit_order`]). Every event names the order by the request's key.
    fn submit_as(&self, request: &OrderRequest, order_link_id: &OrderClientId) -> Vec<Event> {
        let mut events = vec![Event::OrderSubmitted(OrderSubmitted {
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
        })];
        // tif step-2 gate: a TIF bybit cannot express (GTD/Day) is a LOUD terminal reject —
        // the wire is never touched, never a silent GTC (pinned in `tests/offline/time_in_force_gate.rs`).
        if let Some(reject) =
            vike_venues::venue_time_in_force::deny_unsupported_time_in_force(VENUE, request)
        {
            events.push(reject);
            return events;
        }
        if let Some(reject) = self
            .spot_stop_refusal(request)
            .or_else(|| Self::unbuilt_kind_refusal(request))
            .or_else(|| Self::conditional_time_in_force_refusal(request))
            .or_else(|| Self::delivery_refusal(request, vike_model::now_ms()))
        {
            events.push(reject);
            return events;
        }
        let params = self.order_params(request, order_link_id);
        match self.call(PATH_ORDER_CREATE, "POST", &params) {
            Ok(result) => match order_id_of(&result) {
                Some(id) => events.push(Event::OrderAccepted(OrderAccepted {
                    order_client_id: request.order_client_id,
                    venue_order_id: Some(id),
                    timestamp: request.timestamp,
                })),
                // a 2xx that names no order: it may rest, so ask, as for a timeout
                None => events.extend(self.resolve_ambiguous_submit(
                    request,
                    order_link_id,
                    E_TIMEOUT_AMBIGUOUS,
                )),
            },
            // audit T1: an ambiguous timeout may have been accepted — re-query, don't false-reject.
            Err(exc) if TAXONOMY.submit_outcome_unknown(exc.code) => {
                events.extend(self.resolve_ambiguous_submit(request, order_link_id, exc.code));
            }
            Err(exc) => {
                tracing::warn!(target: "vike_bybit::execution::rest", order_client_id = %order_link_id, code = exc.code, msg = %exc.msg, "submit rejected");
                events.push(self.order_refused(request, order_link_id, PATH_ORDER_CREATE, exc));
            }
        }
        events
    }

    /// The modify of the resting `order`, keyed `key`, named `order_link_id` on the wire (its key rendered): a
    /// STOP's `new_price` is its trigger (`vike_model::modified_price_is_trigger`), every other kind's its `price`
    /// ([`VenueRest::modify_order`] says why).
    fn modify_as(
        &self,
        order: &OrderRequest,
        (key, order_link_id): (OrderIdKey, &OrderClientId),
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Vec<Event> {
        if vike_model::modified_price_is_trigger(&order.order_type) {
            return self.amend(key, order_link_id, new_qty, None, new_price);
        }
        self.amend(key, order_link_id, new_qty, new_price, None)
    }
}

/// Every door names its order by KEY: the `orderLinkId` is the key rendered in the host's table (`sessions`), in the
/// builder that has always named it, and every event names the order by its key. A key the table did not give is
/// never sent.
impl<T: RestTransportJson + Send> VenueRest for VenueRestBybit<T> {
    fn submit_order(&self, request: &OrderRequest, sessions: &OrderSessions) -> Vec<Event> {
        match render_order_key(sessions, request.order_client_id) {
            Ok(order_link_id) => self.submit_as(request, &order_link_id),
            Err(_) => refused(
                request,
                vike_execution::execution_engine::RefusalExecutionOrder::OrderKeyNotInTable,
            ),
        }
    }

    /// A `retCode 0` is [`OrderCancelAck::Requested`], never `Canceled`: the venue's reference calls it "the
    /// acknowledgement of an cancel order request ... asynchronous", and on the demo host one reply was stamped 1 ms
    /// before the order's own `Cancelled` row (2026-11-23,
    /// `crates/bridges/bybit/tests/bybit_smokes/bybit_cancel_reply_smoke.rs`'s
    /// `bybit_a_cancel_reply_and_the_streams_cancelled_row`). The `order` topic's row, read as the reply returned in
    /// every run, or the gap-sentinel's replay ends the order; a fill that beat the cancel ends it `Filled`.
    fn cancel_order(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
    ) -> Result<OrderCancelAck, VenueApiError> {
        self.cancel_order_typed(key, sessions).map_err(|failure| failure.err)
    }

    /// [`Self::cancel_order`]'s body: a refused cancel is `FailedRequest`'s words, OURS ([`FailedRequest::refusal`]),
    /// never the venue's `Said`.
    fn cancel_order_typed(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
    ) -> Result<OrderCancelAck, VenueFailure> {
        // A key the table did not give: code `0`, nothing sent.
        let order_link_id = render_order_key(sessions, key).map_err(|why| {
            VenueFailure::from(VenueApiError { code: 0, msg: why.to_string(), http_status: None })
        })?;
        let params = self.order_scope(order_link_id.as_str());
        match self.call(PATH_ORDER_CANCEL, "POST", &params) {
            Ok(_) => Ok(OrderCancelAck::Requested),
            refused => {
                OrderCancelAck::from_venue_answer(VENUE.word(), &order_link_id, refused, |exc| {
                    cancel_says_gone(exc.code)
                })
            }
        }
        // The shared cancel reject says the message alone: it is `FailedRequest`'s words, the code kept ...
        .map_err(|exc| {
            let failed = FailedRequest::new("POST", PATH_ORDER_CANCEL, &params, exc);
            // ... unless the code leaves the cancel's outcome open: then it goes on as the sentinel.
            VenueFailure::own(cancel_failed(failed.error.clone()).code, failed.refusal())
        })
    }

    /// ACTIVELY confirm one order's status, in the shared form of `vike_bridge_core::confirm`: this
    /// trait door assumes the submit was dispatched ([`ConfirmByOrderClientId::confirm_when`] with `true`); the
    /// exec client's confirm closure (`crate::execution`) goes through `confirm_when` with the ledger's
    /// real answer. Runs on the ExecutionClientActor's own confirm worker.
    fn confirm_order(&self, key: OrderIdKey, sessions: &OrderSessions, ts: i64) -> Vec<Event> {
        self.confirm_when(key, sessions, ts, true)
    }

    /// Native Bybit modify — overrides the no-op default with `/v5/order/amend`. Bybit identifies the
    /// order by `orderLinkId`, so only the order client id is needed from the resting `order`. A STOP's `new_price`
    /// is its trigger (`vike_model::modified_price_is_trigger`), so it goes out as [`VenueRestBybit::modify`]'s
    /// `triggerPrice` and the `OrderModified` echoes it as the new trigger: the stop moves in place (demo
    /// host, 2026-11-08, `bybit_trigger_modify_smoke`: one `OrderModified`, the row `Untriggered` at the new
    /// `triggerPrice`, `orderType Market` and `triggerDirection` kept). Every other kind's is its `price`.
    fn modify_order(
        &self,
        order: &OrderRequest,
        sessions: &OrderSessions,
        new_quantity: Option<f64>,
        new_price: Option<f64>,
    ) -> Vec<Event> {
        let key = order.order_client_id;
        match render_order_key(sessions, key) {
            Ok(order_link_id) => {
                self.modify_as(order, (key, &order_link_id), new_quantity, new_price)
            }
            Err(_) => vec![modify_not_sent(
                order,
                vike_execution::execution_engine::RefusalExecutionOrder::OrderKeyNotInTable,
            )],
        }
    }

    /// Native Bybit trigger modify: a stop-limit's or a take-profit's `triggerPrice` (and its `qty` and
    /// limit `price` when asked) in the one `/v5/order/amend` call ([`VenueRestBybit::modify`]).
    fn modify_trigger(
        &self,
        order: &OrderRequest,
        sessions: &OrderSessions,
        new_quantity: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Vec<Event> {
        let key = order.order_client_id;
        match render_order_key(sessions, key) {
            Ok(order_link_id) => {
                self.amend(key, &order_link_id, new_quantity, new_price, Some(new_trigger_price))
            }
            Err(_) => vec![modify_not_sent(
                order,
                vike_execution::execution_engine::RefusalExecutionOrder::OrderKeyNotInTable,
            )],
        }
    }

    /// Native Bybit batch-submit — overrides the fan-out default with `/v5/order/create-batch`. It renders each key in
    /// this client's own table ([`VenueRestBybit::sessions`], the host's), refusing one it did not give unsent.
    fn submit_batch(&self, requests: &[OrderRequest], _: &OrderSessions) -> Vec<Event> {
        VenueRestBybit::submit_batch(self, requests)
    }
}
