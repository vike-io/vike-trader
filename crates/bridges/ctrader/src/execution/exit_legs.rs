//! One engine exit that SPANS several positions rests as one venue order per position, and the engine sees ONE order.
//!
//! cTrader binds an order to ONE position (`ProtoOANewOrderReq::position_id`), and on a hedged account a net-sized
//! `reduce_only` stop over several positions has to be several orders, each bound to its own
//! (`crates/bridges/ctrader/src/execution/mod.rs`'s `submit`; before 0.1.97 it was refused by name, `EXIT_SPANS_POSITIONS`).
//! The engine placed ONE order under ONE order client id and expects ONE lifecycle for it: `OrderAccepted` once, then
//! partial fills, then exactly one terminal. This module is that fold, pure and keyed by order client id:
//!
//! * [`ExitLegs::register`] records a parent order client id and the order client ids and volumes of its legs (`<parent>L<n>`). The spelling
//!   proves nothing: a minted order client id may carry an `L` of its own (a v2 id's intent, `OL`, `CL`, `FL`), so the table is
//!   what recognises a leg, never the spelling, except in the connect's rebuild after a restart (below), where only
//!   `<parent>L<n>` with a v2 `<parent>` counts: no v2 id itself ends like that.
//! * [`ExitLegs::fold`] rewrites every event of a leg to its parent and aggregates the lifecycle: ONE accept (the
//!   first), a bare `Fill` and an `OrderPartiallyFilled` per leg fill, `OrderFilled` when the last leg fills and every
//!   other leg either filled or ended with the engine told; an `OrderCanceled` when the last leg ends unfilled (or a
//!   leg vanished unseen, [`ExitLegs::retire_legs_where`]); an `OrderRejected` only when nothing was ever accepted. The
//!   last leg's terminal keeps the leg's catalog id (and a rejection's cause). A leg that already ended says nothing more
//!   on its end (a cancel's echo, a second removal), and an event of a leg AFTER its exit ended (a late replay) is the
//!   exit's, never a leg's the core never placed. **The bound:** an ended exit's legs stay mapped among the newest
//!   [`ENDED_LEGS_KEPT`] legs of ended exits, the oldest evicted first, so the table does not grow with the process's
//!   life; a late event of a leg evicted past that passes as it came, under the leg's own order client id. A live exit's
//!   legs are never evicted. An event of any other order client id passes untouched, and a book
//!   that never held a group costs one empty-map test. Keyed by each order's [`OrderIdKey`]: a leg's text
//!   (`<parent>L<n>`, [`leg_order_client_id`]) is the venue's, and the table holds none. A leg's fill as the exit's and
//!   the narrowing are `vike_bridge_core::order_legs`'s, shared with FXCM.
//! * **A leg that ends UNFILLED while its siblings still rest** (the venue rejected it, it was cancelled by the bridge's
//!   orphan rule, by hand or by the engine's own cancel, it expired) is not the end of the exit: the engine is told
//!   `OrderModified` with the size the venue still backs (what the legs filled plus what still rests), as FXCM's
//!   `ExitGroup` tells a leg the venue removed (`crates/bridges/fxcm/src/execution/exit/group.rs`). Before the exit's first
//!   accept the FSM takes no modify, so a leg refused that early is told with that accept.
//!
//! ⚠ **What it cannot do, and says.** A modify of a leg made at the venue is dropped and logged at `error` (an
//! `OrderModified` of the leg's own terms would resize the engine's whole order to one leg's size); its new volume
//! still counts in the next size told. The exit itself cannot be modified in place (`ExecutionClientCtrader::modify` refuses it):
//! cancel it and place the new terms.
//!
//! ⚠ **The table lives in this process, and the connect rebuilds it.** After a bridge RESTART the legs that still rest
//! are adopted as bound exits (`transport::connection::reconcile`'s `adopt_bound_exits`), and those named `<parent>L<n>`
//! whose `<parent>` reads as one of our v2 ids (the rule the reconcile's `exit_of_leg` already trusts) are registered
//! again under `<parent>`, as ACCEPTED (they rest at the venue). So the engine's cancel of the exit reaches every leg
//! that rests and a leg's events fold to the exit, as before the restart. What the rebuild cannot know: a leg that ended
//! before the restart is not in the rebuilt exit, so a narrowing told afterwards counts only the legs that still rest;
//! a leg whose position closed while the bridge was down is not adopted at all (`crates/bridges/ctrader/CLAUDE.md`'s
//! "A bound exit that outlived its position is flagged at connect, never cancelled"). A RECONNECT keeps the table (the
//! rebuild skips a leg the table maps): a leg whose row the reconnect dropped (nothing rests under it any more) is
//! retired silently ([`ExitLegs::retire_legs_where`]) so it cannot hold the exit open.

