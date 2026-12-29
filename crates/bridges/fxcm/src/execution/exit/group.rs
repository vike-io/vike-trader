//! **One stop or take-profit that covers SEVERAL trades** (decision 0214): N venue orders (`S` or `L`, one per trade, each for
//! its trade's WHOLE size, the venue's rule) that the node knows as ONE order under one order client id. No session, no FFI:
//! the venue is a trait ([`crate::execution::exit::ExitVenue`]) a test scripts.
//!
//! The group is the exec thread's memory of the order. What it decides, each a row of the tests:
//!
//! * **The fills read as ONE order.** Each leg that FIRES is a closing fill under the leg's own order id, routed to the order's
//!   order client id like any fill of it. The core's FSM takes `OrderFilled` once, so every fill but the one that leaves no
//!   leg resting is relabelled `OrderPartiallyFilled` ([`ExitGroup::fold`]); a leg whose fill is delivered twice (a
//!   ForexConnect reconnect re-surfaces trades) counts once.
//! * **A leg the VENUE removes is not the end of the order** (a trade closed another way takes its exits with it, MEASURED):
//!   while other legs rest, the removal (or a leg's rejection or expiry) reaches the core as `OrderModified` with the
//!   quantity the venue still backs, and only the last leg ends the order: its own `OrderCanceled` or `OrderExpired`, and
//!   a rejection as `OrderCanceled` in its words, since the order was accepted at placement. An order of one leg ends
//!   exactly as it always did. The fill and the narrowing are `vike_bridge_core::order_legs`'s, shared with cTrader.
//! * **A cancel removes every leg** and a partial answer is told as what holds ([`ExitGroup::cancel`]).
//! * **A modify may change the price and the SIZE** ([`ExitGroup::modify`]): the price moves every leg (and puts the ones that
//!   moved back when a later one refuses), the size adds or removes WHOLE trades' exits, exactly, never a part of one. What
//!   was applied is told with `OrderModified` and what was not with `OrderModifyRejected`, so the core never believes a
//!   cover the venue does not hold.
//! * **A partial close keeps the exits** (MEASURED: the same order ids, the amount cut to the remainder's, the NEW trade id):
//!   [`ExitGroup::follow_split`] moves the leg to the remainder's id and cuts its size, and the core is told the size the
//!   venue now backs with `OrderModified`, once per exit cut (MEASURED 2026-11-09: the venue sends nothing under the
//!   exit's own order id, so without it the core's stop stayed at the size before the close).
//! * **An exit a previous process placed is rebuilt from the venue's listing** after a gatewayhub restart
//!   ([`ExitGroup::restored`]), from the one venue order id the core holds; its other legs, if it has any, cannot be
//!   found, and the group then says so ([`ExitGroup::restored`]'s doc).

use std::collections::HashSet;

use vike_model::OrderVenueId;
use vike_model::events::{CancelCause, Event, OrderCanceled, OrderModified};
use vike_model::orders::client_id::OrderIdKey;

use crate::refusals::RefusalFxcmOrder;

use crate::execution::close::OpenTrade;
use crate::execution::event_mapper::venue_rate_differs;
use crate::execution::exit::{
    Ask, ExitLeg, ExitVenue, OpenExit, place_plan, plan_exits, read_book,
};
use vike_bridge_core::exit::ExitKind;
use vike_bridge_core::order_legs::{leg_fill, narrowed};
use vike_bridge_core::rest::OrderCancelAck;
use vike_bridge_core::transport::{E_TIMEOUT_AMBIGUOUS, VenueApiError};

