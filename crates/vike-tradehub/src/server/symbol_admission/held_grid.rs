//! The grid this node already holds: an opening order refused or rounded on it, and the door taking an order for a CLOSE.

use super::*;
use vike_model::orders::client_id::OrderSessionsRead;

#[cfg(doc)]
use super::plan::plan_submit_symbol;

/// Why the venue's own grid would reject the order, judged from the facts the door looked up: a
/// quantity under the minimum or under one lot, or a priced order under the minimum notional. A
/// market order has no price to size, so it is judged on quantity alone.
///
/// ⚠ **On what the gate would SEND, with the gate's own functions** (`RiskGate::check_inner`: first a price, trigger
/// or size that is no finite number refused by `vike_model::non_finite_refusal`, then `vike_risk::sent_terms`, the
/// size on the symbol's lot half to even, a limit's price onto its tick, a buy down and a sell up, and a trigger by
/// `vike_risk::trigger_on_grid`, then `below-min-qty`, `non-positive-size` and `below-min-notional` at
/// `vike_risk::judged_limit`, a discretionary limit's worst, else the trigger), so the door
/// refuses only what the gate would deny: 6 on a lot of 10 goes out as 10 ([`rounding_note`] says so), and 1 rounds to
/// nothing and is refused. The comparisons are the gate's too, in an f64: the size's with no tolerance, so a grid
/// multiple one ULP under a minimum size (`crates/vike-bridge-core/src/format.rs`'s `grid_multiple_image`) is denied by
/// both, and the money floor's in the floor form of `vike_model::cap_on_step` (decision 0346), so a notional its own
/// float product left dust under the minimum (0.29 at 100 is `28.999999999999996`) meets it at both. The notional
/// is the gate's function, `ContractValue::order_notional` of `unit` (the venue's, in the floor's currency):
/// `qty · |price|` bit for bit at the default unit. Its two callers word what fell short (`RefusalTradehubSymbol`).
/// A kind no word of ours names is judged as a priced order: the lowering refuses its word.
pub(super) fn grid_refusal(
    req: &vike_tradehub_client::wire::OrderRequestWire,
    grid: &vike_model::SymbolGrid,
    unit: vike_model::ContractValue,
) -> Option<GridShort> {
    if let Some(terms) = vike_model::non_finite_refusal(req.price, req.trigger_price, Some(req.qty))
    {
        return Some(GridShort::Terms(terms));
    }
    let kind =
        vike_model::OrderType::parse(&req.order_type).unwrap_or(vike_model::OrderType::Limit);
    let typed = req.qty.abs();
    let (price, trigger, qty) = vike_risk::sent_terms(
        &kind,
        req.side,
        (req.price, req.trigger_price),
        typed,
        (grid.tick_size, grid.lot_size),
    );
    if let Some(min) = grid.min_qty
        && qty < min
    {
        return Some(GridShort::MinQty { typed, min });
    }
    if let Some(lot) = grid.lot_size
        && qty <= 0.0
    {
        return Some(GridShort::Lot { typed, lot });
    }
    let discretion = req.attributes.and_then(|a| a.discretionary_amount);
    let price = vike_risk::judged_limit(&kind, req.side, price, discretion).or(trigger)?;
    let min = grid.min_notional?;
    let notional = unit.order_notional(qty, price);
    let lot_worth = grid.lot_size.map_or(0.0, |lot| unit.order_notional(lot, price));
    (min > vike_model::cap_on_step(notional, notional, lot_worth))
        .then_some(GridShort::MinNotional { notional, min })
}

/// What [`grid_refusal`] found short of the venue's grid: a price, trigger or size that is no finite number (the
/// gate's first refusal), the quantity typed under the minimum or under one lot, or the order's value under the
/// minimum notional.
pub(super) enum GridShort {
    Terms(vike_model::RefusalOrderTerms),
    MinQty { typed: f64, min: f64 },
    Lot { typed: f64, lot: f64 },
    MinNotional { notional: f64, min: f64 },
}

