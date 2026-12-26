//! An opening order held for its symbol's first price, and how long the door holds it (`PRICE_WAIT`).

use super::held_grid::order_closes;
use super::lane_twin::is_twin_shaped;
use super::plan::SymbolPlan;
use super::*;

#[cfg(doc)]
use super::preview_words::no_price_note;

/// Where to ask for the price an opening order is waiting on: the account, which carries its typed venue.
#[derive(Debug, PartialEq)]
pub(crate) struct PriceWait {
    pub(crate) route_key: AccountRef,
}

/// **The wait an OPENING order with no price of its own owes on the engine's OWN symbol: no trading without a price**
/// (the owner, 2026-10-30). With no quote in the tap the engine holds no mark, so such an order is judged at notional
/// zero: every cap passes, and on a grid with no `min_notional` (ctrader) nothing else stops it. So a committing
/// surface holds it for the first price, as a lane twin's own symbol is held, and [`await_price`] refuses it by name if
/// none comes. A close is never held ([`order_closes`]), a priced or triggered order names its reference price, a
/// strategy mount's feed prices its own engine ([`SymbolAdmitter::priced_by_mount`]), and a surface with no source has
/// nobody to ask (`market_reason` is all that binds it). A Preview subscribes nothing and holds nothing: it says what
/// the send would refuse, a feed that cannot be had, and "none yet" is [`no_price_note`]'s.
pub(super) fn own_first_price(
    req: &vike_tradehub_client::wire::OrderRequestWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
    commit: bool,
    key: AccountRef,
    engine: &VenueBlock,
) -> Result<Option<PriceWait>, HubRefusal> {
    let Some(source) = facts else { return Ok(None) };
    if engine.symbol.is_empty()
        || !crate::readmit::holds_own_lane(engine)
        || req.own_price().is_some()
        || order_closes(req, blocks)
        || source.priced_by_mount(key.venue, &engine.symbol)
    {
        return Ok(None);
    }
    if commit {
        return Ok(Some(PriceWait { route_key: key }));
    }
    match source.price(key, &engine.symbol, false) {
        Err(why) => {
            Err(RefusalTradehubSymbol::NoPriceFeed { symbol: engine.symbol.clone(), why }.into())
        }
        Ok(_) => Ok(None),
    }
}