/// The legs of one exit order, and what its fills and the venue's removals have done to it.
#[derive(Debug)]
pub(crate) struct ExitGroup {
    kind: ExitKind,
    /// The ORDER's side: a SELL stop covers LONG trades.
    buy: bool,
    /// FXCM's slashed form (`EUR/USD`).
    instrument: String,
    legs: Vec<ExitLeg>,
    /// Base units of the legs that FIRED.
    filled: i64,
    /// The venue order ids of the legs that fired (a replayed fill is not counted again).
    fired: HashSet<OrderVenueId>,
    /// Rebuilt after a restart with exits of its kind, side and rate resting beside it that no order names
    /// ([`Self::restored`]): it may be one leg of several, so the order's size is not known here.
    unknown_legs: bool,
}

/// What a modify asks, once the core's numbers are checked: the order's new TOTAL size and the new rate, either may be absent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Want {
    pub(crate) qty: Option<i64>,
    pub(crate) rate: Option<f64>,
}

impl Want {
    /// The core's `Modify` (`order_qty` is the order's own size, `new_qty` and `new_price` what it asks for) as a [`Want`],
    /// or the refusal of a request this venue cannot read. A size equal to the order's is no change. A size must be a whole
    /// number of base units; whether it is a SUM OF WHOLE TRADES is the modify's to judge, against the venue's trades.
    pub(crate) fn of(
        order_qty: f64,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<Self, RefusalFxcmOrder> {
        let qty = match new_qty {
            Some(q) if (q - order_qty).abs() <= f64::EPSILON * order_qty.abs().max(1.0) => None,
            Some(q) if q.is_finite() && (1.0..9.0e15).contains(&q) && q.fract() == 0.0 => {
                Some(q as i64)
            }
            Some(new_qty) => return Err(RefusalFxcmOrder::ExitSizeNotWhole { new_qty }),
            None => None,
        };
        let rate = match new_price {
            Some(px) if px.is_finite() && px > 0.0 => Some(px),
            Some(px) => return Err(RefusalFxcmOrder::ModifyPriceNotARate { px }),
            None => None,
        };
        if qty.is_none() && rate.is_none() {
            return Err(RefusalFxcmOrder::ExitModifyNamesNeither);
        }
        Ok(Self { qty, rate })
    }
}

/// What a modify came to: what was APPLIED, and why the rest was not.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Modified {
    /// The order's new TOTAL size, when the size was asked for and now stands (or stands in part: see `refused`).
    pub(crate) qty: Option<i64>,
    /// The order's new rate, when the rate was asked for and now stands.
    pub(crate) rate: Option<f64>,
    /// Venue order ids that now rest for this order (their fills and removals route to it).
    pub(crate) added: Vec<OrderVenueId>,
    /// Venue order ids that are gone (their routes are dead).
    pub(crate) removed: Vec<OrderVenueId>,
    /// Why part of the modify was NOT done.
    pub(crate) refused: Option<RefusalFxcmOrder>,
    /// What was not done was SENT with no answer (a removal or a placement), so it may have applied: OUTCOME UNKNOWN.
    pub(crate) outcome_unknown: bool,
}

impl Modified {
    /// The events the core is told, in order: `OrderModified` for what holds, `OrderModifyRejected` for what does not (the
    /// shared OUTCOME UNKNOWN answer, `vike_bridge_core::rest::modify_rejected`, when it may have applied).
    pub(crate) fn events(&self, order_client_id: OrderIdKey, ts: i64) -> Vec<Event> {
        let mut out = Vec::new();
        if self.qty.is_some() || self.rate.is_some() {
            out.push(Event::OrderModified(OrderModified {
                order_client_id,
                venue_order_id: None,
                new_qty: self.qty.map(|q| q as f64),
                new_price: self.rate,
                new_trigger_price: None,
                timestamp: ts,
            }));
        }
        if let Some(why) = &self.refused {
            out.push(if self.outcome_unknown {
                let err = VenueApiError {
                    code: E_TIMEOUT_AMBIGUOUS,
                    msg: why.to_string(),
                    http_status: None,
                };
                vike_bridge_core::rest::modify_rejected(order_client_id, &err, ts)
            } else {
                // shortcut: most refusals here are the node's for the order's own reason (legs it cannot find, a size
                // the position cannot back); a leg the VENUE refused to move or place reads the same. Carry the id in
                // `refused` if the difference ever matters. One never sent (a read before the send, the shim's refusal
                // before it) is NOT SENT (`definite_failure`).
                let refusal = crate::execution::commands::definite_failure(
                    why,
                    vike_model::RefusalOrderId::ModifyRefused,
                );
                vike_bridge_core::rest::modify_refused(order_client_id, refusal, why, ts)
            });
        }
        out
    }
}

