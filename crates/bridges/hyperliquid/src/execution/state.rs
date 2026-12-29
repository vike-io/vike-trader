//! The exec-thread state: the live exchange, and submit/adopt/cancel/modify (the command lane is the shared
//! `vike_bridge_core::exec_actor::ExecutionClientActorCommand`).
//!
//! An order is named by its KEY here (plan D's N5″-4): its text is rendered from the key in the host's session table
//! where the cloid is built (`keccak` of that text, as ever, so the venue sees the same bytes), the per-order facts are
//! kept by key, and every event names its order by that key (N5″-5).

use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;

use vike_bridge_core::confirm::DispatchLedger;
use vike_bridge_core::event_map::accept_implied_by_fill;
use vike_bridge_core::exec_actor::{
    ExecutionClientActorCancelOutcome, cancel_event, too_old_to_modify, too_old_to_post,
};
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::rest::{
    cancel_rejected, modify_answer_time, modify_refused, modify_rejected,
};
use vike_bridge_core::transport::VenueApiError;
use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_execution::{EventSender, OrderKeyIndex, render_order_key};
use vike_model::events::{Event, OrderModified, OrderRejected, OrderSubmitted};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderClientId, OrderRequest, OrderStatusReport, OrderType};
use vike_order_sessions::OrderSessions;

use crate::execution::event_mapper::{
    SubmittedOrder, cloid_from_order_client_id, map_order_response,
};
use crate::execution::user_data::remap_symbol;
use crate::instrument::price;
use crate::instrument::properties::pow10_neg;
use crate::instrument::symbology::Symbology;
use crate::reconcile::{WalletGuard, parse_orders};
use crate::refusals::RefusalHyperliquidOrder;
use crate::signing::action::{
    Action, CancelByCloidAction, CancelCloidWire, HyperliquidBuilderFee, LimitParams, ModifyWire,
    OrderAction, OrderKind, OrderWire,
};
use crate::signing::{NonceManager, Signer};
use crate::transport::HyperliquidTransport;
use crate::transport::consts::{SPOT_MAX_DECIMALS, VENUE};
use vike_bridge_core::grid_cell::GridLender;
use vike_model::VenueNetwork;

use super::order_wire::{
    HyperliquidExchange, ModifyReply, OrderStatusAnswer, build_trigger_kind, hl_time_in_force,
    is_wire_cloid, order_status_body, parse_modify_reply, parse_order_status,
};
use super::registry::{OrderClientIdVenueRegistry, RETIRED_TTL, WrapRelease};
use crate::account::modes::MarginGuard;

#[cfg(doc)]
use super::market_slippage_for;

/// Per-order facts exec keeps, by the order's key, so a later cancel/modify can be built from just the key the core
/// passes: the order `asset` id (cancel-by-cloid needs it) and the venue `oid` once the order rests
/// (modify = cancel-replace by oid). Exec-thread-local; never shared.
#[derive(Clone, Copy)]
pub(super) struct OrderMeta {
    asset: u32,
    pub(super) oid: Option<u64>,
    /// Set when a modify's outcome is UNKNOWN (a post-send timeout, or a reply that named no new
    /// oid): `oid` may be dead (the replace applied) or still live. Within [`RETIRED_TTL`] of it a
    /// further modify is refused; a stale `canceled` for the old oid is suppressed for the same window.
    pub(super) unknown_since: Option<std::time::Instant>,
    /// The one `orderStatus` requery after an unknown modify has been spent (reset on each mark).
    requeried: bool,
}

/// Why a trailing kind is not placed here, or `None` for every other kind. The venue documents a
/// trailing stop (the "Place a trailing stop order" action of
/// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint>, read 2026-11-08:
/// `type: "trailingStop"`, `asset`, `isBuy`, `sz`, `reduceOnly`, `retracement` `{pct}` or `{px}`,
/// `activationPx`; its answer names an `oid` alone; the order-types page: it tracks the MARK price, fires
/// a market order, perps only). That action carries NO `cloid`, while everything this crate knows of
/// its orders is keyed by the cloid: the `orderUpdates` and `userFills` rows a pump files under our order client id,
/// the reconcile rows, the cancel (`cancelByCloid`) and a restart's restore. Placed, such an order's
/// cancel, trigger and fill would reach the engine as a FOREIGN order's, and a restart could not name it.
/// So `trailing` is refused by name until the venue's action takes a cloid (or this crate keys an order by
/// its `oid` on every stream, its cancel and its restore). `trailing_limit` has no venue form at all: the
/// trailing stop fires a market order.
fn trailing_refusal(kind: &OrderType) -> Option<RefusalHyperliquidOrder> {
    match kind {
        OrderType::Trailing => Some(RefusalHyperliquidOrder::TrailingNoCloid),
        OrderType::TrailingLimit => Some(RefusalHyperliquidOrder::NoTrailingLimit),
        _ => None,
    }
}

/// The live [`HyperliquidExchange`]: a [`HyperliquidTransport`] + the [`Signer`] + the monotonic nonce.
pub(super) struct HyperliquidExchangeLive {
    pub(super) transport: HyperliquidTransport,
    pub(super) signer: Signer,
    pub(super) nonce: NonceManager,
    /// The MASTER address `orderStatus` is scoped to (an agent key's own address sees nothing).
    pub(super) master: String,
}

impl HyperliquidExchange for HyperliquidExchangeLive {
    fn resting_oid(&self, cloid: &str) -> Result<OrderStatusAnswer, ()> {
        let body = order_status_body(&self.master, cloid);
        Ok(parse_order_status(&self.transport.info(&body).map_err(|_| ())?))
    }

