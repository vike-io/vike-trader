//! A `paper` account's refusals: the market closed, no demo login, no bars, no quote, no mount, no feed.

use super::held_grid::bracket_entry_order;
use super::*;
use vike_venues::venue_held_lane::{HeldLane, held_lane_for};

#[cfg(doc)]
use super::plan::plan_submit_symbol;

/// **Refuse an order to a `paper` account whose venue's market is closed at `now_ms`, in words**
/// (`vike_venues::session::paper_waits_for_open`; the owner, 2026-11-21: a paper account lives by its venue's clock).
/// A paper book meets a new order at the last quote it holds, which on a closed market is the one before the close, so it would
/// fill on a stale price (decision 0285's amendment of 2026-11-17: a paper market order fills at the CURRENT quote or not
/// at all), or rest on a book no quote reaches until the open. Decision 0236's note-never-a-refusal is about an order
/// SENT to a venue that decides itself; a paper book is the node's own. The four verbs that place an
/// order (a submit, a bracket, an order list, a combo) are judged, on the newest published block of the account they
/// address; a cancel, a modify and the reducing plane pass. The door and the Preview ask it before the plan.
pub(crate) fn paper_market_closed_refusal(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    now_ms: i64,
) -> Option<HubRefusal> {
    let (venue, account) = match cmd {
        CommandWire::Submit(req) => (&req.venue, &req.account),
        CommandWire::Bracket(b) => (&b.venue, &b.account),
        CommandWire::OrderList(l) => (&l.venue, &l.account),
        CommandWire::Combo(c) => (&c.venue, &c.account),
        _ => return None,
    };
    // A label this gate cannot parse belongs to `lower_command`'s refusal, as in `account_refusal`.
    let label = match account.as_deref() {
        None => AccountLabel::Default,
        Some(text) => parse_wire_account(text).ok()?,
    };
    let key = account_of(venue, label)?;
    let engine = blocks.iter().rev().find(|b| b.route_key == key)?;
    let open = vike_venues::session::paper_waits_for_open(engine.tier, engine.venue, now_ms)?;
    let closed = paper_market_closed(engine.venue.word(), open);
    Some(RefusalTradehubSymbol::PaperMarketClosed { closed }.into())
}

/// **The account `venue`'s price stream needs running, and what to do, in words**: named by whose login the stream rides
/// at the gatewayhub (`crate::feeds::paper_price_login`, the rule `TradeLeaseRegistry`'s `pick_demo_login` checks), so
/// the refusal names the very account the stream would use.
#[must_use]
pub(crate) fn demo_login_needed(venue: &str) -> String {
    match crate::feeds::paper_price_login(venue) {
        Some(CredentialedStreamLogin::DefaultAccount) => format!(
            "{venue}'s price stream logs in as its DEFAULT account (`{venue}`) at the demo tier, and that account does \
             not run here at demo (a labelled demo account does not carry this stream). Run the DEFAULT {venue} \
             account at demo (`account.active = 1` on its `demo` row)"
        ),
        _ => format!(
            "{venue}'s price stream rides the session a running demo account of {venue} holds, and no demo account \
             of {venue} runs here. Arm one (`account.active = 1` on its `demo` row)"
        ),
    }
}

/// **Why every order of `engine` is refused: it is a `paper` account of a venue whose paper book is priced and filled
/// from the venue's DEMO login** (`crate::feeds::paper_quotes_through_demo`: dukascopy, fxcm, ibkr), **and no demo
/// account of the venue runs here** ([`SymbolAdmitter::demo_login`]; a node with no source has none). Such an order
/// would rest unfilled for ever, so it is refused in words instead (the owner: it must never sit silent). `None` for
/// every other engine.
pub(super) fn paper_without_demo_login(
    facts: Option<&dyn SymbolAdmitter>,
    engine: &VenueBlock,
) -> Option<HubRefusal> {
    let venue = engine.venue.word();
    (engine.tier == Some(AccountTier::Paper)
        && crate::feeds::paper_quotes_through_demo(venue)
        && facts.is_none_or(|source| !source.demo_login(engine.route_key.venue)))
    .then(|| {
        RefusalTradehubSymbol::PaperWithoutDemoLogin {
            no_login: no_demo_login(venue),
            venue: engine.venue,
            needed: demo_login_needed(venue),
        }
        .into()
    })
}