/// What a cancel came to.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Cancelled {
    /// Venue order ids that are gone (their routes are dead).
    pub(crate) removed: Vec<OrderVenueId>,
    /// Why legs remain, when some do.
    pub(crate) refused: Option<RefusalFxcmOrder>,
    /// Every leg that remains MAY be gone: none was refused or left untried, and at least one was sent a cancel whose
    /// outcome is unknown ([`crate::transport::sys::FxcmError::outcome_unknown`]). One that surely rests makes the cancel
    /// of the order a refusal.
    pub(crate) outcome_unknown: bool,
    /// Every leg that remains is one the venue no longer holds (`AlreadyGone`: it fired, or the venue removed it): its own
    /// event ends it, and the cancel of the order is no refusal.
    pub(crate) gone: bool,
}

/// The order client id and timestamp a leg's terminal event carries: a removal, a rejection or an expiry.
fn terminal_of(event: &Event) -> Option<(OrderIdKey, i64)> {
    match event {
        Event::OrderCanceled(c) => Some((c.order_client_id, c.timestamp)),
        Event::OrderRejected(r) => Some((r.order_client_id, r.timestamp)),
        Event::OrderExpired(x) => Some((x.order_client_id, x.timestamp)),
        _ => None,
    }
}

/// The LAST leg's terminal as the order's: its own event, except a rejection, which the order (accepted at placement)
/// cannot take: it ends `OrderCanceled` under the leg's error, decided on the `error` (SPEC_NO_TEXT §5.2):
/// `CancelCause::Refused` when the rejection carries one ("the event's `error` says which"), else `CancelCause::Venue`
/// (the venue ended it and the event says no more: a rejection carries no words).
fn order_terminal(event: Event) -> Event {
    let Event::OrderRejected(r) = event else { return event };
    let cause = if r.error.is_some() { CancelCause::Refused } else { CancelCause::Venue };
    Event::OrderCanceled(OrderCanceled {
        cause,
        order_client_id: r.order_client_id,
        timestamp: r.timestamp,
        error: r.error,
        filled_qty: None,
    })
}

impl ExitGroup {
    pub(crate) fn new(kind: ExitKind, buy: bool, instrument: &str, legs: Vec<ExitLeg>) -> Self {
        Self {
            kind,
            buy,
            instrument: instrument.to_string(),
            legs,
            filled: 0,
            fired: HashSet::new(),
            unknown_legs: false,
        }
    }

