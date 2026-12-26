//! An order addressed to its lane's engine, and a live lane twin's extra symbols.

use super::held_grid::order_closes;
use super::*;

#[cfg(doc)]
use super::already_trading::already_trading;
#[cfg(doc)]
use super::sizing::market_order_to_size;

/// Whether `engine`, published under `key`, is its venue's LANE TWIN: the second engine over the default
/// account's row, for the exec lane its default engine does not trade (`vike_venues::lane_twin`).
/// Judged by the table's label, its mount symbol AND the tiers it is derived at (`AccountRowLaneTwin::tiers`: demo and,
/// since the owner opened it on 2026-10-19, live): an account an operator labelled the same and mounted
/// elsewhere is not mistaken for it, and a block that does not say its tier is not judged to be one. And
/// `facts` may know what the block cannot: that the account under the key is an operator's REAL one that
/// spells the label ([`AccountReadiness::real_account_under_twin_label`]; the node's rows derive no twin for it),
/// which a default account's perpetual order must never be rewritten onto.
///
/// ⚠ **At `live` "no real account was reported" is not enough** (review r2, finding 7): the engine must also be
/// POSITIVELY known as the derived twin ([`AccountReadiness::derived_lane_twin`], the watcher's word), because an
/// older real `live` account spelling the label and mounted on the perpetual symbol has the twin's shape to the
/// letter and this answer decides whose keys a default account's order is rewritten onto. The demo tier keeps
/// the absence rule. A restriction that only ADDS a check (the twin's price rule, [`is_twin_shaped`]) does not
/// need the evidence: it fails closed on the shape alone.
pub(in crate::server) fn is_lane_twin_engine(
    key: AccountRef,
    engine: &VenueBlock,
    facts: Option<&dyn SymbolAdmitter>,
) -> bool {
    is_twin_shaped(key, engine, facts)
        && (engine.tier != Some(AccountTier::Live)
            || facts.is_some_and(|source| source.derived_lane_twin(key)))
}

/// Whether `engine` has the SHAPE of its venue's lane twin (the venue is `key`'s, read off the typed key): the
/// table's label, mount symbol and a tier the table opens it at, and not an account the watcher reported as an
/// operator's real one. The shape is all the door needs to ADD a restriction (an opening order on its own symbol
/// needs a price the engine can be judged at, [`already_trading`]); it is not enough to move another account's
/// order onto it ([`is_lane_twin_engine`]).
pub(super) fn is_twin_shaped(
    key: AccountRef,
    engine: &VenueBlock,
    facts: Option<&dyn SymbolAdmitter>,
) -> bool {
    vike_venues::lane_twin(key.venue.word()).is_some_and(|twin| {
        twin.is_shaped(&key.word(), &engine.symbol, engine.tier)
            && !facts.is_some_and(|source| source.real_account_under_twin_label(key))
    })
}

/// What the lane refusal tells the operator to do about the lane the engine does not trade.
///
/// A venue with a lane twin (`vike_venues::lane_twin`) answers it with the account's OWN other engine:
/// a default (spot) engine is told how to get its perpetual lane (state a margin leverage, which derives
/// the twin; no restart), and the twin's engine is told its spot symbols go to the account's own spot
/// engine. Any other venue keeps the sentence this refusal always carried.
pub(super) fn other_lane_hint(
    venue: &str,
    key: AccountRef,
    engine: &VenueBlock,
    want_perp: bool,
    facts: Option<&dyn SymbolAdmitter>,
) -> String {
    let Some(twin) = vike_venues::lane_twin(venue) else {
        let other = if want_perp { "perp" } else { "spot" };
        return format!("or an account mounted on the {other} lane");
    };
    if is_lane_twin_engine(key, engine, facts) {
        return format!(
            "or leave the account unnamed: a spot symbol goes to this account's own spot engine, \
             `{venue}`, and `{key}` is only its perpetual lane"
        );
    }
    if key.is_default() && want_perp {
        // The tiers are the TABLE's (`AccountRowLaneTwin::tiers`), so opening or closing one never leaves this
        // sentence naming the wrong ones.
        let tiers: Vec<&str> = twin.tiers.iter().map(|tier| tier.as_str()).collect();
        return format!(
            "or give this account its perpetual lane: state a margin leverage on its row \
             (`vike-trader account set-leverage --id N --leverage X`, {} accounts only) \
             and the node starts a second engine over the same row and keys, `{venue}#{}`, on \
             the perpetual lane, with no restart; a `.P` order then reaches it by itself",
            tiers.join(" or "),
            twin.label
        );
    }
    let other = if want_perp { "perp" } else { "spot" };
    format!("or an account mounted on the {other} lane")
}