use std::collections::{BTreeMap, VecDeque};

use vike_bridge_core::order_legs::{leg_fill, narrowed};
use vike_model::OrderClientId;
use vike_model::events::{
    CancelCause, Event, FillEvent, OrderAccepted, OrderCanceled, OrderFilled, OrderPartiallyFilled,
};
use vike_model::orders::client_id::OrderIdKey;

/// How many legs of ENDED exits stay mapped to their exit, so a late event of one is still the exit's: thousands of
/// split exits, far past any replay or echo window, in a table of two keys per leg.
pub const ENDED_LEGS_KEPT: usize = 4096;

/// The order client id of leg `n` (1-based) of the exit `parent`.
pub fn leg_order_client_id(parent: &OrderClientId, n: usize) -> OrderClientId {
    format!("{parent}L{n}").into()
}

/// How a leg ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Filled,
    Canceled,
    Expired,
    Rejected,
    /// It stopped resting at the venue with no event of its own (a reconnect found it gone,
    /// [`ExitLegs::retire_legs_where`]): neither a fill nor a cancel was seen.
    Gone,
}

#[derive(Debug)]
struct Leg {
    order_client_id: OrderIdKey,
    /// Centi-units: the volume the leg rests for ([`ExitLegs::set_volume`] keeps it to what the venue holds).
    volume: i64,
    /// What its fills so far came to, in the engine's units.
    filled: f64,
    /// How it ended (`None`: still resting).
    end: Option<End>,
}

impl Leg {
    /// The engine's units this leg backs: all of it while it rests, filled whole or vanished unseen (the reconcile
    /// owns that gap), else what it filled before it ended. Centi-units are `/ 100` as everywhere in this crate
    /// (`crate::feed::decode`'s `order_to_new_order`).
    fn backs(&self) -> f64 {
        match self.end {
            None | Some(End::Filled | End::Gone) => self.volume as f64 / 100.0,
            Some(End::Canceled | End::Expired | End::Rejected) => self.filled,
        }
    }

    fn ended_unfilled(&self) -> bool {
        matches!(self.end, Some(End::Canceled | End::Expired | End::Rejected))
    }
}

#[derive(Debug)]
struct Group {
    /// The legs in the order they were placed.
    legs: Vec<Leg>,
    /// The parent's single `OrderAccepted` has been passed on.
    accepted: bool,
    /// Some leg filled, wholly or in part.
    filled_any: bool,
}

impl Group {
    /// The engine's units the venue still backs: what the legs filled plus what still rests.
    fn backs(&self) -> f64 {
        self.legs.iter().map(Leg::backs).sum()
    }
}

/// The exits that span positions and the legs each rests as. Lives in the position book, which every event site
/// already holds; see the module doc.
#[derive(Debug, Default)]
pub struct ExitLegs {
    /// leg → parent, kept after the exit ends (within [`ENDED_LEGS_KEPT`]) so a late event of a leg is still the exit's.
    parent_of: BTreeMap<OrderIdKey, OrderIdKey>,
    groups: BTreeMap<OrderIdKey, Group>,
    /// The legs of ended exits still in `parent_of`, oldest first: the eviction order.
    ended: VecDeque<OrderIdKey>,
}