    fn resting_orders(&self, sessions: &OrderSessions) -> Result<Vec<OrderStatusReport>, ()> {
        // The very read (same address, same parser) that raised the held reconcile row.
        let body = serde_json::json!({ "type": "frontendOpenOrders", "user": self.master });
        let listed = self.transport.info(&body).map_err(|e| e.msg);
        listed.and_then(|v| parse_orders(&v.to_string(), sessions)).map_err(|error| {
            tracing::warn!(venue = VENUE.word(), %error, "frontendOpenOrders read failed");
        })
    }

    fn place(&self, action: &Action) -> Result<Value, VenueApiError> {
        // v1: no vault, no expiresAfter. `exchange` posts EXACTLY once (never auto-retries) so a
        // post-send timeout can't double-submit — the caller re-queries via the WS/recon instead.
        let nonce = self.nonce.next();
        self.transport.exchange(action, &self.signer, nonce, None)
    }

    fn mid(&self, coin: &str) -> Option<f64> {
        let mids = self.transport.info(&serde_json::json!({ "type": "allMids" })).ok()?;
        mids.get(coin).and_then(|v| v.as_str()).and_then(|s| s.parse::<f64>().ok())
    }

    fn info(&self, body: &Value) -> Result<Value, VenueApiError> {
        self.transport.info(body)
    }

    fn network(&self) -> VenueNetwork {
        self.signer.network()
    }

    fn master(&self) -> &str {
        &self.master
    }
}

/// The exec-thread state: the exchange seam, the shared cloid registry (written here, read by the
/// pump), the event lane, the per-order asset/oid map, and the configured Builder Code (task 7:
/// `vike_venues::attribution::AttributionMechanic::SignedBuilder`, resolved once at start from
/// `.env` — `None` when unconfigured, the default, and byte-identical to before this field existed).
/// Generic over [`HyperliquidExchange`] so the command handling is exercised with a fake in tests.
pub(crate) struct ExecutionState<X: HyperliquidExchange> {
    pub(crate) exchange: X,
    pub(super) registry: OrderClientIdVenueRegistry,
    pub(super) events: EventSender,
    /// The host's order session table (`vike_bridge_core::venue_adapter::AdapterInputs::order_sessions`), the one the
    /// actor's key doors render a command's key in: an order's text is rendered from it where its cloid is built.
    pub(super) sessions: Arc<OrderSessions>,
    pub(super) orders: OrderKeyIndex<OrderMeta>,
    pub(super) builder: Option<HyperliquidBuilderFee>,
    /// The mount-resolved emulated-market slippage band ([`market_slippage_for`]) — the ONLY two
    /// consumers are the emulated-market price in [`Self::build_order_wire`] and the protective
    /// stop-MARKET bound in [`build_trigger_kind`]. Resolved once at the start and carried here, so
    /// no thread re-reads a config and the two sites can never use different bands.
    pub(super) slippage: f64,
    /// What the margin guard already settled this session ([`Self::ensure_cross`]).
    pub(crate) margin: MarginGuard,
    /// The wallet guard: an opening order on the product the mount is not is refused on an account that is not
    /// unified ([`WalletGuard::refusal`]). `None` for a client started without the reconcile client's mode
    /// (`super::client::spawn`, the smokes' and the tests' start), which refuses nothing here.
    pub(super) wallet: Option<WalletGuard>,
    /// The order client ids whose POST the venue ANSWERED (never one that timed out or met a 5xx), the fact the
    /// confirm's "absent" stands on (`super::confirm`).
    pub(super) ledger: Arc<DispatchLedger>,
    /// The gatewayhub's lender of the account's grids (G4): an order's size and price decimals are its coin's LENT
    /// grid's ([`Self::lent_sz_decimals`]); `None` = the universe's `szDecimals`, read at the start or its reload.
    pub(super) grids: Option<GridLender>,
}

impl<X: HyperliquidExchange> ExecutionState<X> {
    /// **The size decimals of `symbol`'s LENT grid** (G4): the `d` whose `10^-d` is its cell's step, the inverse of
    /// `crate::instrument::properties::properties_for`, which fills the cell's row as it fills the universe's. `None`
    /// (no lender, no cell, a step of no such form): the caller signs on the universe's `szDecimals`. The asset id is
    /// the universe's alone: an id never moves.
    fn lent_sz_decimals(&self, symbol: &str) -> Option<u32> {
        let step = self.grids.as_ref()?.lend(symbol).ok()?.grid().step_size;
        // `szDecimals` stays below the widest product's ceiling (spot's), as `properties_for` reads it.
        (0..=SPOT_MAX_DECIMALS).find(|&d| pow10_neg(d) == step)
    }

    /// The refusal of a coin the universe lacks, in words that name WHOSE universe: the account's own
    /// network's, which on the testnet is not the mainnet list the door's facts are read from (a coin
    /// can be listed on one and not the other, and asset ids differ between them). By the time an order
    /// reaches here the actor has already re-read the universe once for it, rate-limited
    /// ([`crate::instrument::universe::Universe`]), so a coin listed after the start is not what this says. When the
    /// universe could read no stored names (no kept list, or one older than names), the words say the fix too
    /// ([`Symbology::why_unnamed`]).
    fn unknown_symbol(&self, symbology: &Symbology, symbol: &str) -> RefusalHyperliquidOrder {
        let symbol = symbol.to_string();
        match (self.exchange.network(), symbology.why_unnamed().map(str::to_string)) {
            (VenueNetwork::Testnet, None) => {
                RefusalHyperliquidOrder::UnknownSymbolTestnet { symbol }
            }
            (VenueNetwork::Testnet, Some(why)) => {
                RefusalHyperliquidOrder::UnknownSymbolTestnetUnnamed { symbol, why }
            }
            (VenueNetwork::Mainnet, None) => {
                RefusalHyperliquidOrder::UnknownSymbolMainnet { symbol }
            }
            (VenueNetwork::Mainnet, Some(why)) => {
                RefusalHyperliquidOrder::UnknownSymbolMainnetUnnamed { symbol, why }
            }
        }
    }