/// **The statement that makes `px` the engine's first mark for its own `symbol`, when the door held an order for it on
/// such an engine** ([`own_first_price`]): it rides the lane ahead of the order, so the first mark does not race the
/// tick, and a labelled engine, which no quote reaches on its own symbol, has one at all. No admission (the mounted arm
/// of `Engine::admit_symbol` writes this mark and nothing else, and the source spends no slot and tells the
/// daemon nothing), no facts look-up. `None` for an engine that books its own symbol through a rate (such a statement
/// must name the currency, and the engine would refuse it) and for a lane twin, whose wait carries an admission.
pub(crate) fn own_first_mark(
    wait: &PriceWait,
    symbol: &str,
    px: f64,
    made_ms: Option<i64>,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Option<SymbolAdmission> {
    let engine = blocks.iter().find(|b| b.route_key == wait.route_key)?;
    (engine.symbol == symbol
        && engine.quote_rates.is_empty()
        && !is_twin_shaped(wait.route_key, engine, facts))
    .then(|| SymbolAdmission {
        route_key: wait.route_key,
        symbol: symbol.to_string(),
        grid: vike_model::SymbolGrid::default(),
        contract_value: None,
        initial_mark: Some(px),
        initial_mark_ms: made_ms,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    })
}

/// Finish a placement of a NEW symbol: an OPENING order needs a price (the collar, the exposure caps
/// and the account margin are all judged at the mark, and an admitted symbol has none until its feed
/// delivers one). With `commit` the source subscribes the feed (once); a Preview only READS. A price
/// already here is a plain placement; none yet is a placement that must WAIT ([`PriceWait`], only
/// when committing); a feed that cannot be had is a refusal, `Err` with the source's words (the caller says which
/// engine refused, `RefusalTradehubSymbol::NewNoPriceFeed`). A reduce-only order is never held up or refused for want of a
/// price, but still subscribes the feed so the symbol is priced afterwards.
pub(super) fn with_price(
    req: &vike_tradehub_client::wire::OrderRequestWire,
    facts: Option<&dyn SymbolAdmitter>,
    key: AccountRef,
    symbol: String,
    mut admit: Option<Box<SymbolAdmission>>,
    commit: bool,
) -> Result<SymbolPlan, String> {
    let mut wait = None;
    if let Some(source) = facts {
        match source.price(key, &symbol, commit) {
            // The price seen NOW rides the admission as the engine's first mark for the symbol, with
            // the time it was made.
            Ok(Some(px)) => {
                if let Some(a) = admit.as_mut() {
                    a.initial_mark = Some(px);
                    a.initial_mark_ms = source.price_made_ms(key.venue, &symbol, px);
                }
            }
            Ok(None) if !req.reduce_only && commit => {
                wait = Some(PriceWait { route_key: key });
            }
            Ok(None) => {}
            Err(why) if !req.reduce_only => return Err(why),
            Err(_) => {}
        }
    }
    Ok(SymbolPlan::Place { symbol, admit, wait })
}

/// How long the door holds an opening order for the first price of a symbol whose feed it just
/// subscribed. A pump delivers its first quote in well under a second; past this the order is
/// refused and the operator retries (the subscription stays), unless the price lane says its stream is
/// down ([`SymbolAdmitter::lane_verdict`]), which the refusal then carries instead of "retry".
///
/// ⚠ Built from `vike_config::config::DOOR_PRICE_WAIT_MS`, the number the CLIENT's default ack wait
/// (`config.node_ack_wait_ms`) is derived from, so the client outlasts this hold and reads its refusal.
/// Moving the hold means moving that one constant; `the_default_ack_wait_outlasts_the_doors_price_hold`
/// (`server/tests/admits_any_symbol.rs`) is the pin that the two cannot drift apart.
pub(crate) const PRICE_WAIT: std::time::Duration =
    std::time::Duration::from_millis(vike_config::config::DOOR_PRICE_WAIT_MS as u64);

/// Hold the order until `wait`'s symbol has a price, or say why not. Blocks the CONNECTION thread
/// (up to [`PRICE_WAIT`]), never the core, and never at all for a source that does not
/// [`SymbolAdmitter::waits`] (it gets one look and a prompt "retry").
pub(crate) fn await_price(
    facts: &dyn SymbolAdmitter,
    wait: &PriceWait,
    symbol: &str,
) -> Result<f64, HubRefusal> {
    let deadline = std::time::Instant::now() + PRICE_WAIT;
    loop {
        match facts.price(wait.route_key, symbol, true) {
            Ok(Some(px)) => return Ok(px),
            Ok(None) if facts.waits() && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Ok(None) => {
                let held = facts.waits().then(|| PRICE_WAIT.as_secs());
                // The lane's own verdict beats "retry": a stream in a gap does not deliver by waiting.
                let refusal = match facts.lane_verdict(wait.route_key, symbol) {
                    Some(verdict) => RefusalTradehubSymbol::PriceStreamDown {
                        symbol: symbol.to_string(),
                        held: held.map_or_else(String::new, |s| format!(" after {s} s")),
                        verdict,
                    },
                    None => RefusalTradehubSymbol::NoPriceYet {
                        symbol: symbol.to_string(),
                        held: held.map_or_else(String::new, |s| format!(" in {s} s")),
                    },
                };
                return Err(refusal.into());
            }
            Err(why) => {
                return Err(
                    RefusalTradehubSymbol::NoPriceFeed { symbol: symbol.to_string(), why }.into()
                );
            }
        }
    }
}
