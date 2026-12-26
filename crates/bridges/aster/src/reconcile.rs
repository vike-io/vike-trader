//! Aster `ReconcileClient` (Task 12) — the venue-facing report seam (`vike_execution::recon::ReconcileClient`)
//! for BOTH spot and USDⓈ-M perp.
//!
//! This is now a THIN venue skin over the shared family rung (`vike_binance::family::recon`): the
//! pure report parsers and the fetch/dispatch client body live there, venue-parameterized. Aster's
//! perp report shapes are byte-identical Binance forks, so both venues share the ONE copy; the
//! per-venue deltas are the endpoint PATHS ([`ASTER_RECONCILE`]) — Aster keeps every fapi path under a
//! single `/fapi/v3/*` namespace (Binance splits `/fapi/v1/*` orders/trades/commissionRate from
//! `/fapi/v2/*` positionRisk/balance) — and, on the SPOT fill lane only, the row grammar. Auth also
//! differs (v3 EIP-712 wallet signatures via [`crate::transport::sign::SignerAster`] rather than Binance
//! HMAC), but that's a `Signer` seam, invisible here.
//!
//! ## ⚠ The spot fill lane is NOT a Binance fork (fixed 2026-08-05)
//!
//! Aster's spot account-trade endpoint diverges from the Binance template on BOTH axes, and the
//! first live reconcile smoke (`tests/aster_reconcile_smoke.rs`) is what found it:
//!
//! 1. **Path** — Binance's `/api/v3/myTrades` does not exist on `sapi.asterdex.com` (a plain 404).
//!    The endpoint is [`crate::execution::rest::spot::PATH_SPOT_USER_TRADES`] = `/api/v3/userTrades`. Because
//!    `vike_execution::recon::run_pass` short-circuits on the FIRST fetch `Err`, that 404 aborted the
//!    ENTIRE spot reconcile pass — orders and positions never reached `diff` either — on every pass
//!    since this client was written.
//! 2. **Row grammar** — the rows are FUTURES-shaped: `side` (`"BUY"`/`"SELL"`) + `maker`, NOT
//!    Binance spot's `isBuyer` + `isMaker`. Fixing only the path would have been WORSE than the
//!    404: `isBuyer` reads absent ⇒ `false` ⇒ every aster spot fill reported as a SELL, silently.
//!    The family reads both spellings through the documented union
//!    [`recon::fill_side`]/[`recon::fill_is_maker`].
//!
//! Source for both: <https://github.com/asterdex/api-docs> —
//! `V3(Recommended)/EN/aster-finance-spot-api-v3.md`, § "Account trade history (USER_DATA)", read
//! 2026-08-05. Its verbatim response example is the fixture in `tests/offline/reconcile_client_parse.rs`'s
//! `spot_user_trade_maps_the_real_aster_wire_shape`.
//!
//! This module keeps only:
//!   - [`ASTER_RECONCILE`]: the venue's `ReconcileSpec` (endpoint table + `"aster"` label).
//!   - `ReconcileClientAster`: a named wrapper over `ReconcileClientBinanceFamily` pinned to that spec, so the
//!     public `::spot(..)`/`::perp(..)` constructor API and the start wiring are unchanged.
//!   - the `parse_*` re-exports that inject `"aster"` (the open-orders pair also takes the order table). `tests/offline/reconcile_client_parse.rs` calls
//!     each once; apart from `spot_user_trade_maps_the_real_aster_wire_shape` its bodies are
//!     binance-shaped, not captured from aster, so what it guards per venue is that test and the
//!     `"aster"` label. The shared parsers' own cases live once, in `vike-binance`'s
//!     `tests/offline/reconcile_client_parse.rs`.
//!
//! ## The SPOT commission lane — wired 2026-08-05, and it is a different endpoint from binance's
//!
//! This client was ported from a pre-#360 binance template, before binance's fork gained the live
//! commission lane — so aster reconcile historically refreshed NO commissions. Routing through the shared client
//! restored the lane's SHAPE, but not its content: binance prices spot off `commissionRates` on
//! `/api/v3/account`, and **aster's fork of that endpoint does not carry the object**. Measured live
//! 2026-08-05 (HTTP 200) and confirmed against the published response example, aster's
//! `/api/v3/account` body carries exactly `balances`/`canBurnAsset`/`canDeposit`/`canTrade`/
//! `canWithdraw`/`feeTier`/`updateTime` — no `commissionRates` object and no legacy
//! `makerCommission` integers, the one fee-shaped field being a tier INDEX carrying no rate. So
//! `parse_spot_commission_rates` answered `Ok(None)` here on every pass, and the lane was inert.
//!
//! It is inert no longer. [`ASTER_RECONCILE`] now sets the shared [`ReconcilePaths`]'s
//! `spot_commission_rate` slot to [`crate::execution::rest::spot::PATH_COMMISSION_RATE`]
//! (`GET /api/v3/commissionRate`, weight 20, `symbol` required), whose
//! `makerCommissionRate`/`takerCommissionRate` body the shared
//! [`recon::parse_commission_rate_body`] already parsed for the perp lane. `fetch_commission_rates` on the
//! spot lane returns this account's REAL per-symbol rates instead of `Ok(None)`.
//!
//! ⚠ **Binance is untouched by that slot and must stay so.** Its `spot_commission_rate` is `None`,
//! which routes it down the verbatim pre-slot `spot_account` arm — no second endpoint, no
//! per-symbol param, no extra request per pass.
//! `crates/bridges/aster/tests/offline/reconcile_commission_lane_routing.rs` is the machine gate: it records the paths
//! each venue's spot commission lane actually requests and fails if binance's is anything but the single
//! parameterless account read it always was.
//!
//! ⚠ **The rate is PER-SYMBOL.** The static `vike_venues::commission_schedule_for("aster")` row is one flat
//! pair; this lane answers for the symbol the client was constructed with. They agree for `BTCUSDT`
//! (both 0.5 / 4 bps, measured), and the venue's own docs show they need not agree everywhere —
//! see [`crate::execution::rest::spot::PATH_COMMISSION_RATE`].
//!
//! ## The PERP commission lane stays inert — deliberately, and NOT for want of an endpoint
//!
//! [`ASTER_RECONCILE`]'s `perp_commission_rate` is still `None`, so `fetch_commission_rates` on the perp lane
//! short-circuits to `Ok(None)` and issues no request. `tests/aster_reconcile_smoke.rs`'s
//! `aster_perp_reconcile_fetch_smoke` pins that with a zero-network assertion.
//!
//! What changed is the REASON. The endpoint is no longer unverified: Aster documents
//! `GET /fapi/v3/commissionRate` (weight 20, `symbol` required) in
//! `V3(Recommended)/EN/aster-finance-futures-api-v3.md` § "User Commission Rate (USER_DATA)"
//! (<https://github.com/asterdex/api-docs>, read 2026-08-05), and a read-only probe answered HTTP
//! 200 for mainnet `BTCUSDT` with `{symbol, makerCommissionRate: "0", takerCommissionRate:
//! "0.000400"}` — `tests/aster_reconcile_smoke.rs`'s `aster_perp_commission_rate_probe`.
//!
//! It stays unwired for two reasons that survive that verification. First, wiring it is a behavior
//! change on a LIVE-MONEY venue's reconcile path — a new per-pass request against a real account —
//! and that is a separate decision from proving the endpoint answers. Second, it would not reach
//! what actually consumes the perp commission: `vike_venues::commission_schedule_for("aster-perp")` is a STATIC
//! default read on every paper/backtest start, where no `ReconcileClient` exists and `fetch_commission_rates`
//! is never called at all. Wiring the lane would refresh commissions only in the one configuration
//! (`VIKE_RECONCILE=1`) that is already the least likely to be mispriced. See that row's own doc for
//! the residual risk and its direction.

