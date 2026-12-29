//! The plan for a plain Submit's symbol (`SymbolPlan`) and the admission a reconcile confirm needs first.

use super::already_trading::{already_trading, keep_own_lane, rerate_own_symbol};
use super::currency::{quote_conversion_refusal, quote_refusal, stock_conversion_missing};
use super::held_grid::{GridShort, bracket_entry_order, grid_refusal};
use super::lane_twin::{is_twin_shaped, other_lane_hint};
use super::money_model::{
    contract_kind_refusal, ibkr_engine_money, ibkr_forex, money_model_refusal, money_word,
    pair_money, row_of, settle_coin_refusal,
};
use super::paper::{paper_without_bars, paper_without_demo_login};
use super::price_wait::{PriceWait, own_first_price, with_price};
use super::*;
use vike_venues::venue_money_model_fence::{MoneyModelFence, money_model_fence_for};

#[cfg(doc)]
use super::held_grid::order_closes;

/// **The admission to send AFTER `admission` when the daemon's commit confirmed a leverage for its
/// symbol**: `admission` restated with `initial_margin_requirement = 1 / leverage` (the symbol's own margin rate,
/// which the engine accepts on a refresh and writes to its per-symbol row), or `None` when the source
/// confirmed nothing, the figure is not a leverage (below 1x or not finite: the engine would refuse the
/// whole admission with `bad-im-requirement`), or `admission` already says that rate. The caller sends
/// it ahead of the order it is judging, on the lane the first admission rode.
pub(crate) fn with_confirmed_leverage(
    source: &dyn SymbolAdmitter,
    admission: &SymbolAdmission,
) -> Option<SymbolAdmission> {
    let leverage = source.confirmed_leverage(admission.route_key, &admission.symbol)?;
    if !(leverage.is_finite() && leverage >= 1.0) {
        return None;
    }
    let initial_margin = 1.0 / leverage;
    (admission.initial_margin_requirement != Some(initial_margin)).then(|| SymbolAdmission {
        initial_margin_requirement: Some(initial_margin),
        ..admission.clone()
    })
}

/// The door's verdict on a plain Submit's symbol.
#[derive(Debug, PartialEq)]
pub(crate) enum SymbolPlan {
    /// Not this gate's, or already placeable exactly as written: send the order untouched.
    Pass,
    /// Refused: the refusal frame the caller gets (`crate::refusals::RefusalTradehubSymbol`, its id and its words).
    Refuse(HubRefusal),
    /// Send the order on `symbol` (the canonical spelling); `admit`, when present, goes first; `wait`,
    /// when present, says the symbol has no price yet and the order is held for one.
    Place { symbol: String, admit: Option<Box<SymbolAdmission>>, wait: Option<PriceWait> },
}