    /// **The exit the venue order `order_id` is a leg of, rebuilt from the venue's listing** (`open`, the resting exits, and
    /// `trades`, the open trades: `forex_connect_open_exits` and `forex_connect_open_trades`) for an order the core re-taught after a gatewayhub
    /// restart (`crate::execution`'s `adopt_taught`). The exit's row has the trade, kind, size, rate and the account and offer ids
    /// a cancel and a modify need; its trade has the instrument and the side. `None` when no such exit rests (the order is
    /// no trade-bound exit, or it ended), its trade is not listed, or the row lacks the ids (a shim older than the takeover).
    ///
    /// ⚠ **The other legs of an exit that spans trades cannot be found.** The core holds the FIRST leg's id, the venue echoes
    /// no order client id, and an exit of the same kind, side and rate on the same instrument may be this order's other leg,
    /// another order's or a person's: nothing in the listing tells them apart. None is adopted (a foreign order is cancelled
    /// by hand only). While one rests that `claimed` (a venue order id some order of this process names) does not name,
    /// the group has UNKNOWN legs: its fill is never told as the order's last (`OrderPartiallyFilled`, so the core never
    /// hears one leg of several as the whole order filled), a modify is refused, and a split trade's cut is not told (the
    /// order's size is not known here). Without one it is the whole order, and reads exactly as an exit this process placed.
    pub(crate) fn restored(
        order_id: &OrderVenueId,
        trades: &[OpenTrade],
        open: &[OpenExit],
        claimed: &impl Fn(&OrderVenueId) -> bool,
    ) -> Option<Self> {
        let trade_of = |id: &str| trades.iter().find(|t| t.trade_id == id);
        let exit = open.iter().find(|e| e.order_id == *order_id)?;
        let trade = trade_of(&exit.trade_id)?;
        let rate = exit.rate?;
        if exit.account_id.is_empty() || exit.offer_id.is_empty() {
            return None;
        }
        let unknown_legs = open.iter().any(|o| {
            o.order_id != exit.order_id
                && o.kind == exit.kind
                && !claimed(&o.order_id)
                && o.rate.is_none_or(|r| !venue_rate_differs(rate, r, 0.0))
                && trade_of(&o.trade_id)
                    .is_some_and(|t| t.instrument == trade.instrument && t.buy == trade.buy)
        });
        let leg = ExitLeg {
            order_id: exit.order_id.clone(),
            trade_id: exit.trade_id.clone(),
            units: exit.units,
            rate,
            account_id: exit.account_id.clone(),
            offer_id: exit.offer_id.clone(),
            taken_over: true,
        };
        // The exit faces its trade: a SELL stop covers a long trade.
        let mut group = Self::new(exit.kind, !trade.buy, &trade.instrument, vec![leg]);
        group.unknown_legs = unknown_legs;
        Some(group)
    }

    /// Whether the venue may hold further legs of this order that cannot be found ([`Self::restored`]).
    pub(crate) fn unknown_legs(&self) -> bool {
        self.unknown_legs
    }

    pub(crate) fn kind(&self) -> ExitKind {
        self.kind
    }

    /// The ORDER's side.
    pub(crate) fn buy(&self) -> bool {
        self.buy
    }

    pub(crate) fn instrument(&self) -> &str {
        &self.instrument
    }

    /// The legs still resting, in the order they were bound (oldest trade first).
    pub(crate) fn legs(&self) -> &[ExitLeg] {
        &self.legs
    }

    /// Base units the resting legs cover.
    pub(crate) fn covered(&self) -> i64 {
        self.legs.iter().map(|l| l.units).sum()
    }

    /// The order's size as the venue backs it: what fired and what still rests.
    pub(crate) fn total(&self) -> i64 {
        self.filled + self.covered()
    }

    /// The rate the legs rest at (the first leg's; they move together, and [`Self::modify`] reads each leg's own).
    pub(crate) fn rate(&self) -> f64 {
        self.legs.first().map_or(0.0, |l| l.rate)
    }

    /// Read the events ONE routed envelope decoded to (`order_id` is the venue order it named, one of this group's legs) as
    /// the order's: `(the events to publish, the order has ended)`.
    pub(crate) fn fold(&mut self, order_id: &OrderVenueId, evs: Vec<Event>) -> (Vec<Event>, bool) {
        let mut out = Vec::with_capacity(evs.len());
        let mut ended = false;
        for event in evs {
            // The venue removed, rejected or expired ONE leg (the trade closed another way, or a leg was rejected after it
            // rested). The echo of a leg that already fired says nothing.
            if let Some((order_client_id, ts)) = terminal_of(&event) {
                if self.fired.contains(order_id) {
                    continue;
                }
                match self.drop_leg(order_id) {
                    Some(true) => {
                        ended = true;
                        out.push(order_terminal(event));
                    }
                    Some(false) => {
                        out.push(narrowed(order_client_id, self.total() as f64, ts));
                    }
                    None => {}
                }
                continue;
            }
            match event {
                Event::OrderFilled(w) => {
                    let first = self.fired.insert(order_id.clone());
                    if first {
                        self.filled += w.fill.last_qty.round() as i64;
                        self.legs.retain(|l| l.order_id != *order_id);
                    }
                    let last = first && self.legs.is_empty() && !self.unknown_legs;
                    ended |= last;
                    out.push(leg_fill(w, last));
                }
                other => out.push(other),
            }
        }
        (out, ended)
    }

