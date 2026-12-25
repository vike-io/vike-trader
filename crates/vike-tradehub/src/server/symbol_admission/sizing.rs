//! A market order sized at the price this node holds, and the contract value of a symbol the engine does not trade yet.

use super::held_grid::order_closes;
use super::plan::{SymbolPlan, plan_submit_symbol};
use super::*;

#[cfg(doc)]
use super::lane_twin::live_twin_unsized_open;
#[cfg(doc)]
use super::preview_words::submit_symbol_refusal;

/// `admission`'s contract value in the ACCOUNT's currency: the venue's unit times the conversion rate when
/// the admission carries one (`ContractValue::in_account`, the engine's own function), the facts' value
/// untouched when it does not.
fn effective_contract_value(admission: &SymbolAdmission) -> Option<vike_model::ContractValue> {
    match admission.quote_rate {
        None => admission.contract_value,
        Some(rate) => admission.contract_value.unwrap_or_default().in_account(rate),
    }
}

/// **The market order `cmd` is, for the door to judge at the price this node holds**: the `(route key, venue,
/// symbol)` of an OPENING market `Submit` or a bracket with a MARKET entry, on an engine the node published, or
/// `None` for anything else. A close is never sized ([`order_closes`]), as on the live twin. The word is read through
/// `OrderType::parse`, the door the order is lowered through. A blank symbol, or the engine's own in another case, is
/// the engine's spelling: the one its price is kept under.
///
/// Before the first publish no block answers, and a `Submit` is still judged: at a price the node holds, or at the
/// number it names (`ControlLimits::market_reason`), as it was before the door stopped reading that number as a
/// market order's price. An engine missing from a roster that IS published is the routing gates' refusal.
pub(crate) fn market_order_to_size<'a>(
    cmd: &'a CommandWire,
    blocks: &'a [VenueBlock],
) -> Option<(Option<AccountRef>, &'a str, &'a str)> {
    let (venue, symbol, account) = match cmd {
        CommandWire::Submit(req)
            if matches!(OrderType::parse(&req.order_type), Ok(OrderType::Market))
                && !order_closes(req, blocks) =>
        {
            (req.venue.as_str(), req.symbol.as_str(), req.account.as_deref())
        }
        CommandWire::Bracket(b) if b.entry_price.is_none() => {
            (b.venue.as_str(), b.symbol.as_str(), b.account.as_deref())
        }
        CommandWire::OrderList(l)
            if !super::super::order_list::market_opening_legs(l).is_empty() =>
        {
            (l.venue.as_str(), l.symbol.as_str(), l.account.as_deref())
        }
        _ => return None,
    };
    let label = match account {
        None => AccountLabel::Default,
        Some(text) => parse_wire_account(text).ok()?,
    };
    // `None` for a venue word no build knows: before the first publish such a `Submit` is still sized, at the
    // number it names (no price is held under no key).
    let key = account_of(venue, label);
    let symbol = symbol.trim();
    let Some(engine) = key.and_then(|key| blocks.iter().find(|b| b.route_key == key)) else {
        return (blocks.is_empty() && matches!(cmd, CommandWire::Submit(_)))
            .then_some((key, venue, symbol));
    };
    let own = symbol.is_empty() || symbol.eq_ignore_ascii_case(&engine.symbol);
    Some((key, venue, if own { engine.symbol.as_str() } else { symbol }))
}

/// `cmd`, the command [`live_twin_unsized_open`] or [`market_order_to_size`] found, with the price it lacks filled in at `px` so the door's
/// ceiling can size it: a plain order gets `px` as its price (a stop-market the higher of its trigger and `px`),
/// a bracket gets `px` as its entry price. `None` for any other command.
pub(crate) fn priced_for_sizing(cmd: &CommandWire, px: f64) -> Option<CommandWire> {
    match cmd {
        CommandWire::Submit(req) => {
            let mut sized = req.clone();
            sized.price = Some(sized.trigger_price.map_or(px, |trigger| trigger.max(px)));
            // This copy only carries the number to size at: left `market`, the ceiling would not read it.
            sized.order_type = OrderType::Limit.as_str().to_owned();
            Some(CommandWire::Submit(sized))
        }
        CommandWire::Bracket(b) => {
            let mut sized = b.clone();
            sized.entry_price = Some(px);
            Some(CommandWire::Bracket(sized))
        }
        // An order list's market opening leg gets `px` as its price, a plain order's rule.
        // An order list's market opening legs, EVERY one, get `px` as their price, a plain order's rule, so the
        // ceiling's per-leg arm sizes each (a straddle's second entry included).
        CommandWire::OrderList(l) => {
            let legs = super::super::order_list::market_opening_legs(l);
            if legs.is_empty() {
                return None;
            }
            let mut sized = l.clone();
            for i in legs {
                sized.legs[i].price = Some(px);
                sized.legs[i].order_type = OrderType::Limit.as_str().to_owned();
            }
            Some(CommandWire::OrderList(sized))
        }
        _ => None,
    }
}

