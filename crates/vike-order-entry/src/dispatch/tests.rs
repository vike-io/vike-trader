use super::*;
use crate::trade_window::{TradeWindowOrigin, TradeWindowTicketExits, TradeWindowTicketKind};
use vike_order_sessions::test_support::{key, table};
use vike_tradehub_client::order_checks;

/// A snapshot whose PRIMARY market is `(venue, symbol)` and whose multiplier grid is empty
/// (every symbol resolves to `multiplier_default`). It publishes NO engine block, so no address is
/// tradable on it: the shape of an observer's pre-first-frame placeholder.
fn snapshot(venue: &str, symbol: &str) -> CoreSnapshot {
    CoreSnapshot::empty(venue, symbol, table())
}

/// The binance/BTCUSDT primary, with the one engine block a node publishes for it (the default
/// account, trading `BTCUSDT`).
fn binance_snapshot() -> CoreSnapshot {
    let mut s = snapshot("binance", "BTCUSDT");
    s.portfolio.venues = vec![block("binance", None)];
    s
}

/// The binance/BTCUSDT.P primary: one default engine mounted on the PERP lane, the only binance
/// engine whose lane holds a bracket's stop-loss (`vike_catalog::engine_lane_holds_stop`). Every
/// test here that needs an ADMITTED bracket on binance runs on it; [`binance_snapshot`]'s spot engine is
/// the shipped daemon's shape, where a bracket is refused (I-1 of the final review, slice B).
fn perp_snapshot() -> CoreSnapshot {
    let mut s = snapshot("binance", "BTCUSDT.P");
    s.portfolio.venues =
        vec![vike_execution::VenueBlock { symbol: "BTCUSDT.P".into(), ..block("binance", None) }];
    s
}

/// The default account's address on [`perp_snapshot`]'s perp market.
fn btc_perp() -> TradeWindowAddress {
    TradeWindowAddress { symbol: "BTCUSDT.P".into(), ..btc() }
}

fn capped(max_notional: f64) -> OrderLimits {
    OrderLimits { max_notional, ..OrderLimits::default() }
}

/// The snapshot's PRIMARY address: its venue and symbol on the default account, where the old
/// ticket sent every order.
fn primary(s: &CoreSnapshot) -> TradeWindowAddress {
    let venue = s.venue.map_or_else(String::new, |v| v.word().to_owned());
    TradeWindowAddress { venue, account: None, symbol: s.symbol.as_str().to_owned() }
}

fn btc() -> TradeWindowAddress {
    TradeWindowAddress { venue: "binance".into(), account: None, symbol: "BTCUSDT".into() }
}

fn sub_account(symbol: &str) -> TradeWindowAddress {
    TradeWindowAddress {
        venue: "binance".into(),
        account: AccountLabel::parse("SUB").ok(),
        symbol: symbol.into(),
    }
}

/// A ticket buy with the fields the rewritten pre-window tests vary.
fn ticket(
    order_type: TradeWindowTicketKind,
    quantity: f64,
    price: Option<f64>,
    exits: Option<TradeWindowTicketExits>,
) -> TradeWindowAction {
    TradeWindowAction::Place {
        side: 1,
        order_type,
        price,
        quantity,
        reduce_only: false,
        post_only: false,
        exits,
        origin: TradeWindowOrigin::Ticket,
    }
}

/// A buy of 2 @ 150 (notional 300), as the roster test has always driven, with the three fields
/// the refusal tests vary. A helper because struct-update syntax is not available on an enum
/// variant (E0436).
fn place_with(
    origin: TradeWindowOrigin,
    order_type: TradeWindowTicketKind,
    reduce_only: bool,
    exits: Option<TradeWindowTicketExits>,
) -> TradeWindowAction {
    TradeWindowAction::Place {
        side: 1,
        order_type,
        price: Some(150.0),
        quantity: 2.0,
        reduce_only,
        post_only: false,
        exits,
        origin,
    }
}