impl ExitLegs {
    /// Record `parent` as an exit that rests as `legs` (their order client ids and centi-volumes, in placement order).
    /// `accepted`: the venue accepted the legs already (an exit the connect rebuilt from legs resting since before a
    /// restart, `PositionsById::adopt_exit_legs`), so no leg's accept is passed on and a leg that ends unfilled is
    /// told at once.
    pub fn register(&mut self, parent: OrderIdKey, legs: &[(OrderIdKey, i64)], accepted: bool) {
        for &(leg, _) in legs {
            self.parent_of.insert(leg, parent);
        }
        self.groups.insert(
            parent,
            Group {
                legs: legs
                    .iter()
                    .map(|&(order_client_id, volume)| Leg {
                        order_client_id,
                        volume,
                        filled: 0.0,
                        end: None,
                    })
                    .collect(),
                accepted,
                filled_any: false,
            },
        );
    }

    /// The leg `order_client_id` rests for `volume` centi-units now (what was really sent, or a venue modify): a no-op for an order client id
    /// that is no leg.
    pub fn set_volume(&mut self, order_client_id: OrderIdKey, volume: i64) {
        let Some(parent) = self.parent_of.get(&order_client_id) else { return };
        if let Some(leg) = self
            .groups
            .get_mut(parent)
            .and_then(|g| g.legs.iter_mut().find(|l| l.order_client_id == order_client_id))
        {
            leg.volume = volume;
        }
    }

    /// Forget `parent` and its legs (a submit that never reached the venue), returning the leg order client ids.
    pub fn forget(&mut self, parent: OrderIdKey) -> Vec<OrderIdKey> {
        let Some(group) = self.groups.remove(&parent) else { return Vec::new() };
        for leg in &group.legs {
            self.parent_of.remove(&leg.order_client_id);
        }
        group.legs.into_iter().map(|leg| leg.order_client_id).collect()
    }

    /// The legs of `parent` that still rest, or `None` when `parent` is no exit group (or it has ended).
    pub fn live_legs(&self, parent: OrderIdKey) -> Option<Vec<OrderIdKey>> {
        let group = self.groups.get(&parent)?;
        let live: Vec<OrderIdKey> = group
            .legs
            .iter()
            .filter(|leg| leg.end.is_none())
            .map(|leg| leg.order_client_id)
            .collect();
        (!live.is_empty()).then_some(live)
    }

    /// Retire the legs that still count as resting and for which `gone` says the venue no longer has them: after a
    /// reconnect dropped their rows (the order filled, expired or was swallowed in the gap) no event will ever
    /// arrive for them, and a leg left "resting" would refuse the engine's cancel of the exit for good. Nothing is
    /// emitted (the reconcile pass owns what happened in a gap, as for any other order); an exit with no leg left
    /// resting ends, its legs still mapped to it.
    pub fn retire_legs_where(&mut self, gone: impl Fn(OrderIdKey) -> bool) {
        for group in self.groups.values_mut() {
            for leg in &mut group.legs {
                if leg.end.is_none() && gone(leg.order_client_id) {
                    leg.end = Some(End::Gone);
                }
            }
        }
        let over: Vec<OrderIdKey> = self
            .groups
            .iter()
            .filter(|(_, group)| group.legs.iter().all(|leg| leg.end.is_some()))
            .map(|(&parent, _)| parent)
            .collect();
        for parent in over {
            self.end(parent);
        }
    }

    /// `parent`'s exit is over: its group goes, and its legs stay mapped among the newest [`ENDED_LEGS_KEPT`] ended legs.
    fn end(&mut self, parent: OrderIdKey) {
        let Some(group) = self.groups.remove(&parent) else { return };
        self.ended.extend(group.legs.iter().map(|leg| leg.order_client_id));
        while self.ended.len() > ENDED_LEGS_KEPT {
            if let Some(oldest) = self.ended.pop_front() {
                self.parent_of.remove(&oldest);
            }
        }
    }

    /// The parent of the leg `order_client_id`, when it is one (its exit may have ended).
    pub fn parent_of(&self, order_client_id: OrderIdKey) -> Option<OrderIdKey> {
        self.parent_of.get(&order_client_id).copied()
    }