use std::sync::Arc;

use vike_binance::family::recon::{
    self, ReconcileClientBinanceFamily, ReconcilePaths, ReconcileSpec,
};
use vike_binance::family::transport::RestTransportOnVenueClock;
use vike_bridge_core::reconcile_admitted::ReconcileAdmittedSymbols;
use vike_bridge_core::signer::Signer;
use vike_bridge_core::signer::VenueClock;
use vike_bridge_core::transport::RestTransport;
use vike_execution::recon::ReconcileClient;
use vike_model::orders::client_id::OrderSessions;
use vike_model::{CommissionSchedule, FillReport, OrderStatusReport, PositionStatusReport};
use vike_secrets::credentials::Credentials;

use crate::transport::urls::{AsterUrls, VENUE};

/// Aster's reconcile endpoint table. Every fapi path lives under one `/fapi/v3/*` namespace — the
/// ONE real divergence from the Binance template (which splits `/fapi/v1` orders/trades from
/// `/fapi/v2` positionRisk/balance).
///
/// `spot_commission_rate` is `Some` — the ONE slot where aster's table diverges from binance's by a
/// BODY difference rather than a renamed route. See [`crate::execution::rest::spot::PATH_COMMISSION_RATE`]: aster's
/// `/api/v3/account` fork carries no `commissionRates` object, so the account-body commission lane binance
/// uses answers `Ok(None)` here forever, and the venue prices spot per-symbol on its own endpoint.
///
/// `perp_commission_rate` is `None`, still — see this module's doc for the full reasoning. Aster
/// DOES document `GET /fapi/v3/commissionRate`, and it answers live, but its per-account value is
/// not what the perp commission row needs to be sourced from (the row is a static default consulted on
/// every paper/backtest start, where no recon client exists at all). Wiring it would ALSO be a
/// behavior change on a live-money venue that this change deliberately keeps out of scope; the
/// shared `parse_commission_rate_body` parser is ready either way.
pub const ASTER_RECONCILE: ReconcileSpec = ReconcileSpec {
    venue: VENUE,
    paths: ReconcilePaths {
        spot_open_orders: crate::execution::rest::spot::PATH_OPEN_ORDERS,
        spot_my_trades: crate::execution::rest::spot::PATH_SPOT_USER_TRADES,
        spot_account: crate::execution::rest::spot::PATH_ACCOUNT,
        spot_commission_rate: Some(crate::execution::rest::spot::PATH_COMMISSION_RATE),
        // the catalog's own spot read (`crate::catalog`), the Binance fork's path
        spot_exchange_info: "/api/v3/exchangeInfo",
        perp_open_orders: crate::execution::rest::perp::PATH_PERP_OPEN_ORDERS,
        perp_user_trades: crate::execution::rest::perp::PATH_PERP_USER_TRADES,
        perp_force_orders: "/fapi/v3/forceOrders",
        perp_order: crate::execution::rest::perp::PATH_ORDER,
        perp_positions: crate::execution::rest::perp::PATH_POSITIONS,
        perp_balance: crate::execution::rest::perp::PATH_BALANCE,
        perp_commission_rate: None,
    },
};