    /// Build one order's signed wire form + the positional [`SubmittedOrder`] the response mapper
    /// needs (naming the order by `key`), its cloid hashed from `order_client_id` (the order's text, rendered from
    /// `key` by the caller).
    /// `Err(reason)` for an un-placeable order (unknown symbol, side 0, sub-step size, missing
    /// price, or no mid for an emulated market) — the caller turns it into a terminal [`OrderRejected`].
    fn build_order_wire(
        &self,
        symbology: &Symbology,
        req: &OrderRequest,
        key: OrderIdKey,
        order_client_id: &OrderClientId,
    ) -> Result<(OrderWire, SubmittedOrder), RefusalHyperliquidOrder> {
        if req.side == 0 {
            return Err(RefusalHyperliquidOrder::SideZero);
        }
        let instrument = symbology
            .by_symbol(&req.symbol)
            .ok_or_else(|| self.unknown_symbol(symbology, &req.symbol))?;
        let is_spot = instrument.asset_class == vike_model::AssetClass::CryptoSpot;
        let is_buy = req.side > 0;
        // The coin's lent grid (G4) when there is one: a grid the venue changed is signed on from the next order.
        let sz_decimals = self.lent_sz_decimals(&req.symbol).unwrap_or(instrument.sz_decimals);

        let sz = price::round_size(req.qty, sz_decimals);
        if sz == "0" {
            return Err(RefusalHyperliquidOrder::SizeBelowStep { qty: req.qty, sz_decimals });
        }

        // Request shapes fold onto HL's two `OrderKind`s. A "stop"/"take_profit" (or any request
        // carrying a `trigger_price`) becomes an `OrderKind::Trigger` (its `tpsl` set from the
        // order_type); "market"/"limit" stay the existing `OrderKind::Limit` paths, byte-for-byte.
        // Any other kind (an unrecognised word, or a kind added after this list) is refused here: it
        // used to rest as a plain limit, or trigger when it carried a `trigger_price`. The core
        // preflight refuses an unrecognised one before it gets this far.
        if let Some(why) = trailing_refusal(&req.order_type) {
            return Err(why);
        }
        if !matches!(
            req.order_type,
            OrderType::Market
                | OrderType::Limit
                | OrderType::Stop
                | OrderType::StopLimit
                | OrderType::TakeProfit
        ) {
            let order_type = req.order_type.clone();
            return Err(RefusalHyperliquidOrder::UnsupportedKind { order_type });
        }
        // A stop-limit is built natively only with BOTH its prices. Without its trigger it used to rest
        // as a plain limit, and without its limit it went out as a stop-MARKET; each is refused by name
        // (the doors' `vike_model::order_terms_refusal` refuses both first).
        if req.order_type == OrderType::StopLimit
            && (req.trigger_price.is_none() || req.price.is_none())
        {
            let order_type = req.order_type.clone();
            return Err(RefusalHyperliquidOrder::StopLimitNeedsBothPrices { order_type });
        }
        // POST-ONLY (`Alo`) exists on the resting LIMIT path alone: a market order here is the emulated
        // `Ioc` and a trigger order carries no TIF, so the flag would be dropped and the order would take
        // liquidity. Refused whole, in words (the core preflight refuses it first; this is the adapter's own).
        if req.time_in_force == vike_model::TimeInForce::PostOnly
            && (req.order_type != OrderType::Limit || req.trigger_price.is_some())
        {
            let order_type = req.order_type.clone();
            return Err(RefusalHyperliquidOrder::PostOnlyNeedsLimit { order_type });
        }
        let is_trigger = matches!(req.order_type, OrderType::Stop | OrderType::TakeProfit)
            || req.trigger_price.is_some();
        let (limit_px, order_kind) = if is_trigger {
            // Trigger-source law: HL carries NO trigger-by field — triggers evaluate against
            // MARK by venue law (the `hyperliquid` row of
            // `vike_bridge_core::trigger::venue_trigger_by`). A requested source that matches
            // (Mark) proceeds with nothing to emit; a conflicting one (Last/Index) is a LOUD
            // local reject through this Err path — never silently triggered off a different
            // price series. `None` = the venue's law, byte-identical as ever.
            if let Some(source) = req.trigger_by {
                use vike_bridge_core::trigger::{TriggerByOutcome, venue_trigger_by};
                if venue_trigger_by(VENUE, source) != TriggerByOutcome::VenueLaw {
                    let source = format!("{source:?}");
                    return Err(RefusalHyperliquidOrder::TriggerByNotMark { source });
                }
            }
            build_trigger_kind(req, sz_decimals, is_spot, is_buy, self.slippage)?
        } else if req.order_type == OrderType::Market {
            // HL has no native market order — emulate as an `Ioc` limit at an aggressive price.
            let mid = self
                .exchange
                .mid(&instrument.coin)
                .ok_or_else(|| RefusalHyperliquidOrder::NoMid { symbol: req.symbol.to_string() })?;
            let slip = if is_buy { 1.0 + self.slippage } else { 1.0 - self.slippage };
            let px = price::clamp_price(mid * slip, sz_decimals, is_spot);
            (px, OrderKind::Limit(LimitParams { tif: "Ioc".to_string() }))
        } else {
            // plain limit at the requested price: only a `limit` reaches here (every other kind is
            // refused above or routed to the trigger arm).
            let price = req.price.ok_or_else(|| RefusalHyperliquidOrder::NoPrice {
                order_type: req.order_type.clone(),
            })?;
            let px = price::clamp_price(price, sz_decimals, is_spot);
            (
                px,
                OrderKind::Limit(LimitParams {
                    tif: hl_time_in_force(req.time_in_force).to_string(),
                }),
            )
        };
        if limit_px == "0" {
            return Err(RefusalHyperliquidOrder::PriceRoundsToZero);
        }

        let cloid = self.registry.register(order_client_id.as_str());
        let req_sz = sz.parse::<f64>().unwrap_or(req.qty);
        let wire = OrderWire {
            asset: instrument.asset_id,
            is_buy,
            limit_px,
            sz,
            // A spot pair takes no reduce-only flag (`super::spot`); a perpetual's is the request's.
            reduce_only: super::spot::reduce_only_on_wire(instrument, req.reduce_only),
            order_type: order_kind,
            cloid: Some(cloid),
        };
        let sub = SubmittedOrder {
            order_client_id: key,
            coin: instrument.coin.clone(),
            side: if is_buy { 1 } else { -1 },
            req_sz,
            ts: req.timestamp,
        };
        Ok((wire, sub))
    }