    /// Fold one canonical event: an event of a leg becomes the parent's (or nothing, when the parent's lifecycle
    /// does not move), every other event is returned as it came.
    pub fn fold(&mut self, event: Event) -> Vec<Event> {
        if self.parent_of.is_empty() {
            return vec![event];
        }
        let Some(&leg) = event.order_client_id() else { return vec![event] };
        let Some(parent) = self.parent_of(leg) else { return vec![event] };
        // The exit ended: a late event of its leg (a replayed fill, an echo) is the exit's, as it came.
        let Some(group) = self.groups.get_mut(&parent) else {
            return vec![to_parent(event, parent)];
        };
        let Some(i) = group.legs.iter().position(|l| l.order_client_id == leg) else {
            return vec![event];
        };
        let out = fold_leg(group, parent, i, event);
        if group.legs.iter().all(|leg| leg.end.is_some()) {
            self.end(parent);
        }
        out
    }
}

fn as_parent(fill: FillEvent, parent: OrderIdKey) -> FillEvent {
    FillEvent { order_client_id: parent, ..fill }
}

/// `event` of a leg, as it came, in its exit `parent`'s name (a wrapped fill's own fill too).
fn to_parent(mut event: Event, parent: OrderIdKey) -> Event {
    if let Some(key) = event.order_client_id_mut() {
        *key = parent;
    }
    if let Event::OrderFilled(OrderFilled { fill, .. })
    | Event::OrderPartiallyFilled(OrderPartiallyFilled { fill, .. }) = &mut event
    {
        fill.order_client_id = parent;
    }
    event
}

