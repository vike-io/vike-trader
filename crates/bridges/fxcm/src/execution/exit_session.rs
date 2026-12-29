//! The exec thread's side of a trade-bound stop-loss and take-profit: the venue the pure binder asks, and an exit's bind, rest, cancel and modify.

use super::budget::EXIT_LEG_START_MS;
use super::commands::{already_gone, cancel_not_done, definite_failure};
use super::*;

/// The venue's side of ONE exit order for the exec thread ([`ExitVenue`]): the shim's reads and writes bound to the
/// session, the order's instrument, side and kind. Its clock starts when it is built, which is when the command starts.
pub(super) struct ExitVenueSession<'a> {
    session: &'a FxcmSession,
    instrument: String,
    /// The ORDER's side, which is the exit's: a SELL stop closes long trades.
    side: OrderSideWire,
    kind: ExitKind,
    started: Instant,
}

impl<'a> ExitVenueSession<'a> {
    pub(super) fn new(
        session: &'a FxcmSession,
        instrument: &str,
        side: OrderSideWire,
        kind: ExitKind,
    ) -> Self {
        Self { session, instrument: instrument.to_string(), side, kind, started: Instant::now() }
    }

    /// The venue for a command on an exit that is already bound.
    pub(super) fn of(session: &'a FxcmSession, group: &ExitGroup) -> Self {
        let side = if group.buy() { OrderSideWire::Buy } else { OrderSideWire::Sell };
        Self::new(session, group.instrument(), side, group.kind())
    }
}

impl ExitVenue for ExitVenueSession<'_> {
    fn open_trades(&mut self) -> Result<String, FxcmError> {
        self.session.open_trades_json()
    }

    fn open_exits(&mut self) -> Result<String, FxcmError> {
        self.session.open_exits_json()
    }

    fn place(&mut self, trade_id: &str, units: i32, rate: f64) -> Result<PlacedOrder, FxcmError> {
        self.session.place_exit(trade_id, self.side, exit::exit_order_type(self.kind), rate, units)
    }

    fn delete(&mut self, leg: &ExitLeg) -> Result<OrderCancelAck, FxcmError> {
        self.session.delete_order(leg.order_id.as_str(), &leg.account_id, &leg.offer_id)
    }

    fn edit(&mut self, leg: &ExitLeg, rate: f64) -> Result<(), RefusalFxcmOrder> {
        edit_resting(self.session, leg.order_id.as_str(), &leg.account_id, &self.instrument, rate)
            .map_err(|(why, _)| why)
    }

    fn may_start(&mut self) -> bool {
        self.started.elapsed().as_millis() < EXIT_LEG_START_MS
    }
}

/// Bind `ask` to its trades as their own `S` / `L` ([`exit::bind_exits`]; an exit the venue holds that this process did not
/// place is taken over when it is the very one asked for, `ours`) and keep what the exec thread needs: the first leg (the
/// venue order the core's accept names) and the group (`exits`). The submit path and a missed Close Limit's fallback
/// ([`rest_missed`]) share it.
pub(super) fn bind_exit(
    ask: &Ask<'_>,
    order_client_id: &OrderIdKeyDisplay<'_>,
    ours: &impl Fn(&OrderVenueId) -> bool,
    venue: &mut impl ExitVenue,
) -> Result<(PlacedOrder, ExitGroup), exit::ExitBindFailure> {
    let bound = exit::bind_exits(ask, ours, venue)?;
    let covers = bound.units();
    let taken = bound.legs.iter().filter(|l| l.taken_over).count();
    let Some(first) = bound.legs.first().map(ExitLeg::as_placed) else {
        return Err((false, Box::new(RefusalFxcmOrder::ExitBoundNoTrade), None));
    };
    if covers != ask.units {
        tracing::warn!(
            venue = "fxcm",
            order_client_id = %order_client_id,
            asked = ask.units,
            covers,
            "fxcm exit: the {} covers the one free trade there is, which holds less than the order asked; the engine \
             goes on counting the size it asked for",
            ask.kind.word()
        );
    }
    tracing::info!(
        venue = "fxcm",
        order_client_id = %order_client_id,
        trades = bound.legs.len(),
        taken_over = taken,
        units = covers,
        rate = ask.rate,
        "fxcm exit: the {} is bound to {} trade(s) ({} taken over from the venue) and rests at the venue",
        ask.kind.word(),
        bound.legs.len(),
        taken
    );
    Ok((first, ExitGroup::new(ask.kind, ask.buy, ask.instrument, bound.legs)))
}

/// **A Close Limit the venue REFUSED outright** (`missed`: the price moved past the limit before it arrived, or any other
/// definite refusal of the first leg): its limit `ask` rests as the trade's own `L` instead, as a limit the market does not
/// reach does, and the order is accepted as that `L` (the review of 2026-11-16, finding 1(b)). If it cannot rest either,
/// the refusal names both reasons; nothing was accepted, so an `OrderRejected` is legal here.
pub(super) fn rest_refused(
    missed: &RefusalFxcmOrder,
    ask: &Ask<'_>,
    order_client_id: &OrderIdKeyDisplay<'_>,
    ours: &impl Fn(&OrderVenueId) -> bool,
    venue: &mut impl ExitVenue,
) -> Result<(PlacedOrder, ExitGroup), exit::ExitBindFailure> {
    match bind_exit(ask, order_client_id, ours, venue) {
        Ok(rested) => {
            tracing::warn!(
                venue = "fxcm",
                order_client_id = %order_client_id,
                reason = %missed,
                "fxcm close: the close never worse than {} was refused; the limit rests as the trade's take-profit \
                 instead",
                ask.rate
            );
            Ok(rested)
        }
        Err((unknown, why, lookup)) => Err((
            unknown,
            Box::new(RefusalFxcmOrder::CloseLimitRefusedCannotRest {
                rate: ask.rate,
                missed: Box::new(missed.clone()),
                why,
            }),
            lookup,
        )),
    }
}