    /// Send the held ends `due` lets go (`OrderClientIdVenueRegistry::take_released`): the exec thread's tick sends each
    /// covered a tick ago or more (one held after its rows went out, which no pump frame may let go for 30 s) and each
    /// past its deadline (no pump frame comes while the socket is down), and a graceful stop, once the pump has
    /// stopped, sends every one.
    pub(super) fn send_held_ends(&self, due: WrapRelease) {
        let mut ends = Vec::new();
        self.registry.take_released(vike_bridge_core::pump_clock::now(), due, &mut ends);
        for end in ends {
            let _ = self.events.blocking_send(end);
        }
    }

    /// Submit N orders as ONE native `order` action (HL is batch-first), each named by its own key. Emits
    /// [`OrderSubmitted`] synchronously per order first, rejects un-buildable ones locally (a key the session table did
    /// not give among them, before anything reaches the venue), sends the rest, then maps the positional response and
    /// captures each resting `oid`. Every event names its order by its key.
    pub(super) fn submit(&mut self, symbology: &Symbology, reqs: &[OrderRequest]) {
        let mut kept = Vec::with_capacity(reqs.len());
        for req in reqs {
            let key = req.order_client_id;
            let submitted = Event::OrderSubmitted(OrderSubmitted {
                order_client_id: key,
                timestamp: req.timestamp,
            });
            let _ = self.events.blocking_send(submitted);
            // The key renders first, so one the table did not give never reaches the margin guard's venue writes. Then
            // the wallet guard: an opening order on the other wallet's product is refused in words (`WalletGuard`).
            // Then the margin guard: a coin the account holds in isolated margin is switched to cross before its order
            // is built, or the order is refused in words (`Self::ensure_cross`). A symbol the universe lacks passes
            // the wallet guard and is refused by name where it is built.
            let wallet = self.wallet.as_ref().and_then(|guard| {
                guard.refusal(symbology.by_symbol(&req.symbol)?.asset_class, req)
            });
            let built: Result<_, Box<dyn vike_errors::ErrorEnum>> =
                match (render_order_key(&self.sessions, key), wallet) {
                    (Err(_), _) => Err(Box::new(RefusalExecutionOrder::OrderKeyNotInTable)),
                    (Ok(_), Some(why)) => Err(Box::new(why)),
                    (Ok(text), None) => self
                        .ensure_cross(symbology, req)
                        .and_then(|()| self.build_order_wire(symbology, req, key, &text))
                        .map_err(|why| Box::new(why) as Box<dyn vike_errors::ErrorEnum>),
                };
            match built {
                Ok((wire, sub)) => {
                    self.orders.insert(
                        key,
                        OrderMeta {
                            asset: wire.asset,
                            oid: None,
                            unknown_since: None,
                            requeried: false,
                        },
                    );
                    kept.push((wire, sub, req));
                }
                Err(why) => {
                    let rejected = Event::OrderRejected(OrderRejected {
                        cause: None,
                        order_client_id: key,
                        timestamp: req.timestamp,
                        error: vike_errors::ErrorEnum::checked_error(&why)
                            .map(vike_errors::NestedError::new),
                    });
                    let _ = self.events.blocking_send(rejected);
                }
            }
        }
        // Asked again: the universe read, the margin guard and an emulated market's mid can spend longer than an order
        // had left, and it is the moment of signing that the wait bounds.
        kept.retain(|(_, sub, req)| {
            let Some(why) = too_old_to_post(req) else { return true };
            self.orders.remove(sub.order_client_id);
            let rejected = Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id: sub.order_client_id,
                timestamp: sub.ts,
                error: vike_errors::ErrorEnum::checked_error(&why)
                    .map(vike_errors::NestedError::new),
            });
            let _ = self.events.blocking_send(rejected);
            false
        });
        if kept.is_empty() {
            return;
        }
        let (wires, subs): (Vec<_>, Vec<_>) =
            kept.into_iter().map(|(wire, sub, _)| (wire, sub)).unzip();
        let action = Action::Order(OrderAction {
            orders: wires,
            grouping: "na".to_string(),
            builder: self.builder.clone(),
        });
        match self.exchange.place(&action) {
            Ok(response) => {
                // The answer is positional: each event names the order it answers by its key.
                for mut event in map_order_response(&response, VENUE, &subs) {
                    // A `filled` answer is the order's only word from the venue: it accepted and executed the
                    // order in one reply, with no `resting` row, so say the accept it implies first, naming the
                    // answer's `oid` (the wrap's trade id: `map_order_status`). Kept out of `map_order_response`,
                    // which stays one event per status. Its oid is NOT captured below, as before: a filled order
                    // is not one a modify may aim at.
                    if let Some(accept) = accept_implied_by_fill(&event, true) {
                        let _ = self.events.blocking_send(accept);
                    }
                    // Capture the resting oid so a later modify can cancel-replace by it.
                    if let Event::OrderAccepted(a) = &event
                        && let (Some(oid), Some(meta)) =
                            (a.venue_order_id.as_ref(), self.orders.get_mut(a.order_client_id))
                    {
                        meta.oid = oid.as_str().parse().ok();
                    }
                    remap_symbol(&mut event, symbology);
                    // A `filled` answer's end waits for its `userFills` rows; the pump sends it after them.
                    if let Some(event) =
                        self.registry.hold_wrap(event, vike_bridge_core::pump_clock::now())
                    {
                        let _ = self.events.blocking_send(event);
                    }
                }
            }
            Err(e) if e.kind().must_requery() => {
                // Ambiguous post-send timeout: the batch MAY have landed. NEVER synthesize a reject
                // (that would strand a phantom position) — the WS pump, the watchdog's confirm
                // (`super::confirm`) and recon resolve the truth, each by the order's cloid, named here.
                for sub in &subs {
                    let order_client_id = self.sessions.render(sub.order_client_id);
                    tracing::warn!(
                        venue = VENUE.word(),
                        order_client_id = order_client_id.as_str(),
                        cloid = %cloid_from_order_client_id(order_client_id.as_str()),
                        error = %e,
                        "submit timed out (ambiguous); awaiting WS/confirm/recon"
                    );
                }
                // Nor is the batch marked dispatched (HL-1): the action is signed with no `expiresAfter`, so the venue
                // may still place it after this (its FAQ "What does 'Action already expired' mean?" says a delayed
                // order may be placed once congestion eases), and the confirm's `unknownOid` proves nothing for it.
                return;
            }
            Err(e) => {
                // Definite failure (nothing landed): reject every order so none silently vanishes. Worded by its
                // code: coded `0` it never left this host (`Unreached`), else the venue's answer.
                let said = RefusalBridgeCoreOrder::words_of(&e);
                for sub in &subs {
                    let rejected = Event::OrderRejected(OrderRejected {
                        cause: None,
                        order_client_id: sub.order_client_id,
                        timestamp: sub.ts,
                        error: said.checked_error().map(vike_errors::NestedError::new),
                    });
                    let _ = self.events.blocking_send(rejected);
                }
            }
        }
        // By key, as the confirm reads it.
        for sub in &subs {
            self.ledger.mark(sub.order_client_id);
        }
    }

    /// Learn a restored order's asset from its UNIFIED symbol (`Symbology::by_symbol`), so a cancel
    /// by key can be built after a restart, and the `oid` the core taught (`None`: a modify is refused
    /// in words until an accept teaches one). Never overwrites an entry (a live order's `oid` stays);
    /// a symbol the symbology does not know inserts nothing, so the cancel still rejects loudly
    /// rather than guessing an asset id.
    pub(super) fn adopt(
        &mut self,
        symbology: &Symbology,
        key: OrderIdKey,
        symbol: &str,
        oid: Option<u64>,
    ) {
        match symbology.by_symbol(symbol) {
            Some(instrument) if !self.orders.contains_key(key) => {
                let meta = OrderMeta {
                    asset: instrument.asset_id,
                    oid,
                    unknown_since: None,
                    requeried: false,
                };
                self.orders.insert(key, meta);
            }
            Some(_) => {}
            None => {
                tracing::warn!(
                    venue = VENUE.word(),
                    order_client_id = %self.sessions.display(key),
                    symbol,
                    "restored order names a symbol this symbology does not know; it cannot be cancelled"
                );
            }
        }
    }

    /// Cancel N orders, named by their keys, as ONE native `cancelByCloid` action, each cloid hashed from the text its
    /// key renders. A key with no local asset mapping (never submitted or adopted here, or one the session table did
    /// not give) surfaces a non-terminal [`Event::OrderCancelRejected`] with nothing sent — never swallowed (audit A2).
    pub(super) fn cancel(&mut self, keys: &[OrderIdKey]) {
        let mut cancels = Vec::new();
        let mut known = Vec::new();
        for &key in keys {
            let order_client_id = self.sessions.render(key);
            match self.orders.get(key) {
                Some(meta) if !order_client_id.is_empty() => {
                    cancels.push(CancelCloidWire {
                        asset: meta.asset,
                        cloid: cloid_from_order_client_id(order_client_id.as_str()),
                    });
                    known.push(key);
                }
                _ => {
                    let refused = cancel_event(
                        key,
                        ExecutionClientActorCancelOutcome::Rejected(
                            Box::new(RefusalHyperliquidOrder::NoCancelMapping),
                            vike_model::RefusalOrderId::NotSent,
                        ),
                    );
                    let _ = self.events.blocking_send(refused);
                }
            }
        }
        if cancels.is_empty() {
            return;
        }
        self.send_cancels(cancels, &known);
    }

    /// One command-lane cancel: the text the key renders decides the path. A venue-printed `cloid` ([`is_wire_cloid`])
    /// that this thread holds no entry for is an order SOME OTHER session or hand placed, named by the
    /// only id the venue gave back for it: [`Self::cancel_wire_cloid`]. Every other key, and a hex id
    /// this thread DOES hold, takes [`Self::cancel`] unchanged.
    pub(super) fn cancel_any(&mut self, symbology: &Symbology, key: OrderIdKey) {
        let id = self.sessions.render(key);
        if is_wire_cloid(id.as_str()) && !self.orders.contains_key(key) {
            self.cancel_wire_cloid(symbology, &id, key);
        } else {
            self.cancel(&[key]);
        }
    }

    /// Cancel the resting order whose venue `cloid` is `cloid`, an order this thread never placed (the
    /// `recon cancel` of a held `UnknownOrder` row, whose id is the hash of an order client id nothing stores and
    /// nothing can invert). `cancelByCloid` takes exactly that hex, so it is sent VERBATIM (hashing it
    /// again would name another order), on the asset of the coin the account's own open-order list
    /// shows for it: the list is read now, so an order that is gone, a failed read, a coin the
    /// symbology lacks and a `cloid` listed more than once are each an [`Event::OrderCancelRejected`]
    /// naming `cloid`, with nothing sent. `key` is the cloid's own (a foreign key: the text it renders is that hex).
    fn cancel_wire_cloid(&mut self, symbology: &Symbology, cloid: &OrderClientId, key: OrderIdKey) {
        let Ok(listed) = self.exchange.resting_orders(&self.sessions) else {
            let why = RefusalHyperliquidOrder::WireCancelListUnread;
            return self.refuse_wire_cancel(cloid, key, why);
        };
        let mut rows = listed.iter().filter(|r| r.order_client_id == Some(key));
        let Some(row) = rows.next() else {
            return self.refuse_wire_cancel(
                cloid,
                key,
                RefusalHyperliquidOrder::WireCancelNotListed,
            );
        };
        // The venue is not known to keep a cloid unique across coins: cancelling the first of two
        // would name a guess.
        if rows.next().is_some() {
            let why = RefusalHyperliquidOrder::WireCancelListedTwice;
            return self.refuse_wire_cancel(cloid, key, why);
        }
        let Some(instrument) = symbology.by_coin(&row.symbol) else {
            let why =
                RefusalHyperliquidOrder::WireCancelUnknownCoin { coin: row.symbol.to_string() };
            return self.refuse_wire_cancel(cloid, key, why);
        };
        let cancels =
            vec![CancelCloidWire { asset: instrument.asset_id, cloid: cloid.as_str().to_string() }];
        self.send_cancels(cancels, &[key]);
    }

    /// The loud refusal of [`Self::cancel_wire_cloid`]: a WARN and one non-terminal rejection.
    fn refuse_wire_cancel(
        &self,
        cloid: &OrderClientId,
        key: OrderIdKey,
        why: RefusalHyperliquidOrder,
    ) {
        tracing::warn!(venue = VENUE.word(), cloid = cloid.as_str(), %why, "cancel of a venue cloid refused; nothing sent");
        let refused = cancel_event(
            key,
            ExecutionClientActorCancelOutcome::Rejected(
                Box::new(why),
                vike_model::RefusalOrderId::NotSent,
            ),
        );
        let _ = self.events.blocking_send(refused);
    }

    /// Send ONE `cancelByCloid` action and answer for each of `known` (the key of the order each `cancels` entry stands
    /// for, in order): the response mapped per entry, an ambiguous timeout a non-terminal advisory, a definite failure
    /// a rejection.
    fn send_cancels(&mut self, cancels: Vec<CancelCloidWire>, known: &[OrderIdKey]) {
        let action = Action::CancelByCloid(CancelByCloidAction { cancels });
        match self.exchange.place(&action) {
            Ok(response) => self.map_cancel_response(&response, known),
            Err(e) if e.kind().must_requery() => {
                tracing::warn!(venue = VENUE.word(), error = %e, "cancel timed out (ambiguous); awaiting WS/recon");
                // NON-terminal advisory (the order may still be live, or already gone): a cancel the
                // operator asked for must not vanish without an event, exactly as modify's arm.
                for &key in known {
                    let advisory = cancel_event(
                        key,
                        ExecutionClientActorCancelOutcome::Rejected(
                            Box::new(RefusalHyperliquidOrder::CancelTimedOut {
                                words: e.msg.clone(),
                            }),
                            vike_model::RefusalOrderId::OutcomeUnknown,
                        ),
                    );
                    let _ = self.events.blocking_send(advisory);
                }
            }
            Err(e) => {
                for &key in known {
                    let _ = self.events.blocking_send(cancel_rejected(key, &e));
                }
            }
        }
    }

    /// Map the positional cancel response: top-level `err` → reject all; each `"success"` →
    /// [`Event::OrderCanceled`], each `{error}` → [`Event::OrderCancelRejected`] (already gone/filled).
    fn map_cancel_response(&self, response: &Value, known: &[OrderIdKey]) {
        if response.get("status").and_then(|s| s.as_str()) == Some("err") {
            let said = response.get("response").and_then(|r| r.as_str());
            for &key in known {
                let why: Box<dyn vike_errors::ErrorEnum + Send> = match said {
                    Some(words) => {
                        Box::new(RefusalBridgeCoreOrder::Said { words: words.to_string() })
                    }
                    None => Box::new(RefusalHyperliquidOrder::CancelRequestFailed),
                };
                let refused = cancel_event(
                    key,
                    ExecutionClientActorCancelOutcome::Rejected(
                        why,
                        vike_model::RefusalOrderId::VenueRefused,
                    ),
                );
                let _ = self.events.blocking_send(refused);
            }
            return;
        }
        let statuses = response
            .get("response")
            .and_then(|r| r.get("data"))
            .and_then(|d| d.get("statuses"))
            .and_then(|s| s.as_array());
        let Some(statuses) = statuses else {
            return; // unrecognized ok-envelope — the WS/recon owns that residual
        };
        for (st, &key) in statuses.iter().zip(known) {
            let outcome = if st.as_str() == Some("success") {
                ExecutionClientActorCancelOutcome::Canceled
            } else if let Some(err) = st.get("error").and_then(|e| e.as_str()) {
                ExecutionClientActorCancelOutcome::Rejected(
                    Box::new(RefusalBridgeCoreOrder::Said { words: err.to_string() }),
                    vike_model::RefusalOrderId::VenueRefused,
                )
            } else {
                // Sent, and answered with neither `success` nor an error: whether it applied is not said.
                ExecutionClientActorCancelOutcome::Rejected(
                    Box::new(RefusalHyperliquidOrder::CancelNotConfirmed),
                    vike_model::RefusalOrderId::OutcomeUnknown,
                )
            };
            let _ = self.events.blocking_send(cancel_event(key, outcome));
        }
    }

    /// The modify of `order_client_id` may have replaced `oid` (new oid unknown): keep `oid`, remember WHEN, and
    /// retire it so HL's stale `canceled` for it (same cloid) cannot end the live re-placed order.
    fn mark_modify_unknown(&mut self, key: OrderIdKey, oid: u64) {
        if let Some(meta) = self.orders.get_mut(key) {
            meta.unknown_since = Some(std::time::Instant::now());
            meta.requeried = false;
        }
        self.registry.retire_oid(oid);
    }

    /// After an unknown modify, learn the oid the order rests under now. A WS row naming a DIFFERENT
    /// oid proves the replace applied and is adopted (free); a WS row naming the held oid proves
    /// nothing (it may predate the modify, or the modify may not be processed yet), so it never
    /// lifts the old oid's retirement or the unknown mark. Only ONE `orderStatus` by cloid answers
    /// that authoritatively: open under a new oid adopts it; open under the held oid changes NOTHING
    /// until [`RETIRED_TTL`] has passed since the mark (the first modify may still be in flight at the
    /// venue, or `/info` may lag it), after which it withdraws the retirement (the order never moved).
    /// The one-shot is spent only by an answer that settles something: open under a new oid, or the
    /// venue's definitive `unknownOid`. A failed read, a `canceled`/`filled`/`replaced` status (it can
    /// flip under a replace) and an open-under-the-held-oid inside the window leave it unspent. The
    /// OLD oid stays retired otherwise (its stale `canceled` is suppressed, once, within
    /// [`RETIRED_TTL`]).
    fn learn_oid_after_unknown_modify(&mut self, key: OrderIdKey, cloid: &str) {
        let Some(meta) = self.orders.get(key).copied() else { return };
        let Some(since) = meta.unknown_since else { return };
        let Some(old) = meta.oid else { return };
        let new = match self.registry.take_live_oid(cloid) {
            Some(ws) if ws != old => ws,
            _ => {
                if meta.requeried {
                    return;
                }
                let Ok(answer) = self.exchange.resting_oid(cloid) else { return };
                let spend = |orders: &mut OrderKeyIndex<OrderMeta>| {
                    if let Some(m) = orders.get_mut(key) {
                        m.requeried = true;
                    }
                };
                match answer {
                    OrderStatusAnswer::Open(open) if open == old => {
                        if since.elapsed() < RETIRED_TTL {
                            return;
                        }
                        spend(&mut self.orders);
                        self.registry.take_retired(old);
                        open
                    }
                    OrderStatusAnswer::Open(open) => {
                        spend(&mut self.orders);
                        open
                    }
                    OrderStatusAnswer::UnknownOid => {
                        spend(&mut self.orders);
                        return;
                    }
                    OrderStatusAnswer::NotOpen => return,
                }
            }
        };
        if let Some(m) = self.orders.get_mut(key) {
            m.oid = Some(new);
            m.unknown_since = None;
        }
    }

    /// Modify a resting order via native cancel-replace (`Action::Modify`) keyed by the captured
    /// `oid`. No resting oid (not yet accepted / unknown here) or an un-buildable replacement →
    /// a non-terminal [`Event::OrderModifyRejected`] (the order keeps its terms — never swallowed).
    /// Every answer is stamped when it is made: `/exchange` states no time in its reply
    /// (`vike_bridge_core::rest::modify_answer_time`). A modify that joined the queue at `queued_at` and is past
    /// `vike_bridge_core::exec_actor::MAX_MODIFY_WAIT` when its replace would be signed is refused unsent, in the
    /// shared loop's words (`too_old_to_modify`). `order` carries its key and its resting terms (a key with no local
    /// entry — never placed here, or one the session table did not give — is the "no resting venue order" refusal,
    /// nothing sent). Every answer names the order by its key.
    pub(super) fn modify(
        &mut self,
        symbology: &Symbology,
        order: &OrderRequest,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        queued_at: Instant,
    ) {
        let key = order.order_client_id;
        let order_client_id = self.sessions.render(key);
        let refused = |family: vike_model::RefusalOrderId, why: &dyn vike_errors::ErrorEnum| {
            modify_refused(key, family, why, modify_answer_time(None))
        };
        let Some(oid) = self.orders.get(key).and_then(|m| m.oid) else {
            let refused = refused(
                vike_model::RefusalOrderId::ModifyRefused,
                &RefusalHyperliquidOrder::NoRestingOrder,
            );
            let _ = self.events.blocking_send(refused);
            return;
        };
        let cloid = cloid_from_order_client_id(order_client_id.as_str());
        self.learn_oid_after_unknown_modify(key, &cloid);
        let oid = self.orders.get(key).and_then(|m| m.oid).unwrap_or(oid);
        // A previous modify of this order left its outcome unknown: the held oid may be dead. Refuse
        // loudly inside the window instead of aiming a replace at it; a cancel is never blocked.
        if let Some(t) = self.orders.get(key).and_then(|m| m.unknown_since)
            && t.elapsed() < RETIRED_TTL
        {
            let refused = refused(
                vike_model::RefusalOrderId::ModifyRefused,
                &RefusalHyperliquidOrder::PreviousModifyUnknown,
            );
            let _ = self.events.blocking_send(refused);
            return;
        }
        // The passed `order` carries the resting terms; apply the requested changes over them. The
        // modify seam's one price is the TRIGGER of a stop and the limit price of every other kind
        // (`vike_model::modified_order`, the field the order's FSM moves too). It used to land in
        // `price` for a stop as well: the replacement went out at the trigger the stop already had, and
        // the venue answered a modify that moved nothing.
        let mreq = vike_model::modified_order(order, new_qty, new_price, None);
        let wire = match self.build_order_wire(symbology, &mreq, key, &order_client_id) {
            Ok((wire, _)) => wire,
            Err(why) => {
                let refused = refused(vike_model::RefusalOrderId::NotSent, &why);
                let _ = self.events.blocking_send(refused);
                return;
            }
        };
        // Asked here, the last point before the venue: the universe read, the oid requery and a mid read above spend
        // time too, and a replace sent late moves a resting order to a price the market has left.
        if let Some(why) = too_old_to_modify(queued_at) {
            let refused = vike_bridge_core::rest::modify_refused(
                key,
                vike_model::RefusalOrderId::NotSent,
                why,
                modify_answer_time(None),
            );
            let _ = self.events.blocking_send(refused);
            return;
        }
        let action = Action::Modify(ModifyWire { oid, order: wire });
        // Only rows streamed after this send may be read as its outcome.
        self.registry.forget_live_oid(&cloid);
        match self.exchange.place(&action) {
            Ok(response) => match parse_modify_reply(&response) {
                // `/exchange` answers HTTP 200 for a refusal too (`{status:"err"}` or
                // `statuses[0].error`): the order keeps its terms and the venue's reason surfaces.
                ModifyReply::Refused(words) => {
                    let said = RefusalBridgeCoreOrder::Said { words };
                    let refused = refused(vike_model::RefusalOrderId::VenueRefused, &said);
                    let _ = self.events.blocking_send(refused);
                }
                ModifyReply::RefusedNoWords(why) => {
                    let refused = refused(vike_model::RefusalOrderId::VenueRefused, &why);
                    let _ = self.events.blocking_send(refused);
                }
                ModifyReply::Applied { new_oid } => {
                    if let Some(o) = new_oid {
                        if let Some(meta) = self.orders.get_mut(key) {
                            meta.oid = Some(o); // the cancel-replace produced a NEW oid under the same cloid
                            meta.unknown_since = None;
                        }
                        // Retire the OLD oid: HL may stream a stale `canceled` for it (same cloid); the
                        // pump drops that update so it can't cancel the live re-placed order.
                        if o != oid {
                            self.registry.retire_oid(oid);
                        }
                    } else {
                        // Applied, but the reply named no resting/filled oid: the held oid may be dead.
                        self.mark_modify_unknown(key, oid);
                    }
                    let modified = Event::OrderModified(OrderModified {
                        order_client_id: key,
                        venue_order_id: new_oid.map(|o| o.to_string().into()),
                        new_qty,
                        new_price,
                        new_trigger_price: None,
                        timestamp: modify_answer_time(None),
                    });
                    let _ = self.events.blocking_send(modified);
                }
            },
            Err(e) => {
                if e.kind().must_requery() {
                    // Ambiguous post-send timeout: the replace MAY have landed (and then the resting
                    // oid changed). Never claim success or a terminal failure: `modify_rejected` says
                    // "outcome unknown" in the NON-terminal advisory; the WS `orderUpdates`/recon own
                    // the truth.
                    tracing::warn!(venue = VENUE.word(), error = %e, "modify timed out (ambiguous); awaiting WS/recon");
                    self.mark_modify_unknown(key, oid);
                }
                // The shared answer: the transport's words, or the timeout's "outcome unknown" ones.
                let refused = modify_rejected(key, &e, modify_answer_time(None));
                let _ = self.events.blocking_send(refused);
            }
        }
    }
}

/// The tests' reads of the facts this thread keeps, each by the text its key is read from in the state's own table.
#[cfg(test)]
impl<X: HyperliquidExchange> ExecutionState<X> {
    /// The facts kept for `order_client_id`'s order (a test's panic when there are none).
    pub(super) fn meta(&self, order_client_id: &str) -> &OrderMeta {
        self.orders.get(self.sessions.parse(order_client_id)).expect("an order this thread keeps")
    }

    pub(super) fn meta_mut(&mut self, order_client_id: &str) -> &mut OrderMeta {
        let key = self.sessions.parse(order_client_id);
        self.orders.get_mut(key).expect("an order this thread keeps")
    }
}