/// A limit buy of 2 @ 150 (notional 300).
fn place(origin: TradeWindowOrigin, exits: Option<TradeWindowTicketExits>) -> TradeWindowAction {
    place_with(origin, TradeWindowTicketKind::Limit, false, exits)
}

/// One engine's block on binance, as a node that publishes mode and symbols names it.
fn block(route_key: &str, account: Option<AccountLabel>) -> vike_execution::VenueBlock {
    vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        account,
        route_key: vike_execution::testing::account_key(route_key),
        symbol: "BTCUSDT".into(),
        tier: Some(vike_model::AccountTier::Live),
        admits_symbols: true,
        ..Default::default()
    }
}

/// The same block as an OLDER node publishes it: no `tier` and no symbol.
fn older(route_key: &str, account: Option<AccountLabel>) -> vike_execution::VenueBlock {
    vike_execution::VenueBlock { symbol: String::new(), tier: None, ..block(route_key, account) }
}

/// A snapshot with a `binance#SUB` block that trades `symbols`, AFTER the primary default
/// binance block: `vike_core::snapshot::build` always publishes the primary engine first.
fn with_sub_account(symbols: &[&str]) -> CoreSnapshot {
    let mut s = binance_snapshot();
    s.portfolio.venues.push(vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        account: AccountLabel::parse("SUB").ok(),
        route_key: vike_execution::testing::account_key("binance#SUB"),
        symbol: symbols.first().map(|s| s.to_string()).unwrap_or_default(),
        extra_symbols: symbols.iter().skip(1).map(|s| s.to_string()).collect(),
        tier: Some(vike_model::AccountTier::Live),
        admits_symbols: true,
        ..Default::default()
    });
    s
}

/// The text of an order row's id, through the test table its key is in.
fn id_of(o: &vike_execution::OrderView) -> String {
    vike_order_sessions::test_support::name(o.order_client_id).as_str().to_owned()
}

fn order_view(
    order_client_id: &str,
    account: Option<AccountLabel>,
    side: i32,
) -> vike_execution::OrderView {
    vike_execution::OrderView {
        data_delay: None,
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance.into(),
        account,
        symbol: "BTCUSDT".into(),
        side,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(99.0),
        trigger_price: None,
        status: vike_model::OrderStatus::Accepted,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    }
}

/// A one-way (`BOTH`) position of `size` on `(venue, symbol)`.
fn position_view(venue: &str, symbol: &str, size: f64) -> vike_execution::PositionView {
    vike_execution::PositionView {
        average_price: 150.0,
        leverage: 1.0,
        ..vike_execution::testing::position_view(venue, symbol, size)
    }
}

/// THE OUTPUT INVARIANT, asserted by every test below: no `Submit`/`Bracket` command in a plan
/// may breach `limits`. This is what makes a FUTURE unvalidated path fail rather than pass —
/// it inspects the plan's commands, not the code that produced them.
fn assert_plan_respects_limits(
    plan: &OrderEntryDispatchPlan,
    limits: &OrderLimits,
    s: &CoreSnapshot,
) {
    for command in &plan.commands {
        match command {
            Command::Order(OrderIntent::Submit(req)) => {
                let m = contract_value_at(s, req.venue.word(), req.account.as_ref(), &req.symbol);
                assert_eq!(
                    order_checks::validate_with_value(req, limits, m),
                    Ok(()),
                    "an emitted Submit breaches the local cap: {req:?}"
                );
            }
            Command::Order(OrderIntent::SubmitBatch(reqs)) => {
                for req in reqs {
                    let m =
                        contract_value_at(s, req.venue.word(), req.account.as_ref(), &req.symbol);
                    assert_eq!(
                        order_checks::validate_with_value(req, limits, m),
                        Ok(()),
                        "an emitted SubmitBatch leg breaches the local cap: {req:?}"
                    );
                }
            }
            Command::Order(OrderIntent::Bracket(spec)) => {
                let m =
                    contract_value_at(s, spec.venue.word(), spec.account.as_ref(), &spec.symbol);
                for leg in vike_model::build_bracket(spec, key("e"), key("s"), key("t")).iter() {
                    assert_eq!(
                        order_checks::validate_with_value(leg, limits, m),
                        Ok(()),
                        "an emitted Bracket leg breaches the local cap: {leg:?}"
                    );
                }
            }
            _ => {}
        }
    }
}