// --- parser re-exports (inject the "aster" venue) ----------------------------------------------
// `tests/offline/reconcile_client_parse.rs` calls each once, over binance-shaped bodies: the per-venue guard
// there is the `"aster"` label and the real-wire spot fill test, not the bodies. The parsing lives in
// `vike_binance::family::recon`; here we only bind the venue.

/// See [`recon::parse_spot_open_orders`]. Aster places no broker prefix, so it has no link id; `sessions` is the
/// order table each row's id is parsed into.
pub fn parse_spot_open_orders(
    body: &str,
    sessions: &OrderSessions,
) -> Result<Vec<OrderStatusReport>, String> {
    recon::parse_spot_open_orders(body, VENUE, None, sessions)
}

/// See [`recon::parse_perp_open_orders`]. Aster places no broker prefix, so it has no link id; `sessions` as for
/// [`parse_spot_open_orders`].
pub fn parse_perp_open_orders(
    body: &str,
    sessions: &OrderSessions,
) -> Result<Vec<OrderStatusReport>, String> {
    recon::parse_perp_open_orders(body, VENUE, None, sessions)
}

/// See [`recon::parse_spot_my_trades`].
pub fn parse_spot_my_trades(body: &str) -> Result<Vec<FillReport>, String> {
    recon::parse_spot_my_trades(body, VENUE)
}

/// See [`recon::parse_perp_user_trades`].
pub fn parse_perp_user_trades(body: &str) -> Result<Vec<FillReport>, String> {
    recon::parse_perp_user_trades(body, VENUE)
}

/// See [`recon::parse_perp_position_risk`].
pub fn parse_perp_position_risk(body: &str) -> Result<Vec<PositionStatusReport>, String> {
    recon::parse_perp_position_risk(body, VENUE)
}

/// See [`recon::parse_perp_balance`].
pub fn parse_perp_balance(body: &str) -> Result<Option<f64>, String> {
    recon::parse_perp_balance(body)
}