/// The engine's trade list as the refusal prints it (an engine mounted on no symbol lists only what it admitted;
/// empty when it admitted none).
fn trades_text(engine: &VenueBlock) -> String {
    std::iter::once(&engine.symbol)
        .filter(|s| !s.is_empty())
        .chain(engine.extra_symbols.iter())
        .map(|s| format!("`{s}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the refusal of `symbol` on the engine at `key` says of that engine, naming what it does trade: the
/// `engine` of every `crate::refusals::RefusalTradehubSymbol` that refuses a symbol the engine does not trade.
pub(super) fn engine_words(key: AccountRef, engine: &VenueBlock, symbol: &str) -> String {
    let trades = trades_text(engine);
    if trades.is_empty() {
        // An engine mounted on no symbol (polymarket's) that has admitted none yet.
        format!(
            "this node's `{key}` engine was started on no symbol and has admitted none, so `{symbol}` \
             cannot be traded"
        )
    } else {
        format!("this node's `{key}` engine trades {trades} only, not `{symbol}`")
    }
}

/// **A Polymarket order typed by its market NAME goes on the outcome's token id from the first gate on.** Its position
/// is booked under the id, so every gate that asks whether the order closes ([`order_closes`]: the ceiling, the balance
/// wait, the price wait) read a SELL by `slug:Outcome` as flat: an over-ceiling close limit was refused, and with no
/// price held the close was refused "retry", while the same order by its id went. So the name is resolved once, ahead of
/// them, and everything after reads the id, as if the operator had typed it, the plan included.
///
/// Only a book holding something has anything to close: an order on a flat one keeps the plan's own resolution, after
/// its refusals that cost no lookup. A name the source cannot resolve is the plan's refusal, in its words.
pub(crate) fn outcome_name_resolved(
    cmd: &mut CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Result<(), HubRefusal> {
    let (CommandWire::Submit(req), Some(source)) = (cmd, facts) else { return Ok(()) };
    let typed = req.symbol.trim();
    if !matches!(
        rule_of(&req.venue),
        Some(VenueSymbolRule::Admits(VenueSymbolSpelling::OutcomeToken))
    ) || typed.is_empty()
        || is_outcome_token(typed)
    {
        return Ok(());
    }
    let label = match req.account.as_deref() {
        None => AccountLabel::Default,
        Some(text) => match parse_wire_account(text) {
            Ok(label) => label,
            Err(_) => return Ok(()),
        },
    };
    let Some(key) = account_of(&req.venue, label) else { return Ok(()) };
    let Some(engine) = blocks.iter().find(|b| b.route_key == key) else { return Ok(()) };
    if !matches!(engine.tier, Some(AccountTier::Demo | AccountTier::Live))
        || engine.positions.iter().all(|p| p.size == 0.0)
    {
        return Ok(());
    }
    match source.resolve(key, typed) {
        Ok(token) => {
            req.symbol = token;
            Ok(())
        }
        Err(why) => Err(RefusalTradehubSymbol::NameUnresolved {
            engine: engine_words(key, engine, typed),
            why,
        }
        .into()),
    }
}

/// polymarket signs every order as a limit at its price, so a MARKET order that names one would rest or fill at that
/// number while the ceilings size it at the market. Its bridge refuses it after the `Ack` (the backstop): said here,
/// a Preview says it too.
fn market_price_refusal(req: &vike_tradehub_client::wire::OrderRequestWire) -> Option<HubRefusal> {
    let venue = Venue::from_word(&req.venue)?;
    (matches!(
        rule_of(&req.venue),
        Some(VenueSymbolRule::Admits(VenueSymbolSpelling::OutcomeToken))
    ) && matches!(OrderType::parse(&req.order_type), Ok(OrderType::Market))
        && req.price.is_some())
    .then(|| RefusalTradehubSymbol::MarketOrderPriced { venue }.into())
}

/// **The admission a reconcile CONFIRM needs first, or `Ok(None)`** (owner, 2026-11-10: a held
/// `PositionOnlyExternal` on a polymarket wallet token the engine never traded folded nothing). `row` is the held
/// row the confirm names; when its fills book a symbol the account's engine does not trade, the symbol is planned
/// as the opening MARKET order of the row's size would be ([`plan_submit_symbol`], `commit: false`): the same
/// facts lookup and every symbol refusal an order meets, as a LOOK. Nothing is committed to the gatewayhub (no
/// `SymbolAdmitter::admitted`, so no venue write such as a posted leverage), no price lane is opened and no order
/// exists. `Err` is the operator's sentence; the caller then sends nothing and the row stays held. A row that books
/// no fill, an engine that trades the symbol and an account the snapshot does not list are `Ok(None)`: the core's
/// confirm judges those itself.
pub(crate) fn plan_confirm_admission(
    row: &vike_execution::ReconcileAlertView,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Result<Option<Box<SymbolAdmission>>, HubRefusal> {
    let Some(symbol) = row.fill_symbol else { return Ok(None) };
    let Some(engine) = blocks.iter().find(|b| b.route_key == row.account) else { return Ok(None) };
    if symbol == engine.symbol || engine.trades(&symbol) {
        return Ok(None);
    }
    let order = vike_tradehub_client::wire::OrderRequestWire {
        order_client_id: String::new(),
        venue: engine.venue.word().to_string(),
        symbol: symbol.to_string(),
        side: if row.fill_qty < 0.0 { -1 } else { 1 },
        qty: row.fill_qty.abs(),
        order_type: "market".into(),
        price: None,
        trigger_price: None,
        reduce_only: false,
        account: engine.account.as_ref().and_then(|l| l.text()).map(|l| l.to_string()),
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
    };
    match plan_submit_symbol(&CommandWire::Submit(order), blocks, facts, false) {
        SymbolPlan::Refuse(why) => Err(RefusalTradehubSymbol::ConfirmUnadmittable {
            id: row.id,
            symbol: symbol.to_string(),
            why: why.text,
        }
        .into()),
        SymbolPlan::Place { admit, .. } => Ok(admit),
        SymbolPlan::Pass => Ok(None),
    }
}

/// **The opening order a runtime mount's strategy will send on its own symbol**, as [`plan_submit_symbol`] plans the
/// mount: a buy at the market on the mount's venue, account and symbol, of no quantity (the plan judges no grid for a
/// mount) and no price of its own.
fn mount_entry_order(
    venue: &str,
    account: Option<&str>,
    symbol: &str,
) -> vike_tradehub_client::wire::OrderRequestWire {
    vike_tradehub_client::wire::OrderRequestWire {
        order_client_id: String::new(),
        venue: venue.to_string(),
        symbol: symbol.to_string(),
        side: 1,
        qty: 0.0,
        order_type: "market".into(),
        price: None,
        trigger_price: None,
        reduce_only: false,
        account: account.map(str::to_string),
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
    }
}

/// **The plan for a plain Submit's symbol**, judged from the engine's PUBLISHED block (the same
/// composer of the route key as `account_refusal`). A bracket, an order list and a runtime MOUNT are planned as the
/// opening order each would send ([`mount_entry_order`] for a mount). Any other command, a venue this gate
/// does not own, an engine that did not say what it trades and an address nobody can parse are
/// somebody else's: `Pass`. A mount the law refuses is refused as the MOUNT, on its symbol and account, the law's
/// refusal carried whole as the reason (`RefusalTradehubMountVerb::SymbolUnadmittable`): its strategy placed no order.
pub(crate) fn plan_submit_symbol(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
    commit: bool,
) -> SymbolPlan {
    match (plan_order_symbol(cmd, blocks, facts, commit), cmd) {
        (SymbolPlan::Refuse(why), CommandWire::MountStrategy { venue, account, symbol, .. }) => {
            SymbolPlan::Refuse(
                crate::refusals::RefusalTradehubMountVerb::SymbolUnadmittable {
                    symbol: symbol.clone(),
                    account: vike_tradehub_client::wire::route_key(venue, account.as_deref()),
                    why,
                }
                .into(),
            )
        }
        (plan, _) => plan,
    }
}

/// [`plan_submit_symbol`]'s plan, a mount's refusal in the words of the opening order it is planned as.
fn plan_order_symbol(
    cmd: &CommandWire,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
    commit: bool,
) -> SymbolPlan {
    // A BRACKET is planned as the opening order its ENTRY is: the same price wait for the lane twin's own
    // symbol (mounted on no strategy, so no feed marks it and an entry judged with no mark vacates the
    // exposure caps) and the same refresh of an admitted symbol's facts. Its exits are never planned: they
    // are held by the core and reduce-only, and a covered reduce is never held up for a price.
    let entry;
    let req = match cmd {
        CommandWire::Submit(req) => req,
        CommandWire::Bracket(b) => {
            entry = bracket_entry_order(b);
            &entry
        }
        // An ORDER LIST: EVERY opening leg meets the leg-shaped refusal below, and the plan, which is the symbol's (one
        // account, one symbol), is made once, for the leg that needs a price wait when one does (`planned_order`).
        // Its reducing legs are never held up for a price; a list whose every leg reduces is not planned.
        CommandWire::OrderList(l) => {
            let opening = super::super::order_list::opening_orders(l);
            if let Some(why) = opening.iter().find_map(market_price_refusal) {
                return SymbolPlan::Refuse(why);
            }
            match super::super::order_list::planned_order(l) {
                Some(planned) => {
                    entry = planned;
                    &entry
                }
                None => return SymbolPlan::Pass,
            }
        }
        CommandWire::MountStrategy { venue, account, symbol, .. } => {
            entry = mount_entry_order(venue, account.as_deref(), symbol);
            &entry
        }
        _ => return SymbolPlan::Pass,
    };
    let mount = matches!(cmd, CommandWire::MountStrategy { .. });
    let Some(rule) = rule_of(&req.venue) else { return SymbolPlan::Pass };
    if let Some(why) = market_price_refusal(req) {
        return SymbolPlan::Refuse(why);
    }
    let per_order = matches!(rule, VenueSymbolRule::PerOrder | VenueSymbolRule::PerOrderUnsafe(_));
    // A label this gate cannot parse belongs to `lower_command`'s refusal, as in `account_refusal`.
    let label = match req.account.as_deref() {
        None => AccountLabel::Default,
        Some(text) => match parse_wire_account(text) {
            Ok(label) => label,
            Err(_) => return SymbolPlan::Pass,
        },
    };
    let Some(key) = account_of(&req.venue, label) else { return SymbolPlan::Pass };
    let Some(engine) = blocks.iter().find(|b| b.route_key == key) else { return SymbolPlan::Pass };
    // A mount needs the door only where the core would deny its every order: a `demo`/`live` engine that does not
    // trade its symbol. Anywhere else there is nothing to admit, and an order's own-symbol steps (its first price, its
    // lane, a paper account's demo login and bars) are not a strategy's that places no order yet.
    if mount
        && (engine.trades(&req.symbol)
            || !matches!(engine.tier, Some(AccountTier::Demo | AccountTier::Live)))
    {
        return SymbolPlan::Pass;
    }
    // A paper account priced through its venue's demo login with that login not running, or one no bar series reaches:
    // nothing could ever fill it, so it is said instead of resting silent. A symbol the engine does not trade is the
    // planner's below (a paper account trades only its own).
    let traded =
        if engine.trades(&req.symbol) { req.symbol.as_str() } else { engine.symbol.as_str() };
    if let Some(why) = paper_without_demo_login(facts, engine)
        .or_else(|| paper_without_bars(facts, engine, traded))
    {
        return SymbolPlan::Refuse(why);
    }
    // A lane twin's OWN symbol is not passed untouched: it is mounted on no strategy, so no boot feed
    // prices it, and it goes down the same road as an admitted symbol that is already trading (the door
    // asks its price lane, once, and holds an opening order for the first price).
    let twin_own = is_twin_shaped(key, engine, facts);
    if (engine.symbol.is_empty() && !account_wide(rule))
        || (req.symbol == engine.symbol && !twin_own)
    {
        keep_own_lane(facts, commit, key, engine);
        let wait = match own_first_price(req, blocks, facts, commit, key, engine) {
            Ok(wait) => wait,
            Err(why) => return SymbolPlan::Refuse(why),
        };
        // A mount booked through a rate whose rate has aged is renewed ahead of the order (decision 0183, the
        // mounted-symbol amendment). That and the first price are the only ways this plan is not the untouched pass.
        return match rerate_own_symbol(facts, commit, key, req, blocks, engine) {
            None if wait.is_none() => SymbolPlan::Pass,
            admit => SymbolPlan::Place { symbol: req.symbol.clone(), admit, wait },
        };
    }
    // A per-order venue's own symbol in another case, a declared leg and no symbol at all are not foreign.
    if per_order
        && (req.symbol.is_empty()
            || req.symbol.eq_ignore_ascii_case(&engine.symbol)
            || engine.trades(&req.symbol))
    {
        return SymbolPlan::Pass;
    }
    let venue = req.venue.as_str();
    // What every refusal below says of the engine: what it trades, and the symbol the order named.
    let head = engine_words(key, engine, &req.symbol);
    let refuse = |refusal: RefusalTradehubSymbol| SymbolPlan::Refuse(refusal.into());
    if per_order {
        return per_order_refusal(rule, req, engine, &head).map_or(SymbolPlan::Pass, refuse);
    }
    let spelling = match rule {
        VenueSymbolRule::MountedOnly(reason) => {
            // Compared with the engine's OWN symbol and nothing else: a combo leg in `extra_symbols`
            // is a symbol this adapter would still sign on the mounted instrument.
            return refuse(RefusalTradehubSymbol::MountedOnly {
                engine: head,
                venue: key.venue,
                reason,
            });
        }
        VenueSymbolRule::Admits(spelling) => spelling,
        VenueSymbolRule::PerOrder | VenueSymbolRule::PerOrderUnsafe(_) => return SymbolPlan::Pass,
    };
    // An `Admits` venue's engine already trading a symbol (a declared leg, or an earlier admission)
    // takes the order as written; an admission of ours that has grown stale is refreshed first.
    if engine.trades(&req.symbol) {
        return already_trading(facts, key, req.symbol.clone(), req, engine, commit);
    }
    // One instrument is one user name in any case (decision 0290): the engine's own symbol, or one it trades, typed in
    // another case is THAT symbol on every tier, placed on the engine's spelling with no lookup and no second symbol.
    if let Some(own) = std::iter::once(&engine.symbol)
        .chain(engine.extra_symbols.iter())
        .find(|own| !own.is_empty() && own.eq_ignore_ascii_case(req.symbol.trim()))
    {
        return if *own == engine.symbol && !twin_own {
            keep_own_lane(facts, commit, key, engine);
            match own_first_price(req, blocks, facts, commit, key, engine) {
                Ok(wait) => {
                    let admit = rerate_own_symbol(facts, commit, key, req, blocks, engine);
                    SymbolPlan::Place { symbol: own.clone(), admit, wait }
                }
                Err(why) => SymbolPlan::Refuse(why),
            }
        } else {
            already_trading(facts, key, own.clone(), req, engine, commit)
        };
    }
    // Only a real account takes a foreign symbol: a paper engine is one book (the simulator stamps
    // its own symbol on a fill), and a block that names no tier is never wider than the old gate.
    match engine.tier {
        Some(AccountTier::Demo) => {}
        Some(AccountTier::Live) => {
            // `max_total_exposure` bounds ONE symbol; an account admitted seventeen would carry
            // seventeen times it, with leverage left as the venue holds it. A live account takes a new
            // symbol only with an ACCOUNT-wide ceiling armed.
            if !facts.is_some_and(|source| source.exposure_cap_armed(key)) {
                return refuse(RefusalTradehubSymbol::LiveWithoutAccountCeiling { engine: head });
            }
        }
        // An ACCOUNT-WIDE paper account (polymarket's, mounted on no token) trades every token it is asked for: each is
        // admitted with the facts the datahub states for it (a paper account holds no trade lease:
        // `TradeLeaseRegistry::bind_keyless_facts`) and gets a book of its own (the owner, 2026-11-16: the same for
        // ALL). A paper engine mounted on a token is one book, and a surface with no source admits nothing.
        Some(AccountTier::Paper)
            if account_wide(rule) && engine.symbol.is_empty() && facts.is_some() => {}
        Some(AccountTier::Paper) => {
            return refuse(RefusalTradehubSymbol::PaperOneBook { engine: head });
        }
        None => {
            return refuse(RefusalTradehubSymbol::TierUnknown { engine: head });
        }
    }
    // polymarket: what the operator typed may be a market NAME (`slug:Outcome`, the market's address). Gamma is a
    // venue socket and this node opens none, so the facts source resolves it to the outcome's token id (the
    // gatewayhub reads Gamma over the account's lease) and everything below plans the id, exactly as if the
    // operator had typed it. An id is never looked up: it names itself.
    let typed = if spelling == VenueSymbolSpelling::OutcomeToken
        && !is_outcome_token(req.symbol.trim())
    {
        let Some(source) = facts else {
            return refuse(RefusalTradehubSymbol::NoNameLookup { engine: head });
        };
        match source.resolve(key, req.symbol.trim()) {
            Ok(token) => token,
            Err(why) => return refuse(RefusalTradehubSymbol::NameUnresolved { engine: head, why }),
        }
    } else {
        req.symbol.clone()
    };
    // The user name the venue's kept row answers (decision 0290): no list, no row or two rows is the refusal, in words.
    let rows = facts
        .map_or_else(|| door_kept_rows(venue), |source| source.kept_rows(key.venue))
        .unwrap_or_default();
    let symbol = match vike_catalog::door_user_symbol(venue, &typed, &rows) {
        Ok(symbol) => symbol,
        Err(why) => return refuse(RefusalTradehubSymbol::UserNameRefused { engine: head, why }),
    };
    if symbol == engine.symbol && !twin_own {
        keep_own_lane(facts, commit, key, engine);
        let wait = match own_first_price(req, blocks, facts, commit, key, engine) {
            Ok(wait) => wait,
            Err(why) => return SymbolPlan::Refuse(why),
        };
        let admit = rerate_own_symbol(facts, commit, key, req, blocks, engine);
        return SymbolPlan::Place { symbol, admit, wait };
    }
    if engine.trades(&symbol) {
        return already_trading(facts, key, symbol, req, engine, commit);
    }
    let engine_money = venue_currency_for(venue).engine_money;
    if engine_money == VenueEngineMoney::MountedContract {
        // ibkr: the engine counts money in the currency of its own contract, and nothing converts, EXCEPT for an
        // account that converts a quote currency (decision 0183): then a stock of another currency is looked
        // up, and admitted only with the conversion the facts carry (`quote_refusal` and
        // `stock_conversion_missing` below). Both currencies are the kept rows' (decision 0290's O-10).
        let money = ibkr_engine_money(&rows, &engine.symbol);
        let stock_money = ibkr_engine_money(&rows, &symbol);
        if money.is_none() || money != stock_money {
            // The account's REAL ceiling bit: a demo account with a ceiling armed, mounted on a forex pair or a
            // contract that states no currency, is not told it "needs a ceiling" (it has one; its mount is why).
            let ceiling = facts.is_some_and(|source| source.exposure_cap_armed(key));
            let converting = money.is_some()
                && stock_money.is_some()
                && !ibkr_forex(&rows, &engine.symbol)
                && quote_conversion_refusal(venue, engine.tier, ceiling).is_none();
            if !converting {
                let hint = quote_conversion_refusal(venue, engine.tier, ceiling)
                    .map(|why| format!(" (a stock of another currency needs a conversion: {why})"))
                    .unwrap_or_default();
                return refuse(RefusalTradehubSymbol::StockMoneyDiffers {
                    engine: head,
                    symbol,
                    stock_money: stock_money.unwrap_or("?").to_string(),
                    mounted: engine.symbol.clone(),
                    money: money.unwrap_or("an unknown currency").to_string(),
                    wanted: stock_money.unwrap_or("matching").to_string(),
                    hint,
                });
            }
        }
    }
    // dukascopy and fxcm (`MountedPairQuote`): the engine counts money in the quote of its own pair and nothing
    // converts (decision 0170), so a pair is admitted only when it is quoted in the same money. A name that is not a
    // pair is the gatewayhub table's to refuse by name. EXCEPT for an account that converts (decision 0183: a `demo` account
    // with an account-wide ceiling armed, [`quote_conversion_refusal`]): a pair quoted in another money is then
    // the facts' to judge, and it is admitted only with the currency and the rate they state (checked below, so
    // a gatewayhub that states neither never lets a foreign pair through at par).
    let mut foreign_money: Option<String> = None;
    let pair_venue = engine_money == VenueEngineMoney::MountedPairQuote;
    let quote = pair_money(&rows, venue, &symbol);
    if pair_venue && quote.is_some() {
        // The money the LEDGER counts in. An engine that was told a non-dollar currency (`VenueBlock::ledger_currency`,
        // empty for the dollar group and for an engine nobody told) counts in THAT whatever its mount is quoted in:
        // before decision 0183's mounted-symbol amendment the two were the same by the mount fence (a ledger was
        // told only the money its mount is quoted in), and now a EUR ledger over a USD-quoted mount converts the
        // mount like any pair. Every other engine counts in its mount's money, as it always did.
        // A pair quoted in no known money (`None` here) equals no ledger: it is refused, never converted.
        let quote = quote.and_then(money_word);
        let money = if engine.ledger_currency.is_empty() {
            pair_money(&rows, venue, &engine.symbol).and_then(money_word)
        } else {
            Some(engine.ledger_currency.as_str())
        };
        let converts = facts.is_some_and(|source| {
            quote_conversion_refusal(venue, engine.tier, source.exposure_cap_armed(key)).is_none()
        });
        if money.is_some() && quote.is_some() && money != quote && converts {
            foreign_money = quote.map(str::to_string);
        } else if money.is_none() || money != quote {
            return refuse(RefusalTradehubSymbol::PairMoneyDiffers {
                engine: head,
                symbol,
                quote: quote.unwrap_or("?").to_string(),
                mounted: engine.symbol.clone(),
                money: money.unwrap_or("an unknown currency").to_string(),
                wanted: quote.unwrap_or("the same money").to_string(),
            });
        }
    }
    if vike_venues::spot_pair_lanes_for(venue).lanes == vike_venues::SpotPairLanes::TwoExecLanes {
        // binance and aster: the lane is the kept row's class (decision 0290): a spot row is the spot lane, a
        // perpetual or a dated future the futures lane (`BTCUSDT_261225` carries no `.P`).
        let futures_lane = |name: &str| {
            row_of(&rows, venue, name).map(|row| row.asset_class() != AssetClass::CryptoSpot)
        };
        let Some(engine_perp) = futures_lane(&engine.symbol) else {
            return refuse(RefusalTradehubSymbol::LaneUnknown {
                engine: head,
                mounted: engine.symbol.clone(),
                venue: key.venue,
            });
        };
        let want_perp = futures_lane(&symbol).unwrap_or(engine_perp);
        if engine_perp != want_perp {
            let (lane, other) = if engine_perp { ("perp", "spot") } else { ("spot", "perp") };
            return refuse(RefusalTradehubSymbol::OtherLane {
                engine: head,
                symbol,
                other,
                venue: key.venue,
                lane,
                hint: other_lane_hint(venue, key, engine, want_perp, facts),
            });
        }
    }
    // (A hyperliquid engine of ANY mounted product takes a perpetual, a spot pair or a builder-dex coin as an
    // admitted symbol since decision 0218: the adapter signs each order by the ORDER's symbol on that symbol's
    // own asset id, grid and product, and the engine books the symbol's margin mode from the facts. The engine's
    // BALANCE is still its mount's product's, so a spot pair on a perp-mounted standard account is refused by the
    // venue for want of spot funds, never mis-sized here.)
    if engine.extra_symbols.len() >= MAX_EXTRA_SYMBOLS {
        return refuse(RefusalTradehubSymbol::TooManySymbols {
            engine: head,
            cap: MAX_EXTRA_SYMBOLS,
        });
    }
    let Some(source) = facts else {
        return refuse(RefusalTradehubSymbol::NoFactsSource { engine: head });
    };
    // An opening order needs a price at the end ([`with_price`]); a venue this node cannot price at all
    // refuses it now, BEFORE the lookup spends a venue connection on an order that can never succeed.
    if !req.reduce_only
        && let Err(why) = source.price_source(key.venue)
    {
        return refuse(RefusalTradehubSymbol::NewNoPriceFeed { engine: head, symbol, why });
    }
    let admission = match source.admission(key, &symbol) {
        Ok(admission) => admission,
        Err(why) => {
            return refuse(RefusalTradehubSymbol::FactsRefused {
                engine: head,
                symbol,
                why: why.carried(),
            });
        }
    };
    if admission.route_key != key || admission.symbol != symbol {
        return refuse(RefusalTradehubSymbol::FactsMismatch {
            engine: head,
            answered: admission.symbol,
            answered_key: admission.route_key,
            symbol,
            key,
        });
    }
    if admission.grid.tick_size.is_none() || admission.grid.lot_size.is_none() {
        let missing = match (admission.grid.tick_size, admission.grid.lot_size) {
            (None, None) => "tick size and lot size",
            (None, Some(_)) => "tick size",
            _ => "lot size",
        };
        return refuse(RefusalTradehubSymbol::NoGrid {
            engine: head,
            venue: key.venue,
            missing,
            symbol,
        });
    }
    // A venue that counts money in two ways while an engine counts in one (deribit, the module doc): its row says so.
    if money_model_fence_for(key.venue).fence == MoneyModelFence::MountedFuture
        && let Some(why) = money_model_refusal(&rows, engine, &admission, &head)
    {
        return refuse(why);
    }
    // Every venue: an inverse engine holds one settle coin (decision 0258), read off both kept rows.
    if let Some(why) = settle_coin_refusal(&rows, venue, engine, &admission, &head) {
        return refuse(why);
    }
    // Every venue: one engine, one contract kind (deribit's own words above fire first for its engines).
    if let Some(why) = contract_kind_refusal(engine, &admission, &head) {
        return refuse(why);
    }
    // A symbol quoted in a currency other than the account's needs a rate and an account that converts.
    if let Some(why) = quote_refusal(engine, &admission, source, key, &head) {
        return refuse(why);
    }
    // ibkr: a stock of a currency other than the engine's money was let past the lookup only because the
    // account converts, and is admitted only with the conversion in the facts. The facts of a gatewayhub that
    // does not convert (an older one, or a lease that asked the old way) carry none, and would put the stock
    // in the ledger at par.
    if engine_money == VenueEngineMoney::MountedContract
        && let Some(why) = stock_conversion_missing(&rows, engine, &admission, &head)
    {
        return refuse(why);
    }
    // A pair the door read as quoted in another money than the engine's (dukascopy, above) is admitted only
    // when the facts state THAT currency: an answer with none is a gatewayhub that did not convert, and the
    // pair would be booked at par.
    if let Some(expected) = &foreign_money
        && admission.quote_currency.as_ref().map(vike_model::Asset::word) != Some(expected.as_str())
    {
        return refuse(RefusalTradehubSymbol::FactsCurrencyDiffers {
            engine: head,
            symbol,
            expected: expected.clone(),
            stated: admission
                .quote_currency
                .as_ref()
                .map_or("no currency", vike_model::Asset::word)
                .to_string(),
        });
    }
    // A pair in the MOUNT's own money for which the facts nonetheless state a currency (the review's F-1). An
    // anchored engine has mount money == account money, and the facts state a currency only for a pair quoted in
    // something other than the account's, so a stated currency here means this engine is NOT anchored (the mount's
    // money is not the account's): the engine would refuse the admission (`account-currency-unset`) and deny the order,
    // but only AFTER the node had committed the symbol (`TradeLeaseRegistry::admitted` makes its price pump permanent and
    // a place of the venue's lane is held until a restart). Refused here, before any of that.
    if pair_venue
        && quote.is_some()
        && foreign_money.is_none()
        && let Some(currency) = admission.quote_currency.as_ref().map(vike_model::Asset::word)
    {
        return refuse(RefusalTradehubSymbol::LedgerNotAnchored {
            engine: head,
            symbol,
            currency: currency.to_string(),
            mounted: engine.symbol.clone(),
        });
    }
    // The slot is spent only by an order worth admitting for. An admission lasts until the operator gives the
    // symbol back (`unadmit-symbol`, decision 0205; the engine caps a venue account at `MAX_EXTRA_SYMBOLS`), so a
    // reduce-only order (it can only fail: the engine holds nothing in a symbol it was never
    // told about) and an order the venue's own grid would reject must not be able to burn one.
    if req.reduce_only {
        return refuse(RefusalTradehubSymbol::ReduceOnlyNewSymbol { engine: head });
    }
    // The floor is the venue's, in the venue's currency, so the order is valued at the venue's own unit (the
    // facts' value, before any rate): an ig epic of 10,000 or an inverse contract of one dollar is the money the
    // gate judges, not `qty · price`. A mount carries no quantity: its strategy's orders meet the grid in the
    // engine's own gate.
    let unit = admission.contract_value.unwrap_or_default();
    if !mount && let Some(short) = grid_refusal(req, &admission.grid, unit) {
        return refuse(match short {
            GridShort::Terms(terms) => {
                let why = terms.to_string();
                return SymbolPlan::Refuse(
                    crate::refusals::RefusalTradehubCommand::SubmitTerms { why }.into(),
                );
            }
            GridShort::MinQty { typed, min } => {
                RefusalTradehubSymbol::NewBelowMinQty { engine: head, typed, min }
            }
            GridShort::Lot { typed, lot } => {
                RefusalTradehubSymbol::NewBelowOneLot { engine: head, typed, lot }
            }
            GridShort::MinNotional { notional, min } => {
                RefusalTradehubSymbol::NewBelowMinNotional { engine: head, notional, min }
            }
        });
    }
    let named = symbol.clone();
    with_price(req, facts, key, symbol, Some(Box::new(admission)), commit).unwrap_or_else(|why| {
        refuse(RefusalTradehubSymbol::NewNoPriceFeed { engine: head, symbol: named, why })
    })
}

/// Why a per-order venue's engine cannot take `req`, a symbol it was not started on, or `None`: its
/// adapter reads the order's symbol, but the engine is still ONE book on the mounted symbol's grid. `head` is
/// [`engine_words`]'s.
fn per_order_refusal(
    rule: VenueSymbolRule,
    req: &vike_tradehub_client::wire::OrderRequestWire,
    engine: &VenueBlock,
    head: &str,
) -> Option<RefusalTradehubSymbol> {
    // The paper client stamps its own symbol on every fill and runs one single-symbol book.
    if engine.tier == Some(AccountTier::Paper) {
        return Some(RefusalTradehubSymbol::PaperOneBook { engine: head.to_string() });
    }
    if let VenueSymbolRule::PerOrderUnsafe(reason) = rule {
        return Some(RefusalTradehubSymbol::PerOrderUnsafe {
            engine: head.to_string(),
            venue: engine.route_key.venue,
            reason,
        });
    }
    // No per-venue price watcher exists for these venues: a priceless opening order is judged at
    // notional 0 and passes every ceiling, margin check and collar. (Reduce-only closes what exists.)
    (!req.reduce_only && req.limit_price().is_none()).then(|| {
        RefusalTradehubSymbol::PerOrderUnpriced {
            engine: head.to_string(),
            venue: engine.route_key.venue,
        }
    })
}

/// The refusal for an opening order whose symbol would have to be admitted (and its leverage committed to the
/// exchange) while the engine's trading state is not `Active` ([`accept_command`]'s gate, review r2 item 9), or `None`
/// for an `Active` engine and one with no published block. A close goes without the admission: its caller's to ask.
pub(crate) fn admission_refusal_while_not_active(
    admission: &SymbolAdmission,
    blocks: &[VenueBlock],
) -> Option<HubRefusal> {
    let (route_key, symbol) = (admission.route_key, &admission.symbol);
    let state = blocks
        .iter()
        .find(|b| b.route_key == route_key)
        .map(|b| b.trading_state)
        .filter(|state| *state != vike_model::TradingState::Active)?;
    let state = match state {
        vike_model::TradingState::Halted => "this node is HALTED (the kill switch is on)",
        _ => "this node is REDUCING (only position-reducing orders are allowed)",
    };
    Some(
        RefusalTradehubSymbol::AdmissionWhileNotActive { state, symbol: symbol.clone(), route_key }
            .into(),
    )
}