fn submit_count(plan: &OrderEntryDispatchPlan) -> usize {
    plan.commands
        .iter()
        .filter(|c| {
            matches!(
                c,
                Command::Order(
                    OrderIntent::Submit(_) | OrderIntent::SubmitBatch(_) | OrderIntent::Bracket(_)
                )
            )
        })
        .count()
}

/// The order client ids a plan cancels, in order.
fn cancelled(plan: &OrderEntryDispatchPlan) -> Vec<String> {
    plan.commands
        .iter()
        .filter_map(|c| match c {
            Command::Order(OrderIntent::Cancel(order_client_id)) => {
                Some(table().render(*order_client_id).as_str().to_owned())
            }
            _ => None,
        })
        .collect()
}

/// Build a one-intent [`OrderEntryDispatchInputs`] that drives EXACTLY `source`, with an order whose
/// notional is 300 (`quantity 2 × price 150`) — over the 100 cap the roster test uses, under the
/// permissive default.
///
/// NO WILDCARD ARM: a new [`OrderEntryDispatchSource`] variant fails to compile right here until it is
/// given an input shape, which is what stops a future submit path from being added without
/// being driven by the gate.
fn one_intent_for(source: OrderEntryDispatchSource) -> OrderEntryDispatchInputs {
    let mut i = OrderEntryDispatchInputs::default();
    match source {
        OrderEntryDispatchSource::Trade => {
            i.trade_actions.push((btc(), place(TradeWindowOrigin::Ticket, None)))
        }
        OrderEntryDispatchSource::TradeBracket => i.trade_actions.push((
            btc(),
            place(
                TradeWindowOrigin::Ticket,
                Some(TradeWindowTicketExits { take_profit: 150.0, stop_loss: 140.0 }),
            ),
        )),
        OrderEntryDispatchSource::Dom => {
            i.trade_actions.push((btc(), place(TradeWindowOrigin::Ladder, None)))
        }
        // A market exit has no price, so notional is not the lever here — `max_qty` is.
        OrderEntryDispatchSource::DomExit => {
            i.trade_actions.push((btc(), TradeWindowAction::ClosePosition))
        }
        OrderEntryDispatchSource::Cockpit => {
            i.cockpit_commands.push(CockpitCommand::Submit {
                token: "TOK".into(),
                side: 1,
                price: Some(150.0),
                quantity: 2.0,
            });
        }
        OrderEntryDispatchSource::Options => {
            i.opt_orders.push(OptionChainTicket {
                instrument: "BTC-28MAR25-100000-C".into(),
                side: 1,
                price: 150.0,
                quantity: 2.0,
                kind: vike_marketdata::OptionKind::Call,
                strike: 100_000.0,
            });
        }
    }
    i
}

/// A snapshot carrying a `(venue, symbol)` position of `size` on its one engine, published as an
/// OLDER node publishes it (no symbol, no mode), so the window's exit path has something to close.
fn snapshot_with_position(venue: &str, symbol: &str, size: f64) -> CoreSnapshot {
    let mut s = snapshot(venue, symbol);
    s.portfolio.venues.push(vike_execution::VenueBlock {
        venue: vike_model::Venue::from_word(venue).expect("a test venue"),
        route_key: vike_execution::testing::account_key(venue),
        positions: vec![position_view(venue, symbol, size)],
        ..Default::default()
    });
    s
}

#[cfg(test)]
mod capabilities;

#[cfg(test)]
mod accounts;

#[cfg(test)]
mod order_client_ids;