    /// Forget the leg `order_id`: `Some(true)` = it was the last (the order is over), `Some(false)` = others rest,
    /// `None` = it was not one of this group's.
    fn drop_leg(&mut self, order_id: &OrderVenueId) -> Option<bool> {
        let before = self.legs.len();
        self.legs.retain(|l| l.order_id != *order_id);
        (self.legs.len() != before).then_some(self.legs.is_empty())
    }

    /// A trade of this group was PARTIALLY closed: `closed_trade` is closed for `closed_units` and the rest came back as
    /// `remainder`. The venue keeps the exit on the remainder (same order id, the amount cut to the remainder's), so the leg
    /// follows. A trade no leg covers is none of this group's. `true` when a leg was cut: the core is then owed the size the
    /// venue now backs (`vike_bridge_core::order_legs::narrowed`), because the venue says nothing of the cut under the exit's own order id. A group
    /// with unknown legs ([`Self::restored`]) follows the split and says `false`: the size it backs is not known here.
    pub(crate) fn follow_split(
        &mut self,
        closed_trade: &str,
        remainder: &str,
        closed_units: i64,
    ) -> bool {
        let mut cut = false;
        for leg in self.legs.iter_mut().filter(|l| l.trade_id == closed_trade) {
            leg.trade_id = remainder.to_string();
            leg.units = (leg.units - closed_units).max(0);
            cut = true;
        }
        cut && !self.unknown_legs
    }

    /// Cancel the order: remove EVERY leg, trying all of them (a leg that will not go must not keep the others resting),
    /// inside the command's time bound. Legs that remain stay in the group, and the words say which. A leg the venue no
    /// longer holds stays too: it fired or the venue removed it, and its own event (routed to it) ends it.
    pub(crate) fn cancel(&mut self, venue: &mut impl ExitVenue) -> Cancelled {
        let mut out = Cancelled::default();
        let (mut kept, mut failed) = (Vec::new(), Vec::new());
        let (mut late, mut surely_rests, mut unknown) = (false, false, false);
        for (i, leg) in std::mem::take(&mut self.legs).into_iter().enumerate() {
            late = late || (i > 0 && !venue.may_start());
            if late {
                kept.push(leg);
                continue;
            }
            match venue.delete(&leg) {
                Ok(OrderCancelAck::AlreadyGone) => {
                    failed.push(format!(
                        "order {} on trade {} (the venue no longer holds it)",
                        leg.order_id, leg.trade_id
                    ));
                    kept.push(leg);
                }
                Ok(_) => out.removed.push(leg.order_id),
                Err(e) => {
                    surely_rests |= !e.outcome_unknown();
                    unknown |= e.outcome_unknown();
                    failed.push(format!("order {} on trade {} ({e})", leg.order_id, leg.trade_id));
                    kept.push(leg);
                }
            }
        }
        self.legs = kept;
        let none_surely_rests = !self.legs.is_empty() && !late && !surely_rests;
        out.outcome_unknown = none_surely_rests && unknown;
        out.gone = none_surely_rests && !unknown;
        if !self.legs.is_empty() {
            use RefusalFxcmOrder as R;
            let (left, of) = (self.legs.len(), self.legs.len() + out.removed.len());
            let legs = failed.join(", ");
            // Every leg kept without `late` was tried and failed, so only a `late` cancel can name no leg; and `gone` and
            // `outcome_unknown` are never `late`.
            out.refused = Some(match (late, failed.is_empty()) {
                (true, true) => R::ExitsUntried { left, of },
                (true, false) => R::ExitsSomeUntried { left, of, legs },
                _ if out.gone => R::ExitsGone { left, of, legs },
                _ if out.outcome_unknown => R::ExitsMayRest { left, of, legs },
                _ => R::ExitsResting { left, of, legs },
            });
        }
        out
    }