/// `event` of the leg `group.legs[i]` of `parent`, folded into `group`.
fn fold_leg(group: &mut Group, parent: OrderIdKey, i: usize, event: Event) -> Vec<Event> {
    let leg = group.legs[i].order_client_id;
    // A leg that already ended (filled, removed, gone) says nothing more on its end: a cancel's echo, a second removal.
    let ends =
        matches!(event, Event::OrderCanceled(_) | Event::OrderExpired(_) | Event::OrderRejected(_));
    if ends && group.legs[i].end.is_some() {
        return Vec::new();
    }
    match event {
        Event::OrderAccepted(a) => {
            if group.accepted {
                return Vec::new();
            }
            group.accepted = true;
            let ts = a.timestamp;
            let mut out =
                vec![Event::OrderAccepted(OrderAccepted { order_client_id: parent, ..a })];
            // A leg refused before this first accept was not told (the FSM takes no modify before it): told now.
            if group.legs.iter().any(Leg::ended_unfilled) {
                out.push(narrowed(parent, group.backs(), ts));
            }
            out
        }
        Event::Fill(fill) => vec![Event::Fill(as_parent(fill, parent))],
        Event::OrderPartiallyFilled(w) => {
            group.filled_any = true;
            group.legs[i].filled += w.fill.last_qty;
            let fill = as_parent(w.fill, parent);
            vec![Event::OrderPartiallyFilled(OrderPartiallyFilled {
                order_client_id: parent,
                fill,
                timestamp: w.timestamp,
            })]
        }
        Event::OrderFilled(w) => {
            group.filled_any = true;
            group.legs[i].filled += w.fill.last_qty;
            group.legs[i].end = Some(End::Filled);
            let ts = w.timestamp;
            let fill = as_parent(w.fill, parent);
            let over = group.legs.iter().all(|l| l.end.is_some());
            // Every other leg filled, or ended unfilled with the engine told the narrower size: the order the engine
            // now holds is filled. A leg that vanished unseen (`End::Gone`) was never told.
            let told = group
                .legs
                .iter()
                .all(|l| l.end == Some(End::Filled) || (group.accepted && l.ended_unfilled()));
            let filled = OrderFilled { order_client_id: parent, fill, timestamp: ts };
            let mut out = vec![leg_fill(filled, over && told)];
            if over && !told {
                // The last leg filled but an earlier one vanished unseen: the exit is over, partly filled.
                let why = crate::refusals::RefusalCtraderOrder::ExitFilledInPart;
                out.push(Event::OrderCanceled(OrderCanceled {
                    order_client_id: parent,
                    timestamp: ts,
                    // a `Node` cancel's `error` says which guard (SPEC_NO_TEXT §1.1)
                    error: why.checked_error().map(vike_errors::NestedError::new),
                    cause: CancelCause::Node,
                    filled_qty: None,
                }));
            }
            out
        }
        Event::OrderCanceled(c) => {
            group.legs[i].end = Some(End::Canceled);
            let ts = c.timestamp;
            // The exit's cancel, if this leg is the last: the leg's cause and error.
            let last = OrderCanceled { order_client_id: parent, ..c };
            leg_ended_unfilled(group, parent, leg, ts, Event::OrderCanceled(last))
        }
        Event::OrderExpired(x) => {
            group.legs[i].end = Some(End::Expired);
            let last = Event::OrderCanceled(OrderCanceled {
                order_client_id: parent,
                timestamp: x.timestamp,
                error: None,
                cause: CancelCause::Expired,
                filled_qty: None,
            });
            leg_ended_unfilled(group, parent, leg, x.timestamp, last)
        }
        Event::OrderRejected(r) => {
            group.legs[i].end = Some(End::Rejected);
            let ts = r.timestamp;
            // Rejected is legal only from Submitted: after any accept or fill the exit's terminal is a cancel, in the
            // rejection's error. Before, the exit's rejection is its last leg's, cause and all.
            let last = if !group.accepted && !group.filled_any {
                to_parent(Event::OrderRejected(r), parent)
            } else {
                // A rejection that states its error is a refusal-cancel (`CancelCause::Refused`: its `error` says which);
                // one with none (no producer of this crate emits one) says no more than that the venue ended it.
                let cause =
                    if r.error.is_some() { CancelCause::Refused } else { CancelCause::Venue };
                Event::OrderCanceled(OrderCanceled {
                    cause,
                    order_client_id: parent,
                    timestamp: r.timestamp,
                    error: r.error,
                    filled_qty: None,
                })
            };
            leg_ended_unfilled(group, parent, leg, ts, last)
        }
        // A refused cancel of a leg keeps the exit alive: the advisory is the parent's.
        Event::OrderCancelRejected(mut c) => {
            c.order_client_id = parent;
            vec![Event::OrderCancelRejected(c)]
        }
        Event::OrderModifyRejected(mut m) => {
            m.order_client_id = parent;
            vec![Event::OrderModifyRejected(m)]
        }
        // A modify of ONE leg, made at the venue: reported to the engine it would resize the whole order to this
        // leg's size. Dropped, said.
        Event::OrderModified(_) => {
            tracing::error!(
                target: "ctrader",
                ?parent,
                ?leg,
                "a leg of an exit that spans positions was MODIFIED at the venue; the engine is not told \
                 (it would read one leg's size as the whole order's)"
            );
            Vec::new()
        }
        // Every other event of a leg passes as it came. A catch-all, not a variant list: the variant list would spell the
        // account-state event, which `crates/vike-ops/tests/venues/wallet_frame_venues_gate.rs` reads as a constructor.
        other => vec![other],
    }
}

/// A leg ended without filling: when it was the last the exit is over and the parent gets its single terminal, `last`;
/// otherwise the siblings still rest and the engine is told the size the venue still backs (`narrowed`), once the exit
/// has been accepted.
fn leg_ended_unfilled(
    group: &Group,
    parent: OrderIdKey,
    leg: OrderIdKey,
    ts: i64,
    last: Event,
) -> Vec<Event> {
    if group.legs.iter().any(|l| l.end.is_none()) {
        tracing::warn!(
            target: "ctrader",
            ?parent,
            ?leg,
            end = ?last,
            "a leg of an exit that spans positions ENDED UNFILLED while its siblings still rest: the engine \
             is told the size the venue still backs"
        );
        return if group.accepted { vec![narrowed(parent, group.backs(), ts)] } else { Vec::new() };
    }
    vec![last]
}

#[path = "exit_legs_tests.rs"]
#[cfg(test)]
mod exit_legs_tests;