/// See [`recon::parse_spot_balance`].
pub fn parse_spot_balance(body: &str) -> Result<Option<f64>, String> {
    recon::parse_spot_balance(body)
}

/// See [`recon::parse_spot_commission_rates`] — the ACCOUNT-BODY commission extractor.
///
/// ⚠ **Aster's live spot commission lane no longer goes through this**, and the fixture below it that
/// feeds a `commissionRates` object is a HYPOTHETICAL, not a captured aster body: the real
/// `/api/v3/account` on this venue carries no such object (module doc, measured 2026-08-05), which
/// is exactly why [`ASTER_RECONCILE`] routes spot commissions to [`crate::execution::rest::spot::PATH_COMMISSION_RATE`]
/// instead. Kept exported as the venue face of the SHARED parser, whose fail-soft `Ok(None)` on a
/// body without that object (aster's real one) is the property that made the old inert lane
/// harmless rather than wrong; binance's `spot_commission_rates_absent_is_none` pins it.
pub fn parse_spot_commission_rates(body: &str) -> Result<Option<CommissionSchedule>, String> {
    recon::parse_spot_commission_rates(body)
}

/// See [`recon::parse_commission_rate_body`] — the `commissionRate` ENDPOINT body grammar
/// (`makerCommissionRate`/`takerCommissionRate` as fractions).
///
/// The `perp_` in this name is now historical: on aster this exact parser serves the LIVE SPOT lane
/// ([`ASTER_RECONCILE`]'s `spot_commission_rate`), while the perp lane it is named for stays unwired.
/// The name is kept because `tests/offline/reconcile_client_parse.rs` and `tests/aster_reconcile_smoke.rs` call
/// it by that name and the grammar is the same either way.
pub fn parse_perp_commission_rates(body: &str) -> Result<Option<CommissionSchedule>, String> {
    recon::parse_commission_rate_body(body)
}

// --- the client --------------------------------------------------------------------------------

/// One reconcile client per venue-symbol, routed `Spot`/`Perp` — a named wrapper over the shared
/// [`ReconcileClientBinanceFamily`], pinned to [`ASTER_RECONCILE`]. Constructed exactly as before
/// (`ReconcileClientAster::spot`/`::perp`); all fetch/parse logic delegates to the family rung.
pub struct ReconcileClientAster<S: Signer, T: RestTransport>(ReconcileClientBinanceFamily<S, T>);

impl<S: Signer, T: RestTransport> ReconcileClientAster<S, T> {
    /// `sessions` is the host's order table (`AdapterInputs::order_sessions`) every report's id is parsed into.
    pub fn spot(
        signer: S,
        transport: T,
        base_url: impl Into<String>,
        symbol: impl Into<String>,
        sessions: Arc<OrderSessions>,
    ) -> Self {
        ReconcileClientAster(ReconcileClientBinanceFamily::spot(
            ASTER_RECONCILE,
            signer,
            transport,
            base_url,
            symbol,
            sessions,
        ))
    }

    /// `sessions` as for [`Self::spot`].
    pub fn perp(
        signer: S,
        transport: T,
        base_url: impl Into<String>,
        symbol: impl Into<String>,
        sessions: Arc<OrderSessions>,
    ) -> Self {
        ReconcileClientAster(ReconcileClientBinanceFamily::perp(
            ASTER_RECONCILE,
            signer,
            transport,
            base_url,
            symbol,
            sessions,
        ))
    }

    /// Keep the admitted-symbol list in `admitted` instead of a private one, so the holder of the other
    /// end (the exec thread's resync and gap-sentinel) sees every symbol this client is told.
    #[must_use]
    pub fn with_admitted(self, admitted: Arc<ReconcileAdmittedSymbols>) -> Self {
        ReconcileClientAster(self.0.with_admitted(admitted))
    }
}

impl<S: Signer, T: RestTransport + Send> ReconcileClient for ReconcileClientAster<S, T> {
    fn fetch_order_status_reports(&self, since: i64) -> Result<Vec<OrderStatusReport>, String> {
        self.0.fetch_order_status_reports(since)
    }