/// **A Close Limit the venue ACCEPTED and then removed unfilled** (an Orders Delete with status `R` or `C`,
/// [`close::take_missed`]): its limit rests as the trade's own `L`, as a limit the market does not reach does, and the core's
/// order stays accepted, now resting, its fill to come from the `L` (the review of 2026-11-16, finding 1). If it cannot rest,
/// the order ends `OrderCanceled` with both reasons, the legal terminal from `Accepted` (an `OrderRejected` is not, and was
/// dropped: the order stayed `Accepted` for ever and the trade had neither close nor `L`). The order is the one keyed `key`.
pub(super) fn rest_missed(
    key: OrderIdKey,
    missed: close::Missed,
    routes: &mut RouteTable,
    placed: &mut OrderKeyIndex<PlacedOrder>,
    exits: &mut OrderKeyIndex<ExitGroup>,
    venue: &mut impl ExitVenue,
) -> Vec<Event> {
    let ask = Ask {
        instrument: &missed.rest.instrument,
        buy: missed.rest.buy,
        kind: ExitKind::Limit,
        units: missed.units,
        rate: missed.rest.rate,
    };
    let bound = {
        let ours = |oid: &OrderVenueId| routes.placed_here(oid);
        bind_exit(&ask, &routes.sessions.display(key), &ours, venue)
    };
    match bound {
        Ok((first, group)) => {
            tracing::warn!(
                venue = "fxcm",
                order_client_id = %routes.sessions.display(key),
                reason = %missed.why,
                "fxcm close: the close never worse than {} missed; the limit rests as the trade's take-profit instead",
                missed.rest.rate
            );
            for leg in group.legs() {
                routes.insert(leg.order_id.clone(), key);
            }
            placed.insert(key, first);
            exits.insert(key, group);
            Vec::new()
        }
        Err((unknown, why, _)) => {
            placed.remove(key);
            use RefusalFxcmOrder as R;
            let missed_why = Box::new(missed.why);
            let why = if unknown {
                R::MissedCannotRestMayRest { missed: missed_why, why }
            } else {
                R::MissedCannotRest { missed: missed_why, why }
            };
            vec![close::node_cancel(key, &why, missed.at)]
        }
    }
}

/// Cancel an exit that is bound to one or several trades: every leg is removed, the routes of the ones that went are
/// dropped (the venue's own echo of a cancel the node made is then unroutable and says nothing), and the events say what
/// holds. `(the events, the order has no leg left)`. A cancel that removed SOME legs tells the core the cover it still
/// has before it refuses the rest. The order is the one keyed `key`.
pub(super) fn cancel_exit(
    group: &mut ExitGroup,
    routes: &mut RouteTable,
    key: OrderIdKey,
    venue: &mut impl ExitVenue,
) -> (Vec<Event>, bool) {
    let done = group.cancel(venue);
    for oid in &done.removed {
        routes.remove(oid);
    }
    tracing::info!(
        venue = "fxcm",
        order_client_id = %routes.sessions.display(key),
        "fxcm exit: the cancel removed {} exit(s) of the order; {} still rest",
        done.removed.len(),
        group.legs().len()
    );
    let mut evs = Vec::new();
    match done.refused {
        None => evs.push(cancel_event(key, ExecutionClientActorCancelOutcome::Canceled)),
        Some(why) => {
            if !done.removed.is_empty() {
                let backed = group.total() as f64;
                evs.push(vike_bridge_core::order_legs::narrowed(key, backed, vike_model::now_ms()));
            }
            // A cancel no leg of which was tried (the time bound) was NOT SENT (`definite_failure`).
            let refusal = if done.outcome_unknown {
                RefusalOrderId::OutcomeUnknown
            } else {
                definite_failure(&why, RefusalOrderId::VenueRefused)
            };
            // shortcut: the legs' failures ride in one text param (`legs`); give each leg its own refusal if a screen
            // ever needs their ids.
            evs.push(if done.gone {
                already_gone(key)
            } else {
                cancel_not_done(key, refusal, why)
            });
        }
    }
    (evs, group.legs().is_empty())
}

/// Modify an exit that is bound to one or several trades: its rate and/or its size (`ExitGroup::modify`). The routes follow
/// the legs that were added or removed, and the events say what holds and what was refused.
pub(super) fn modify_exit(
    group: &mut ExitGroup,
    routes: &mut RouteTable,
    order: &OrderRequest,
    new_qty: Option<f64>,
    new_price: Option<f64>,
    venue: &mut impl ExitVenue,
) -> Vec<Event> {
    let key = order.order_client_id;
    let want = match Want::of(order.qty, new_qty, new_price) {
        Ok(want) => want,
        Err(why) => {
            return vec![map_modify(
                key,
                None,
                modify_answer_time(None),
                0.0,
                Err((&why, RefusalOrderId::NotSent)),
            )];
        }
    };
    let owned = |oid: &OrderVenueId| routes.placed_here(oid);
    let done = group.modify(want, &owned, venue);
    tracing::info!(
        venue = "fxcm",
        order_client_id = %routes.sessions.display(key),
        "fxcm exit: the modify added {} exit(s) and removed {}; the order is now {:?} units at {:?}; refused: {:?}",
        done.added.len(),
        done.removed.len(),
        done.qty,
        done.rate,
        done.refused
    );
    for oid in &done.removed {
        routes.remove(oid);
    }
    for oid in &done.added {
        routes.insert(oid.clone(), key);
    }
    // stamped once the venue answered every leg (`vike_bridge_core::rest::modify_answer_time`)
    done.events(key, modify_answer_time(None))
}