/// The terms a `Modify` would leave the order it names at (`orders`: the door's named open order). The published
/// order carries no reduce-only flag, so `reduce_only` here says what the position does: an order on the side that
/// closes the net position counts as one, and a close is never blocked by a minimum. `None`: no such open order (the
/// id looked up in `sessions`, `super::super::refusal::open_order_named`).
fn modified_order(
    order_client_id: &str,
    new_qty: Option<f64>,
    (new_price, new_trigger_price): (Option<f64>, Option<f64>),
    orders: &[vike_execution::OrderView],
    sessions: &dyn OrderSessionsRead,
    blocks: &[VenueBlock],
) -> Option<vike_tradehub_client::wire::OrderRequestWire> {
    let order = super::super::refusal::open_order_named(orders, sessions, order_client_id)?;
    let label = order.account.unwrap_or_default();
    let position = super::super::refusal::order_account(order)
        .map_or(0.0, |key| super::super::refusal::net_position(blocks, key, &order.symbol));
    let (limit, trigger) =
        vike_model::modified_prices(&order.order_type, new_price, new_trigger_price);
    Some(vike_tradehub_client::wire::OrderRequestWire {
        order_client_id: order_client_id.to_string(),
        venue: order.venue.to_string(),
        symbol: order.symbol.as_str().to_owned(),
        side: order.side,
        qty: new_qty.unwrap_or(order.qty),
        // its kind, so the door's grid judges its trigger as the gate does (`vike_risk::sent_terms`): as its word, which
        // `grid_refusal` reads back, because the wire order carries the kind so
        order_type: order.order_type.as_str().to_owned(),
        price: limit.or(order.price),
        trigger_price: trigger.or(order.trigger_price),
        reduce_only: vike_model::is_reducing_direction(order.side, position),
        account: label.text().map(str::to_string),
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        // a discretionary limit's, which the gate judges a modify at as it does a submit (`vike_risk::judged_limit`)
        attributes: order.attributes,
        trail_percent: None,
        adjust: None,
    })
}

