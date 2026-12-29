//! What the Preview says: the refusal the door would give, and the notes beside an order it accepted.

use super::held_grid::{held_grid_refusal, rounding_note};
use super::plan::{SymbolPlan, plan_submit_symbol};
use super::sizing::market_order_to_size;
use super::*;
use vike_model::orders::client_id::OrderSessionsRead;

/// The refusal the Preview surfaces print: [`plan_submit_symbol`]'s `Refuse`, then the door's post-only
/// crossing check on the symbol the plan would send the order on (`post_only_cross_refusal`: the same call
/// `accept_command` makes, so a preview and a command answer one frame alike while the tap holds the same book).
/// A PREVIEW: it reads (a facts lookup is cached and read-only) and never subscribes a price feed,
/// refreshes a grid or waits.
pub(crate) fn submit_symbol_refusal(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Option<HubRefusal> {
    match plan_submit_symbol(cmd, blocks, facts, false) {
        SymbolPlan::Refuse(why) => Some(why),
        // No published row is handed here (a Submit's step): so no table holds one either.
        SymbolPlan::Pass => {
            super::super::post_only_door::post_only_cross_refusal(cmd, None, blocks, facts)
                .or_else(|| held_grid_refusal(cmd, None, &[], &OrderSessions::new(), blocks, facts))
        }
        SymbolPlan::Place { symbol, .. } => {
            super::super::post_only_door::post_only_cross_refusal(cmd, Some(&symbol), blocks, facts)
                .or_else(|| {
                    let none = OrderSessions::new();
                    held_grid_refusal(cmd, Some(&symbol), &[], &none, blocks, facts)
                })
        }
    }
}

/// `cmd` as the send would carry it, for a Preview: on the symbol the plan places it on. The price the node holds is kept
/// under that spelling (`ethusdt` market, `ETHUSDT` priced), and the send sizes after its plan. A PREVIEW's plan: it
/// reads and subscribes nothing.
pub(crate) fn as_planned(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> CommandWire {
    let mut planned = cmd.clone();
    if let (CommandWire::Submit(req), SymbolPlan::Place { symbol, .. }) =
        (&mut planned, plan_submit_symbol(cmd, blocks, facts, false))
    {
        req.symbol = symbol;
    }
    planned
}

/// **What a Preview cannot say about an order it accepted: the market order `cmd` is has no price held yet**, so the
/// ceiling did not size it. The send holds it for the first price and judges it at that, and may refuse what this
/// accepted. `None` for a `paper` engine, which holds no order for a price, and a symbol a strategy mount prices.
pub(super) fn no_price_note(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Option<String> {
    let (key, _, symbol) = market_order_to_size(cmd, blocks)?;
    let key = key?;
    let engine = blocks.iter().find(|b| b.route_key == key)?;
    let source = facts?;
    let held = matches!(engine.tier, Some(AccountTier::Demo | AccountTier::Live))
        && !source.priced_by_mount(key.venue, symbol);
    (held && matches!(source.price(key, symbol, false), Ok(None))).then(|| {
        format!(
            "no price is held for `{symbol}` yet, so this preview could not size the order: the send waits \
             for the first price, judges it at that price, and refuses it if none comes"
        )
    })
}

/// What a Preview says beside an order it accepted, on the symbol the send would carry ([`as_planned`]): what its
/// quantity goes out as ([`rounding_note`]) and that no price is held for it ([`no_price_note`]).
pub(crate) fn preview_notes(
    cmd: &CommandWire,
    orders: &[vike_execution::OrderView],
    sessions: &dyn OrderSessionsRead,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Vec<String> {
    let planned = as_planned(cmd, blocks, facts);
    rounding_note(&planned, None, orders, sessions, blocks, facts)
        .into_iter()
        .chain(no_price_note(&planned, blocks, facts))
        .collect()
}