    /// Apply `want`: the RATE first (every leg that is not at it, putting the ones that moved back when a later one
    /// refuses), then the SIZE (whole trades' exits added or removed). What was applied is in the answer even when the rest
    /// was refused, because the core must be told what holds.
    pub(crate) fn modify(
        &mut self,
        want: Want,
        ours: &impl Fn(&OrderVenueId) -> bool,
        venue: &mut impl ExitVenue,
    ) -> Modified {
        let mut out = Modified::default();
        if self.unknown_legs {
            out.refused = Some(RefusalFxcmOrder::ExitTakenOverModify {
                word: self.kind.word(),
                instrument: self.instrument.clone(),
            });
            return out;
        }
        if let Some(rate) = want.rate {
            match self.reprice(rate, venue) {
                Ok(()) => out.rate = Some(rate),
                Err(why) => {
                    out.refused = Some(why);
                    return out;
                }
            }
        }
        if let Some(total) = want.qty {
            if total == self.total() {
                out.qty = Some(total);
            } else {
                match self.resize(total, ours, venue, &mut out) {
                    Ok(()) => out.qty = Some(self.total()),
                    Err(why) => out.refused = Some(why),
                }
            }
        }
        out
    }

    /// Move every leg to `rate`. A leg that refuses (or the time bound) puts back the ones this call moved.
    fn reprice(&mut self, rate: f64, venue: &mut impl ExitVenue) -> Result<(), RefusalFxcmOrder> {
        let word = self.kind.word();
        let mut moved: Vec<(usize, f64)> = Vec::new();
        let mut failure = None;
        for i in 0..self.legs.len() {
            if !venue_rate_differs(rate, self.legs[i].rate, 0.0) {
                continue;
            }
            let trade_id = self.legs[i].trade_id.clone();
            if !moved.is_empty() && !venue.may_start() {
                failure = Some(RefusalFxcmOrder::RepriceTimeRanOut { word, trade_id });
                break;
            }
            match venue.edit(&self.legs[i], rate) {
                Ok(()) => {
                    moved.push((i, self.legs[i].rate));
                    self.legs[i].rate = rate;
                }
                Err(e) => {
                    let error = Box::new(e);
                    failure = Some(RefusalFxcmOrder::RepriceLegRefused { word, trade_id, error });
                    break;
                }
            }
        }
        let Some(why) = failure else {
            return Ok(());
        };
        let mut stuck = Vec::new();
        for (i, old) in moved {
            match venue.edit(&self.legs[i], old) {
                Ok(()) => self.legs[i].rate = old,
                Err(e) => stuck.push(format!(
                    "order {} on trade {} stays at {rate} ({e})",
                    self.legs[i].order_id, self.legs[i].trade_id
                )),
            }
        }
        let why = Box::new(why);
        Err(if stuck.is_empty() {
            RefusalFxcmOrder::RepricePutBack { why }
        } else {
            RefusalFxcmOrder::RepriceStuck { why, stuck: stuck.join(", ") }
        })
    }