/// **Why every order of `engine` on `symbol` is refused: it is a `paper` account no strategy mount's feed prices AND no
/// quote lane of its venue can reach** (the venue is one the node never opens a lane of on its own initiative, a
/// `HeldLane::Never` row of `vike_venues::venue_held_lane::held_lane_for`; or no price feed of the venue runs here,
/// [`SymbolAdmitter::price_source`]), or `None`. Every other
/// paper account is priced from its own symbol's HELD quote lane (`crate::readmit::holds_own_lane`): a manual order
/// fills at the CURRENT ask or bid on every venue, mounted or not, never at a past or a bar price (the owner, 2026-11-16:
/// "it has to be the same for ALL"). A source that cannot tell ([`SymbolAdmitter::bar_series`]'s default) and a node
/// with no source refuse nothing; a venue priced through its demo login is [`paper_without_demo_login`]'s, and an engine
/// mounted on no symbol (polymarket's account-wide one) is left to the planner.
pub(super) fn paper_without_bars(
    facts: Option<&dyn SymbolAdmitter>,
    engine: &VenueBlock,
    symbol: &str,
) -> Option<HubRefusal> {
    let venue = engine.venue.word();
    if engine.tier != Some(AccountTier::Paper)
        || engine.symbol.is_empty()
        || crate::feeds::paper_quotes_through_demo(venue)
    {
        return None;
    }
    let typed = engine.route_key.venue;
    let source = facts.filter(|source| !source.bar_series(typed, symbol))?;
    let why = match held_lane_for(typed) {
        HeldLane::Never(why) => why.to_string(),
        HeldLane::Held if crate::feeds::paper_quote_lane(venue) => {
            source.price_source(typed).err()?
        }
        HeldLane::Held => format!("this node has no price feed arm for {venue}"),
    };
    Some(no_quote_reaches(symbol, engine.venue, why))
}

/// The refusal of a `paper` order whose symbol no quote can reach ([`paper_without_bars`]): `why` names the cause.
fn no_quote_reaches(symbol: &str, venue: Venue, why: String) -> HubRefusal {
    RefusalTradehubSymbol::PaperNoQuote { symbol: symbol.to_string(), venue, why }.into()
}

/// The refusal of a `paper` order on a symbol no strategy mount trades on this node ([`paper_without_bars`],
/// [`paper_unmounted_refusal`]).
fn no_mount_trades(symbol: &str, venue: Venue) -> HubRefusal {
    RefusalTradehubSymbol::PaperUnmounted { symbol: symbol.to_string(), venue }.into()
}

/// The refusal of a `paper` order on a paper-only node whose feeds reach no series of `symbol` ([`paper_unmounted_refusal`]):
/// a mount trades it, but one made while the node runs, or as a declared leg, and the feeds were wired at the start.
fn no_feed_reaches(symbol: &str, venue: Venue) -> HubRefusal {
    RefusalTradehubSymbol::PaperUnfed { symbol: symbol.to_string(), venue }.into()
}

/// **[`paper_without_bars`] for a node with NO source to ask** (the paper-only arm, `flags.tradehub_live` off, holds no
/// lease registry: the default setup of a new box), decided from the strategy mounts the node itself publishes: a
/// `paper` engine's order on a symbol no published mount trades (as its own symbol or a declared leg) is refused in the
/// same words. `mounts` are the published rows the door holds for an order (`crate::publish`'s `named_mounts`). On a
/// paper-only node `fed` holds the series its feeds were wired for at its start (`ControlLimits::fed_series`): a symbol a
/// mount trades that none of them reaches (a runtime mount's, a declared leg) is refused too ([`no_feed_reaches`]). A
/// combo is judged leg by leg. A node WITH a source is judged by it inside [`plan_submit_symbol`] instead, and a venue
/// priced through its demo login by [`paper_without_demo_login`] there. The door and the Preview both ask it, just
/// before the plan.
pub(crate) fn paper_unmounted_refusal(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
    mounts: &[vike_execution::MountView],
    fed: Option<&[vike_model::SeriesKey]>,
) -> Option<HubRefusal> {
    if facts.is_some() {
        return None;
    }
    let one = |req: vike_tradehub_client::wire::OrderRequestWire| {
        (req.venue, req.account, vec![req.symbol])
    };
    let (venue, account, symbols): (String, Option<String>, Vec<String>) = match cmd {
        CommandWire::Submit(req) => one(req.clone()),
        CommandWire::Bracket(b) => one(bracket_entry_order(b)),
        CommandWire::OrderList(l) => one(super::super::order_list::planned_order(l)?),
        CommandWire::Combo(c) => (
            c.venue.clone(),
            c.account.clone(),
            c.legs.iter().map(|leg| leg.symbol.to_string()).collect(),
        ),
        _ => return None,
    };
    let label = match account.as_deref() {
        None => AccountLabel::Default,
        Some(text) => parse_wire_account(text).ok()?,
    };
    let key = account_of(&venue, label)?;
    let engine = blocks.iter().find(|b| b.route_key == key)?;
    let venue = engine.venue.word();
    if engine.tier != Some(AccountTier::Paper)
        || engine.symbol.is_empty()
        || crate::feeds::paper_quotes_through_demo(venue)
    {
        return None;
    }
    symbols.iter().find_map(|wanted| {
        let symbol = if engine.trades(wanted) { wanted.as_str() } else { engine.symbol.as_str() };
        let mounted =
            mounts.iter().filter(|m| m.kind == vike_execution::MountViewKind::Mount).any(|m| {
                (m.venue == Some(engine.venue) && m.symbol == symbol)
                    || m.legs
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .any(|(v, s)| v == venue && s == symbol)
            });
        if !mounted {
            return Some(no_mount_trades(symbol, engine.venue));
        }
        let reached = fed.is_none_or(|fed| {
            fed.iter().any(|k| k.instrument.venue == engine.venue && k.instrument.symbol == symbol)
        });
        (!reached).then(|| no_feed_reaches(symbol, engine.venue))
    })
}