    fn fetch_fill_reports(&self, since: i64) -> Result<Vec<FillReport>, String> {
        self.0.fetch_fill_reports(since)
    }

    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
        self.0.fetch_position_status_reports()
    }

    fn fetch_balance(&self) -> Result<Option<f64>, vike_execution::recon::ReconcileFetchError> {
        self.0.fetch_balance()
    }

    fn fetch_commission_rates(&self) -> Result<Option<CommissionSchedule>, String> {
        self.0.fetch_commission_rates()
    }

    /// ⚠ Forwarded by hand, like every method here: a wrapper that omits it inherits the trait's
    /// no-op and the engine's admitted symbols are silently never reconciled.
    fn admit_symbol(&self, symbol: &str) {
        self.0.admit_symbol(symbol);
    }

    /// ⚠ Forwarded by hand too (decision 0205): the engine gave a symbol back.
    fn forget_symbol(&self, symbol: &str) {
        self.0.forget_symbol(symbol);
    }

    /// ⚠ Forwarded by hand as well: the default is `None` ("no list"), which the gatewayhub would not name.
    fn admitted_symbols(&self) -> Option<Vec<String>> {
        self.0.admitted_symbols()
    }
}

// --- the factory -----------------------------------------------------------------------------

/// The venue -> `ReconcileClient` factory (ReconFactory seam, wave-2 task 6) — moved verbatim from
/// `vike_tradehub_core::make_engine`'s `("aster", _)` arm: builds the AGENT-WALLET (EIP-712) signer +
/// rate-gated `ureq` transport over the account's exec hosts (`urls`) + agent creds, so it hits the
/// SAME network the exec client does (testnet vs mainnet — the creds and the hosts are resolved by
/// its caller, `VenueAdapterAster` in `crates/bridges/aster/src/adapter.rs`, through
/// `transport::sign::load_aster_credentials` and `crate::transport::urls::AsterUrls::exec`, not by this factory).
/// Routes spot vs the USDⓈ-M perp by the SAME `.P` suffix `execution::split_symbol`-style convention
/// every arm uses. Always `Some` — construction here is pure/infallible (no network); `Option` is
/// kept so the return type matches every other bridge's `recon_client` (deribit's genuinely can
/// fail). `sessions` is the host's order table (`AdapterInputs::order_sessions`) the reports' ids are parsed into.
pub fn recon_client(
    urls: AsterUrls,
    creds: &Credentials,
    symbol: &str,
    sessions: &Arc<OrderSessions>,
) -> Option<Box<dyn ReconcileClient>> {
    reconcile_client_sharing(urls, creds, symbol, Arc::default(), &VenueClock::default(), sessions)
}

/// [`recon_client`] over an admitted-symbol list and a clock the CALLER also holds: the adapter hands the
/// same `Arc` to the exec thread, so the symbol the engine tells this client about
/// (`ReconcileClient::admit_symbol`) is also one whose history the reconnect-resync replays, and the same
/// [`VenueClock`], so an account's reconcile reads sign on the time its orders do.
pub fn reconcile_client_sharing(
    u: AsterUrls,
    creds: &Credentials,
    symbol: &str,
    admitted: Arc<ReconcileAdmittedSymbols>,
    clock: &VenueClock,
    sessions: &Arc<OrderSessions>,
) -> Option<Box<dyn ReconcileClient>> {
    let (api_symbol, is_perp) = vike_catalog::split_perp_at(VENUE.word(), symbol);
    let api_symbol = api_symbol.to_string();
    let signer = crate::transport::sign::SignerAster::new(creds, clock.us());
    let client: Box<dyn ReconcileClient> = if is_perp {
        Box::new(
            ReconcileClientAster::perp(
                signer,
                RestTransportOnVenueClock::new(
                    vike_bridge_core::transport::UreqTransport::new("aster")
                        .with_rate_gate(crate::transport::ratelimit::perp_rest_gate()),
                    VENUE.word(),
                    clock,
                    crate::execution::rest::perp::PATH_TIME,
                ),
                u.fapi_rest,
                api_symbol,
                Arc::clone(sessions),
            )
            .with_admitted(admitted),
        )
    } else {
        Box::new(
            ReconcileClientAster::spot(
                signer,
                RestTransportOnVenueClock::new(
                    vike_bridge_core::transport::UreqTransport::new("aster")
                        .with_rate_gate(crate::transport::ratelimit::spot_rest_gate()),
                    VENUE.word(),
                    clock,
                    crate::execution::rest::spot::PATH_TIME,
                ),
                u.sapi_rest,
                api_symbol,
                Arc::clone(sessions),
            )
            .with_admitted(admitted),
        )
    };
    Some(client)
}