/// **The command as the door addresses it**: a plain Submit (or a Bracket) for a venue whose ONE account
/// runs TWO engines (a lane twin is up, `vike_venues::lane_twin`) is put on the engine of its lane. A perpetual
/// (`.P`) goes to the twin, every other symbol to the default engine, and the address is written out in
/// both cases (`DEFAULT` for the default account).
///
/// WRITTEN OUT, because the core refuses an order that names no account on a venue it runs two engines of
/// (it will not pick one), and a client that has always left the default account unnamed would otherwise
/// have every binance order refused after its `Ack` the moment a twin starts. Only an order for the
/// DEFAULT account (absent, or `DEFAULT`) is touched: another account's order is that account's. A twin
/// that is not up leaves the order exactly as it came, and the plan's refusal names what to do.
///
/// ONE function for both paths that judge a Submit (the command and the Preview), applied
/// before any gate reads the address, so a Preview and a command cannot disagree.
///
/// A `MountStrategy` that names no account is the second thing it addresses (the match arm says why):
/// without it, stating a margin leverage would refuse every strategy mounted at run time on the venue.
pub(crate) fn lane_addressed(
    mut cmd: CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> CommandWire {
    match &mut cmd {
        CommandWire::Submit(req) => {
            if let Some(account) =
                lane_account(&req.venue, &req.symbol, req.account.as_deref(), blocks, facts)
            {
                req.account = Some(account);
            }
        }
        // A BRACKET is a plain order's twin here, and for the same reason: the core refuses an account-less
        // bracket on a venue it runs two engines of, and a `.P` bracket of the default account belongs on
        // the twin (the only engine of that venue that can hold its stop-loss).
        CommandWire::Bracket(b) => {
            if let Some(account) =
                lane_account(&b.venue, &b.symbol, b.account.as_deref(), blocks, facts)
            {
                b.account = Some(account);
            }
        }
        // An ORDER LIST, the bracket's twin: every leg is on one symbol, so the list goes to that symbol's lane.
        CommandWire::OrderList(l) => {
            if let Some(account) =
                lane_account(&l.venue, &l.symbol, l.account.as_deref(), blocks, facts)
            {
                l.account = Some(account);
            }
        }
        // A strategy mount that names no account means the venue's DEFAULT account (every shipped mount
        // does), and the core refuses an account-less mount on a venue it runs two engines of. `DEFAULT`
        // names the unlabelled account and routes to it at any engine count: the engine the mount reached
        // before the twin was up.
        CommandWire::MountStrategy { venue, account, .. }
            if account.is_none() && lane_twin_up(venue, blocks, facts) =>
        {
            *account = Some(RESERVED_DEFAULT_LABEL.to_string());
        }
        _ => {}
    }
    cmd
}

/// Whether `venue` runs both its default engine and its lane twin, as the published blocks say.
fn lane_twin_up(venue: &str, blocks: &[VenueBlock], facts: Option<&dyn SymbolAdmitter>) -> bool {
    let Some(twin) = vike_venues::lane_twin(venue) else { return false };
    let Some(twin_key) = twin_account(twin) else { return false };
    let published = |key: AccountRef| blocks.iter().find(|b| b.route_key == key);
    published(AccountRef { label: AccountLabel::Default, ..twin_key }).is_some()
        && published(twin_key).is_some_and(|b| is_lane_twin_engine(twin_key, b, facts))
}

/// [`lane_addressed`]'s verdict for an order or a bracket on (`venue`, `symbol`) naming `account`: the
/// account text it is for, or `None` to leave it as it is.
fn lane_account(
    venue: &str,
    symbol: &str,
    account: Option<&str>,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Option<String> {
    let twin = vike_venues::lane_twin(venue)?;
    if !matches!(account, None | Some(RESERVED_DEFAULT_LABEL)) {
        return None;
    }
    let published = |key: AccountRef| blocks.iter().find(|b| b.route_key == key);
    let twin_key = twin_account(twin)?;
    published(twin_key).filter(|b| is_lane_twin_engine(twin_key, b, facts))?;
    if vike_catalog::on_futures_lane(venue, symbol) {
        Some(twin.label.to_string())
    } else {
        published(AccountRef { label: AccountLabel::Default, ..twin_key })
            .map(|_| RESERVED_DEFAULT_LABEL.to_string())
    }
}

/// The account key of `twin`, read once from the table's own word (`vike_venues::AccountRowLaneTwin::route_key`, a
/// text the table test pins as a valid key): `None` only for a table row no key can hold.
fn twin_account(twin: &vike_venues::AccountRowLaneTwin) -> Option<AccountRef> {
    AccountRef::from_word(&twin.route_key()).ok()
}

/// **Whether `symbol` is an EXTRA symbol (not the mounted one) of a LIVE engine that has the lane twin's shape**:
/// the case where the leverage the exchange holds for the symbol must be the one the account stated (review r2,
/// finding 6). A symbol admitted into a twin is made to hold the account's figure by the gatewayhub's commit and
/// read back; when that is not confirmed, a DEMO twin trades it at the engine's own rate as it always did (the
/// exchange keeps whatever it held for the symbol, said in the gatewayhub's log), while a LIVE one must not: it
/// would trade real money at a leverage nobody chose.
pub(crate) fn live_twin_extra_symbol(
    key: AccountRef,
    engine: &VenueBlock,
    facts: Option<&dyn SymbolAdmitter>,
    symbol: &str,
) -> bool {
    engine.tier == Some(AccountTier::Live)
        && symbol != engine.symbol
        && is_twin_shaped(key, engine, facts)
}

/// The refusal for an opening order on a LIVE lane twin's extra symbol whose leverage the exchange has not
/// confirmed ([`live_twin_extra_symbol`]).
pub(crate) fn unconfirmed_leverage_refusal(key: AccountRef, symbol: &str) -> HubRefusal {
    RefusalTradehubSymbol::LeverageUnconfirmed { key, symbol: symbol.to_string() }.into()
}

/// **An opening order with NO price of its own (a market or stop-market, whatever price the market order names:
/// `OrderRequestWire::limit_price`), or a bracket with a MARKET entry, on a
/// LIVE lane twin's own symbol**: the `(route key, symbol)` the door must size it for, or `None`. The door's notional ceiling cannot size a priceless
/// order on a linear contract (`ControlLimits::vet_notional`: `(None, Linear) => None`, "the core's to judge"),
/// and the core judges it at the engine's MARK, which a twin's own symbol may not have had yet (the mounted
/// symbol is priced in the twin only by the mark `DataClientSinkPriceTap` hands the core, and a cold or restored engine holds
/// none): notional zero, every cap passing. So on the one engine that reaches MAINNET through this path the
/// door sizes the order itself, at the price its own look-up holds ([`accept_command`]), and the ceiling binds
/// whatever the engine knows. What is this engine's alone is the refusal when that look-up holds nothing, and a
/// stop-market sized at the higher of its trigger and the price; every engine's market order is judged at the
/// price by `ControlLimits::market_reason` ([`market_order_to_size`]).
pub(crate) fn live_twin_unsized_open(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Option<(AccountRef, String)> {
    // A plain opening order with no price, or a BRACKET with a MARKET entry: the entry opens the position, and
    // the door's ceiling sizes a bracket by its priced legs alone (its stop-loss and take-profit, which a
    // client can set far under the entry's worth: `check_bracket` only asks the stop under the target).
    let (venue, symbol, account) = match cmd {
        CommandWire::Submit(req) if req.limit_price().is_none() && !order_closes(req, blocks) => {
            (&req.venue, &req.symbol, req.account.as_deref())
        }
        CommandWire::Bracket(b) if b.entry_price.is_none() => {
            (&b.venue, &b.symbol, b.account.as_deref())
        }
        // An ORDER LIST with an opening market leg (any of them), the bracket's market entry one verb over.
        CommandWire::OrderList(l)
            if !super::super::order_list::market_opening_legs(l).is_empty() =>
        {
            (&l.venue, &l.symbol, l.account.as_deref())
        }
        _ => return None,
    };
    let label = match account {
        None => AccountLabel::Default,
        Some(text) => parse_wire_account(text).ok()?,
    };
    let key = account_of(venue, label)?;
    let engine = blocks.iter().find(|b| b.route_key == key)?;
    // Both are USER names (decision 0290), one per kept row ignoring case: a match ignoring case is the engine's own
    // instrument on every venue, a case-kept hyperliquid coin included (`KPEPEUSDC.P`; audit HL-5).
    let own = symbol.trim().eq_ignore_ascii_case(&engine.symbol);
    (own && engine.tier == Some(AccountTier::Live) && is_twin_shaped(key, engine, facts))
        .then(|| (key, engine.symbol.clone()))
}

/// **Why an opening order on a lane twin's OWN symbol cannot be judged**, or `None` (see [`already_trading`]):
/// the surface has no price source at all, or the source says no feed can be had. "None yet" is not here: the
/// order waits for the first price.
pub(super) fn engine_own_price_refusal(
    key: AccountRef,
    symbol: &str,
    has_source: bool,
    asked: Option<&Result<Option<f64>, String>>,
) -> Option<HubRefusal> {
    let symbol = symbol.to_string();
    if !has_source {
        return Some(RefusalTradehubSymbol::TwinNoPriceSource { key, symbol }.into());
    }
    match asked {
        Some(Err(why)) => {
            Some(RefusalTradehubSymbol::TwinNoPriceFeed { key, symbol, why: why.clone() }.into())
        }
        _ => None,
    }
}