    /// Make the legs cover `total - filled` units: remove whole legs from the END, or add legs on the oldest free trades.
    /// Exactly that, or a refusal that applies nothing; a removal that stops halfway is told as what holds (`out`). A removal
    /// or a placement SENT with no answer makes the rest OUTCOME UNKNOWN, never a refusal (`out.outcome_unknown`).
    fn resize(
        &mut self,
        total: i64,
        ours: &impl Fn(&OrderVenueId) -> bool,
        venue: &mut impl ExitVenue,
        out: &mut Modified,
    ) -> Result<(), RefusalFxcmOrder> {
        let word = self.kind.word();
        let want = total - self.filled;
        if want <= 0 {
            return Err(RefusalFxcmOrder::ExitSizeLeavesNothing {
                total,
                word,
                filled: self.filled,
            });
        }
        let have = self.covered();
        if want < have {
            return self.shrink(want, venue, out);
        }
        // Grow: the oldest free trades (or exits already resting on them at this rate) for the units still wanted.
        let need = want - have;
        let (trades, exits) = read_book(venue)?;
        let ask = Ask {
            instrument: &self.instrument,
            buy: self.buy,
            kind: self.kind,
            units: need,
            rate: self.rate(),
        };
        let plan = plan_exits(&trades, &exits, &ask, ours)?;
        let got: i64 = plan.iter().map(|s| s.units).sum();
        if got != need {
            return Err(RefusalFxcmOrder::ExitTooFewFree { got, word, need });
        }
        match place_plan(&ask, &plan, venue) {
            Ok(added) => {
                out.added.extend(added.iter().map(|l| l.order_id.clone()));
                self.legs.extend(added);
                Ok(())
            }
            Err((unknown, why, _)) => {
                out.outcome_unknown = unknown;
                Err(if unknown { RefusalFxcmOrder::ExitGrowMayRest { why, word } } else { *why })
            }
        }
    }

    /// Remove whole legs from the END until `want` units are covered; `want` must be the sum of the first legs.
    fn shrink(
        &mut self,
        want: i64,
        venue: &mut impl ExitVenue,
        out: &mut Modified,
    ) -> Result<(), RefusalFxcmOrder> {
        let word = self.kind.word();
        let (mut keep, mut sum) = (0, 0);
        for (i, l) in self.legs.iter().enumerate() {
            if sum >= want {
                break;
            }
            sum += l.units;
            keep = i + 1;
        }
        if sum != want {
            let mut running = self.filled;
            let totals: Vec<String> = self
                .legs
                .iter()
                .map(|l| {
                    running += l.units;
                    running.to_string()
                })
                .collect();
            let trades: Vec<String> =
                self.legs.iter().map(|l| format!("{} ({})", l.trade_id, l.units)).collect();
            return Err(RefusalFxcmOrder::ExitNotWholeTotals {
                word,
                trades: trades.join(", "),
                totals: totals.join(", "),
            });
        }
        while self.legs.len() > keep {
            let last = self.legs.len() - 1;
            let why = if !out.removed.is_empty() && !venue.may_start() {
                RefusalFxcmOrder::ShrinkTimeRanOut
            } else {
                let leg = &self.legs[last];
                let (order_id, trade_id) = (leg.order_id.to_string(), leg.trade_id.clone());
                match venue.delete(leg) {
                    // It fired or the venue removed it: it stays, so its own event (routed to it) tells the size.
                    Ok(OrderCancelAck::AlreadyGone) => {
                        RefusalFxcmOrder::ShrinkLegGone { order_id, trade_id }
                    }
                    Ok(_) => {
                        out.removed.push(self.legs.remove(last).order_id);
                        continue;
                    }
                    Err(e) => {
                        // Sent with no answer: it may be gone, so the modify is OUTCOME UNKNOWN (decision 0303).
                        out.outcome_unknown = e.outcome_unknown();
                        let error = Box::new(e.refused());
                        RefusalFxcmOrder::ShrinkLegNotRemoved { order_id, trade_id, error }
                    }
                }
            };
            // What holds is told: the size the venue still backs.
            out.qty = (!out.removed.is_empty()).then(|| self.total());
            return Err(RefusalFxcmOrder::ShrinkStopped {
                total: self.total(),
                why: Box::new(why),
            });
        }
        Ok(())
    }
}

#[path = "group_tests.rs"]
#[cfg(test)]
mod group_tests;
