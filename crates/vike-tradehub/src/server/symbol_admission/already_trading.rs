//! A symbol the engine already trades: its own lane kept, its rate re-read, a declared leg or an earlier admission planned.

use super::held_grid::order_closes;
use super::lane_twin::{
    engine_own_price_refusal, is_twin_shaped, live_twin_extra_symbol, unconfirmed_leverage_refusal,
};
use super::plan::SymbolPlan;
use super::price_wait::PriceWait;
use super::*;

/// **The order names the engine's OWN symbol: keep its price lane** (decision 0197; [`SymbolAdmitter::hold_lane`]).
/// The engine's own symbol passes the door untouched (no price asked, no admission, no wait), and a `demo`/`live`
/// engine that goes on to hold a position or an order in it would be priced by nobody unless a strategy is mounted
/// there. So a COMMITTING surface (never a Preview) asks the source to hold the lane, and this call asks for no quote
/// and refuses nothing: a limit order a closed market accepts stays accepted. A `paper` engine on a venue priced through
/// its demo login (`crate::readmit::holds_own_lane`) is held the same way, through that login; any other `paper` engine,
/// an engine with no symbol and a surface with no source ask nothing.
pub(super) fn keep_own_lane(
    facts: Option<&dyn SymbolAdmitter>,
    commit: bool,
    key: AccountRef,
    engine: &VenueBlock,
) {
    if commit
        && !engine.symbol.is_empty()
        && crate::readmit::holds_own_lane(engine)
        && let Some(source) = facts
    {
        source.hold_lane(key, &engine.symbol);
    }
}

/// **The order names the engine's OWN symbol and the engine books it through a rate that has aged: the fresh
/// admission to send ahead of the order** (decision 0183, the mounted-symbol amendment; [`SymbolAdmitter::own_symbol_rate`]).
/// Only a COMMITTING surface (a Preview judges the same verdict without the lookup) and only a `demo` engine (a
/// conversion is demo-only: `quote_conversion_tier_refusal`) ask; every engine that books its own symbol at par
/// (all but a non-USD account on a USD-quoted mount) gets `None` from the source and the plan is the untouched pass. A
/// close asks nothing: the read is a gatewayhub round trip, and a stale rate denies only an opening order.
pub(super) fn rerate_own_symbol(
    facts: Option<&dyn SymbolAdmitter>,
    commit: bool,
    key: AccountRef,
    req: &vike_tradehub_client::wire::OrderRequestWire,
    blocks: &[VenueBlock],
    engine: &VenueBlock,
) -> Option<Box<SymbolAdmission>> {
    if commit
        && !engine.symbol.is_empty()
        && engine.tier == Some(AccountTier::Demo)
        && !order_closes(req, blocks)
        && let Some(source) = facts
    {
        source.own_symbol_rate(key, &engine.symbol, engine).map(Box::new)
    } else {
        None
    }
}

/// The plan for a symbol the engine ALREADY trades (a declared leg, or an earlier admission): the
/// order goes as written. An admission of ours that has grown stale (a venue changes a tick or lot
/// rarely, and announces it) is refreshed ahead of it by an ordinary `AdmitSymbol`; a Preview
/// (`commit` false) changes nothing.
///
/// **An engine that trades a symbol says nothing about its PRICE lane**: marks are not journaled, so a
/// symbol an earlier run admitted comes back from the restore trading and with no mark, and the lane is
/// subscribed only if the boot's re-admission reached it (v0.1.66 on the CI box: a restored flat ETHUSDT was
/// denied `no-reference-price` for ever). A real account's opening order therefore ASKS the price lane here too
/// (idempotent: a subscribed symbol is left alone), and with no price yet is held for the first one
/// ([`PriceWait`]) exactly as for a new symbol. A failed ask changes nothing: the engine's own
/// `no-reference-price` stays the fail-closed answer. A close asks nothing, and a due refresh waits for the next order
/// that opens: on a symbol booked through a rate it folds at the rate the engine holds, which the timer keeps fresh.
///
/// ⚠ **EXCEPT for a lane twin's own symbol, where it is no answer at all.** `no-reference-price` asks only of an
/// `on_demand` row and the twin's own symbol is its MOUNTED one, so an engine with no mark there judges a market
/// order at notional zero (every cap passes) and a limit order against itself. An opening order on it is therefore
/// refused when the price cannot be asked for, in words ([`engine_own_price_refusal`]), and the price it waits for
/// is the tap's `door_price`, which is "none yet" until the core was handed the symbol's mark (`DataClientSinkPriceTap`).
pub(super) fn already_trading(
    facts: Option<&dyn SymbolAdmitter>,
    key: AccountRef,
    symbol: String,
    req: &vike_tradehub_client::wire::OrderRequestWire,
    engine: &VenueBlock,
    commit: bool,
) -> SymbolPlan {
    // A close asks neither: both can sit on a gatewayhub round trip (a refresh and its commit, a price lane's facts) for
    // as long as the lease's `request_reply`, past the client's ack wait, and both exist for an order that opens.
    let closes = order_closes(req, std::slice::from_ref(engine));
    let admit = facts
        .filter(|_| commit && !closes)
        .and_then(|source| source.refresh(key, &symbol))
        .filter(|a| a.route_key == key && a.symbol == symbol)
        .map(Box::new);
    let real = matches!(engine.tier, Some(AccountTier::Demo | AccountTier::Live));
    let asked =
        facts.filter(|_| commit && real && !closes).map(|source| source.price(key, &symbol, true));
    if real
        && !closes
        && symbol == engine.symbol
        && is_twin_shaped(key, engine, facts)
        && let Some(why) = engine_own_price_refusal(key, &symbol, facts.is_some(), asked.as_ref())
    {
        return SymbolPlan::Refuse(why);
    }
    // A LIVE lane twin trades another symbol only at a leverage the exchange was SEEN holding for it.
    let mut admit = admit;
    if !closes && live_twin_extra_symbol(key, engine, facts, &symbol) {
        let Some(source) = facts else {
            return SymbolPlan::Refuse(unconfirmed_leverage_refusal(key, &symbol));
        };
        if commit && source.confirmed_leverage(key, &symbol).is_none() {
            // The order asks the exchange AGAIN: the admission is restated so the door's commit runs, and the
            // door refuses the order itself if that commit confirms nothing ([`unconfirmed_leverage_refusal`]).
            admit = admit.or_else(|| {
                source
                    .admission(key, &symbol)
                    .ok()
                    .filter(|a| a.route_key == key && a.symbol == symbol)
                    .map(Box::new)
            });
            if admit.is_none() {
                return SymbolPlan::Refuse(unconfirmed_leverage_refusal(key, &symbol));
            }
        }
    }
    let wait = (matches!(asked, Some(Ok(None))) && !closes).then_some(PriceWait { route_key: key });
    SymbolPlan::Place { symbol, admit, wait }
}