/// Whether judging this command would cost the facts source a lookup: a Submit on an admitting venue
/// for a symbol the addressed engine does not already trade. The Preview takes a rate token for
/// exactly these (a lookup is a gatewayhub round trip a peer could otherwise flood for free).
pub(crate) fn needs_lookup(cmd: &CommandWire, blocks: &[VenueBlock]) -> bool {
    let CommandWire::Submit(req) = cmd else { return false };
    let Some(rule @ VenueSymbolRule::Admits(_)) = rule_of(&req.venue) else {
        return false;
    };
    submit_engine(cmd, blocks).is_some_and(|b| {
        (!b.symbol.is_empty() || account_wide(rule))
            && req.symbol != b.symbol
            && !b.trades(&req.symbol)
    })
}

/// The published block of the engine a Submit addresses (the same composer of the route key as
/// `account_refusal`), or `None` for any other command, a label that does not parse and an engine that
/// published no block.
fn submit_engine<'a>(cmd: &CommandWire, blocks: &'a [VenueBlock]) -> Option<&'a VenueBlock> {
    let CommandWire::Submit(req) = cmd else { return None };
    let label = match req.account.as_deref() {
        None => AccountLabel::Default,
        Some(text) => parse_wire_account(text).ok()?,
    };
    let key = account_of(&req.venue, label)?;
    blocks.iter().find(|b| b.route_key == key)
}

/// **The contract value of the symbol a Submit names when its engine does not trade it yet**, from the
/// symbol's own facts, in the ACCOUNT's money (`effective_contract_value`). The notional ceiling at the
/// door sizes with it: the engine's published grid lists no row for an unadmitted symbol, so an INVERSE
/// one (an amount of US dollars, no price in its notional) would be sized as `qty · price`. It runs the
/// plan in its Preview form, which reads the facts (cached) and subscribes and refreshes nothing.
///
/// `Ok(None)` is "the grid has the row" (traded already, or not a lookup at all) and "the facts say the
/// default". **`Err(why)` is the plan REFUSING the symbol, in its own words, and the ceiling must not size
/// it**: the grid has no row and the facts gave no value, so the engine's default value would count the
/// pair's own QUOTE money (`qty · price`: 157,000 for 1,000 USDJPY, yen) against a ceiling that is stated
/// in the account's (`ControlLimits::notional_reason`'s default value). The caller waits for the symbol
/// door's verdict instead (`accept_command` refuses with it before the committing plan; the Previews end
/// in [`submit_symbol_refusal`], which is the same plan), so a refused symbol is refused for the reason
/// that is true and an unsized one is never let through.
///
/// **`Ok(Some(row))` also answers a symbol the engine ALREADY trades that was typed in another spelling**
/// (`usdjpy` for the mounted `USDJPY`: one user name in any case, decision 0290): the plan
/// places it on the engine's spelling, and the grid holds the value under THAT name. The ceiling used to look
/// the typed name up, found no row and sized the order at the default value, a figure that is wrong for any
/// engine whose row is not `Linear` 1.0 (an inverse contract, or a mount booked through a rate).
pub(crate) fn foreign_contract_value(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Result<Option<vike_model::ContractValue>, HubRefusal> {
    if !needs_lookup(cmd, blocks) {
        return Ok(None);
    }
    match plan_submit_symbol(cmd, blocks, facts, false) {
        SymbolPlan::Refuse(why) => Err(why),
        SymbolPlan::Place { symbol, admit, .. } => {
            if let Some(engine) = submit_engine(cmd, blocks)
                && engine.trades(&symbol)
            {
                return Ok(Some(engine.contract_value_of(&symbol)));
            }
            Ok(admit.as_deref().and_then(effective_contract_value))
        }
        SymbolPlan::Pass => Ok(None),
    }
}