/// The order a Submit, a Bracket's entry or a Modify comes to, the route key of its engine and the grid held for its
/// symbol (`symbol`: the canonical spelling, when the plan moved it). `None`: another verb, or no grid held.
fn order_on_held_grid(
    cmd: &CommandWire,
    symbol: Option<&str>,
    orders: &[vike_execution::OrderView],
    sessions: &dyn OrderSessionsRead,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Option<(vike_tradehub_client::wire::OrderRequestWire, AccountRef, vike_model::SymbolGrid)> {
    let req = match cmd {
        CommandWire::Submit(req) => req.clone(),
        CommandWire::Bracket(b) => bracket_entry_order(b),
        CommandWire::Modify { order_client_id, new_qty, new_price, new_trigger_price } => {
            modified_order(
                order_client_id,
                *new_qty,
                (*new_price, *new_trigger_price),
                orders,
                sessions,
                blocks,
            )?
        }
        _ => return None,
    };
    let label = match req.account.as_deref() {
        None => AccountLabel::Default,
        Some(text) => parse_wire_account(text).ok()?,
    };
    let key = account_of(&req.venue, label)?;
    let grid = facts?.held_grid(key, symbol.unwrap_or(&req.symbol))?;
    Some((req, key, grid))
}

/// The signed net position the published blocks hold in the symbol `req` names, whatever spelling it was typed in, and
/// the lot its row carries (`refusal::position_lot`): the door reads this ahead of the symbol plan as well as after it.
/// A blank symbol, or the engine's own in another case, is the engine's spelling; any other is the venue's canonical
/// one (a name only the facts source resolves stays as typed and reads flat).
fn position_named_by(
    req: &vike_tradehub_client::wire::OrderRequestWire,
    blocks: &[VenueBlock],
) -> (f64, Option<f64>) {
    let label = match req.account.as_deref() {
        None => AccountLabel::Default,
        Some(text) => match parse_wire_account(text) {
            Ok(label) => label,
            Err(_) => return (0.0, None),
        },
    };
    // A venue no build knows runs no engine here: nothing is held under it.
    let Some(key) = account_of(&req.venue, label) else { return (0.0, None) };
    let typed = req.symbol.trim();
    let symbol = blocks
        .iter()
        .rfind(|b| b.route_key == key)
        .filter(|b| typed.is_empty() || typed.eq_ignore_ascii_case(&b.symbol))
        .map(|b| b.symbol.clone())
        .or_else(|| {
            let rows = door_kept_rows(&req.venue).unwrap_or_default();
            vike_catalog::door_user_symbol(&req.venue, typed, &rows).ok()
        })
        .unwrap_or_else(|| typed.to_string());
    (
        super::super::refusal::net_position(blocks, key, &symbol),
        super::super::refusal::position_lot(blocks, key, &symbol),
    )
}

/// **Whether the door takes `req` for a CLOSE**: no ceiling sizes it, no minimum refuses it and no price wait holds it,
/// because a check here must never stop a real close. The published position says so, with the flag or without it, by
/// the core's own reading (`vike_model::is_covered_reduce`: the order opposes the position and the position covers
/// ALL of it, so an order past the position is an open, whole, as the gate judges it), the position and the size read
/// on the lot the position's row carries ([`order_closes_on_lot`]), as the gate reads a reduce.
///
/// **The flag alone says it only where the venue enforces it** (`vike_model::Venue::clips_reduce_only`, the
/// question the engine's `cover_position_size` asks): such a venue cannot open with it, and the snapshot may be a fill
/// behind, so a stale one must not size a real close. Everywhere else (ibkr, alpaca, a netting oanda: "never reads the
/// flag") a flagged order goes out plain and can open, 1,000 on a flat book or whatever it holds past a small position,
/// so the position alone decides there: a close over the ceiling goes when the position shows it, and a fill the
/// snapshot has not caught can have a real close sized until it has, one retry.
///
/// ONE rule with the core's drain while an account's first reconcile pass is owed: `vike_model::order_closes_position`.
pub(crate) fn order_closes(
    req: &vike_tradehub_client::wire::OrderRequestWire,
    blocks: &[VenueBlock],
) -> bool {
    order_closes_on_lot(req, blocks, None)
}

/// [`order_closes`] with the published position and the typed size read on `lot`, the lot of the grid this node holds
/// for the symbol, as the gate reads a reduce (`vike_model::reduce_on_lot`): a typed close of the whole position is a
/// close although the position still carries a fill's float dust (a book restored from before the owner's ruling of
/// 2026-12-22), so no minimum refuses it. `None`: the lot the position's row carries (`PositionView::lot`, the one
/// the client's preview reads off the frame), else both as they stand.
fn order_closes_on_lot(
    req: &vike_tradehub_client::wire::OrderRequestWire,
    blocks: &[VenueBlock],
    lot: Option<f64>,
) -> bool {
    let enforced =
        vike_model::Venue::from_word(&req.venue).is_some_and(vike_model::Venue::clips_reduce_only);
    let (position, row_lot) = position_named_by(req, blocks);
    let (position, qty) = vike_model::reduce_on_lot(req.side, position, req.qty, lot.or(row_lot));
    vike_model::order_closes_position(req.side, position, qty, req.reduce_only, enforced)
}

/// **Whether the door takes an ORDER LIST for a CLOSE** (D4 of 2026-11-24): every leg reduce-only and each covered by
/// the position, as [`order_closes`] reads a plain order (an exit OCO on a covered long: a take-profit and a stop, each
/// the whole position). Such a list is never sized, so no ceiling blocks the exit. A leg past the position, or one that
/// is not reduce-only, makes the list an open, sized leg by leg. The law is `vike_risk::closing_only::list_closes`; this
/// gathers each leg's published position for it, the two read on the lot the row carries
/// (`vike_model::reduce_on_lot`). The client's twin is `vike_client::addressed`'s `closes`, held to this
/// by `crates/vike-tradehub/src/server/tests/client_door.rs`.
pub(crate) fn order_list_closes(
    l: &vike_tradehub_client::wire::OrderListWire,
    blocks: &[VenueBlock],
) -> bool {
    let legs: Vec<(vike_risk::OrderShape, f64)> = l
        .legs
        .iter()
        .enumerate()
        .map(|(i, leg)| {
            let (position, lot) =
                position_named_by(&super::super::order_list::plain_order(l, i), blocks);
            let (position, qty) = vike_model::reduce_on_lot(leg.side, position, leg.qty, lot);
            let shape =
                vike_risk::OrderShape::Order { side: leg.side, qty, reduce_only: leg.reduce_only };
            (shape, position)
        })
        .collect();
    vike_risk::closing_only::list_closes(&legs)
}

/// **Whether a `Modify` to `new_qty` leaves the OPEN order `order_client_id` closing the position** (`orders`: the door's named
/// order): it opposes the position, which covers the new size, both read on the lot the row carries
/// (`vike_model::reduce_on_lot`). The published order carries no flag, so the position is all there is to say it, on
/// any venue: a plain order raised past the position is an open.
pub(crate) fn modify_closes(
    order_client_id: &str,
    new_qty: f64,
    orders: &[vike_execution::OrderView],
    sessions: &dyn OrderSessionsRead,
    blocks: &[VenueBlock],
) -> bool {
    modified_order(order_client_id, Some(new_qty), (None, None), orders, sessions, blocks)
        .is_some_and(|req| {
            let (position, lot) = position_named_by(&req, blocks);
            let (position, qty) = vike_model::reduce_on_lot(req.side, position, req.qty, lot);
            vike_model::is_covered_reduce(req.side, position, qty)
        })
}

/// **Why the venue's grid refuses this opening order, judged from the grid this node already holds**
/// ([`SymbolAdmitter::held_grid`]; none held, nothing is refused). The door and the Preview call it, so an order the
/// engine's gate would only deny after the answer (`non-positive-size`, `below-min-qty`) is refused by name first.
///
/// Only an operator's order comes here: a strategy's order goes from its mount to the engine's gate and never
/// through the control door.
///
/// ⚠ **A close is never blocked by a minimum** ([`order_closes`], as the gate's floors read `covered_reduce`):
/// [`grid_refusal`] knows no close (the new-symbol plan refuses one before it asks), and flatten and market exit are
/// other verbs.
pub(crate) fn held_grid_refusal(
    cmd: &CommandWire,
    symbol: Option<&str>,
    orders: &[vike_execution::OrderView],
    sessions: &dyn OrderSessionsRead,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Option<HubRefusal> {
    // An ORDER LIST: every opening leg is judged on the grid as the plain order it is, the first refused one named.
    if let CommandWire::OrderList(l) = cmd {
        return super::super::order_list::opening_orders(l).into_iter().find_map(|leg| {
            held_grid_refusal(&CommandWire::Submit(leg), symbol, orders, sessions, blocks, facts)
        });
    }
    let (req, key, mut grid) = order_on_held_grid(cmd, symbol, orders, sessions, blocks, facts)?;
    if order_closes_on_lot(&req, blocks, grid.lot_size) {
        return None;
    }
    let name = symbol.unwrap_or(&req.symbol);
    // The block publishes the EFFECTIVE value (the rate folded in), not the venue's unit the floor is stated in,
    // so only a plain linear contract is judged here: on any other (inverse, a multiplier, booked through a rate)
    // the money floor stays with the engine, which values it.
    if blocks
        .iter()
        .find(|b| b.route_key == key)
        .is_none_or(|b| b.contract_value_of(name) != vike_model::ContractValue::default())
    {
        grid.min_notional = None;
    }
    let is_modify = matches!(cmd, CommandWire::Modify { .. });
    let verb = if is_modify { "modify" } else { "submit" };
    let refusal = match grid_refusal(&req, &grid, vike_model::ContractValue::default())? {
        // the door's own words for an order's terms (`submit_terms_refusal`'s), on the gate's refusal, in its verb's
        GridShort::Terms(terms) => {
            use crate::refusals::RefusalTradehubCommand as C;
            let why = terms.to_string();
            let terms = if is_modify { C::ModifyTerms { why } } else { C::SubmitTerms { why } };
            return Some(terms.into());
        }
        GridShort::MinQty { typed, min } => {
            RefusalTradehubSymbol::BelowMinQty { verb, name: name.to_string(), typed, min }
        }
        GridShort::Lot { typed, lot } => {
            RefusalTradehubSymbol::BelowOneLot { verb, name: name.to_string(), typed, lot }
        }
        GridShort::MinNotional { notional, min } => {
            RefusalTradehubSymbol::BelowMinNotional { verb, name: name.to_string(), notional, min }
        }
    };
    Some(refusal.into())
}

/// **What the order will actually carry, when the venue's step moves it.** The engine's gate puts a quantity on
/// the lot by `vike_model::sent_on_grid` (half to even, the grid multiple the wire owes), and that stays: this says
/// so to whoever sends it, from the grid this node holds, at the door's answer and the Preview's, with the size
/// [`grid_refusal`] judges. Never a refusal.
pub(crate) fn rounding_note(
    cmd: &CommandWire,
    symbol: Option<&str>,
    orders: &[vike_execution::OrderView],
    sessions: &dyn OrderSessionsRead,
    blocks: &[VenueBlock],
    facts: Option<&dyn SymbolAdmitter>,
) -> Option<String> {
    // An ORDER LIST: what each opening leg will carry, in one note.
    if let CommandWire::OrderList(l) = cmd {
        let notes: Vec<String> = super::super::order_list::opening_orders(l)
            .into_iter()
            .filter_map(|leg| {
                rounding_note(&CommandWire::Submit(leg), symbol, orders, sessions, blocks, facts)
            })
            .collect();
        return (!notes.is_empty()).then(|| notes.join("; "));
    }
    let (req, _, grid) = order_on_held_grid(cmd, symbol, orders, sessions, blocks, facts)?;
    let step = grid.lot_size.filter(|step| *step > 0.0)?;
    let (_, sent) = vike_model::sent_on_grid(
        req.side,
        req.limit_price(),
        req.qty,
        grid.tick_size,
        grid.lot_size,
    );
    // On the step by the one law (`vike_model::on_step`): `3 · 0.1` is not `0.3` in an f64, and that order is on the grid
    // (the gate's move is noise).
    if vike_model::on_step(req.qty, step).is_some() {
        return None;
    }
    let places = step.to_string().split('.').nth(1).map_or(0, str::len);
    Some(if sent > 0.0 {
        format!("qty {} goes out as {sent:.places$}, the venue's step is {step}", req.qty)
    } else {
        // Only a close gets here (an opening one was refused): the engine denies it.
        format!(
            "qty {} rounds to nothing on the venue's step {step}: the engine will deny it",
            req.qty
        )
    })
}

/// The plain OPENING order a bracket's entry is (a limit at its price, a market without one), for
/// [`plan_submit_symbol`] only. It is never sent: the bracket lowers to its own `OrderIntent::Bracket`.
pub(super) fn bracket_entry_order(
    b: &vike_tradehub_client::wire::OrderBracketWire,
) -> vike_tradehub_client::wire::OrderRequestWire {
    vike_tradehub_client::wire::OrderRequestWire {
        order_client_id: String::new(),
        venue: b.venue.clone(),
        symbol: b.symbol.clone(),
        side: b.side,
        qty: b.qty,
        order_type: if b.entry_price.is_some() { "limit" } else { "market" }.to_string(),
        price: b.entry_price,
        trigger_price: None,
        reduce_only: false,
        account: b.account.clone(),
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
