//! **What rests at the venue in each step of a modify, and what taking it does**: the ONE table of a cancel-then-new
//! modify in flight (`crates/vike-core/src/runtime/apply/modify.rs`'s `OrderModify`, whose steps
//! `vike_execution::modify::ModifyReplace` decides) or WAITING for its mount or account (`CoreCold::pending_modifies`),
//! for what takes resting orders off a position. A flatten's take is its one caller
//! (`crates/vike-core/src/runtime/cold/closes.rs`'s `take_resting_closes`).
//! [`CoreThread::order_at_venue_modify`] reads where a modify stands ONCE, through its stage's one `match`
//! (`OrderStageModify::matched`: what rests, whether it waits, whether it was withdrawn), and
//! [`order_take_modify`] is the table: one `match` arm per row below, in the same order. No other place decides what a
//! modify counts.
//!
//! An order "stands" when it is live with no cancel out; it is "leaving" when it is live with its cancel out (ours
//! unanswered, or the venue's `PendingCancel`); it has "ended" when it is gone, filled, refused or no longer held. A
//! replacement the venue never answers is taken as answered: a `NewSilent` ending is a clock this table does not read.
//!
//! | Row | Rests at the venue NOW | The modify WILL leave | The take counts | Taking it | Kept, the take watches |
//! |---|---|---|---|---|---|
//! | `cancel_first_to_place`: cancel-first, nothing placed, the old order leaving or ended (not filled) | the old order leaving, or nothing | the replacement, still to place | the replacement, at its planned size | withdraws the modify; nothing to cancel | the old order, leaving or standing: its move is cancelling it (a take naming its old order withdraws it at a restore: `CoreThread::restore_modifies`) |
//! | `cancel_first_cancel_not_out`: cancel-first, nothing placed, the old order STANDS (its cancel failed, or the venue refused it) | the old order | the old order (`CancelUnconfirmed`) | the old order | cancels it once and withdraws the modify, whose fall would place the replacement | nothing |
//! | `cancel_first_placed`: cancel-first, the replacement stands | the replacement | the replacement | the replacement | cancels it once, withdraws the modify | nothing |
//! | `cancel_first_ended`: cancel-first, the old order filled or refused before anything was placed, or the replacement ended or leaving | nothing, or what is leaving | nothing | nothing | nothing | the replacement leaving |
//! | `new_first_pair`: new-first, the replacement stands beside the old order standing (before its cancel) or leaving (its cancel ours, or another's) | both | the replacement: the modify cancels the old order; or, the replacement unanswered beside a standing old order, the old order (`NewRefused`) | the replacement; while it is unanswered beside a standing old order, at no less than what that one has left | cancels it and a standing old order once each, withdraws the modify | the old order leaving; a standing one with its unanswered replacement, judged once the modify ended (cancelled again unless the replacement ended unfilled) |
//! | `new_first_cancel_refused`: new-first, its cancel sent and refused: both stand | both | both (`OldNotCancelled`) | both | cancels each one taken once; the replacement taken withdraws the modify, the old order alone leaves it to end `Replaced` | nothing |
//! | `new_first_old_stands`: new-first, the old order stands, the replacement refused or no longer held (or filled after a refused cancel) | the old order | the old order (`NewRefused`) | the old order | cancels it once; the modify ends on its own, placing nothing | nothing |
//! | `new_first_ended`: new-first, the replacement ended or leaving with the old order standing (it follows: `NewGone`), or the old order ended | what the modify is about to cancel | nothing | nothing | nothing: the modify sends its one cancel | what is live of it: the old order standing or leaving, the replacement leaving |
//! | `waiting_for_its_mount`: cancel-first, kept by a `Snapshot`: waiting for its mount or account (`CoreCold::pending_modifies`), or resumed and waiting for proof its old order ended (`OrderStageModify::Resumed`); nothing placed | the old order standing (a pass adopted it) or leaving, or nothing | the replacement, still to place (on proof the old order ended: a standing one's cancel is sent again) | the replacement, at its planned size | withdraws it, so its bind or drive places nothing; a standing old order is the modify's to cancel, so the take cancels it once, and one no registry holds once through its account's client (`cancel_unheld`, as the resume would; never a second beside the resume's) | the old order, leaving or standing: its move is cancelling it |
//!
//! Around the table, the take keeps one rule: its walk counts every order that stands once; a modify's order its row
//! does not count leaves that count; a row's replacement still to place is counted beside them. Taking the replacement
//! (standing, or still to place), or the old order of a row whose `old_withdraws`, WITHDRAWS the modify, and each id
//! gets at most one cancel: what the take took, and what the withdrawn modify would have cancelled (a standing old
//! order beside a counted replacement), the take sends; the withdrawn modify sends none the take already sent
//! (`super::CoreThread::drive_modifies`). What a kept modify is ending stays on the take as WATCHED (the last column):
//! its cancel is the modify's, and the settle cancels again one whose cancel the venue refused. The old order of a kept
//! modify whose replacement is still to place (the two rows a `Snapshot` keeps), and a `new_first_pair`'s standing old
//! order beside its unanswered replacement, ride the take's row apart from its venue orders (`OrderTakeClose::watched`),
//! so a restart keeps the watch: among its venue orders the first would restore its modify withdrawn, and the second
//! would be cancelled whole even once its replacement was refused (the S3 spec's 4c).

use super::*;
use vike_execution::modify::ModifyPlacement;
use vike_execution::modify::ModifyReplace;

/// One order of a modify in flight, as the registry holds it ([`CoreThread::order_at_venue_modify`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OrderAtVenueLeg {
    /// Live, its cancel not out.
    Stands,
    /// Live, its cancel out: ours unanswered, or the venue's `PendingCancel`.
    Leaving,
    /// Cancelled, expired or liquidated.
    Gone,
    /// Filled.
    Filled,
    /// Refused by the venue or the gate.
    Refused,
    /// No longer held (swept as terminal).
    Unknown,
}

/// Where a modify in flight stands, read once ([`CoreThread::order_at_venue_modify`]) for [`order_take_modify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OrderAtVenueModify {
    /// Which order goes first (`ModifyReplace::placement`); a waiting one is cancel-first.
    pub(crate) placement: ModifyPlacement,
    /// Cancel-first, kept by a `Snapshot`: waiting for its mount or account (`CoreCold::pending_modifies`), or resumed
    /// and waiting for proof its old order ended (`OrderStageModify::Resumed`), as its stage answers
    /// (`OrderStageModify::matched`'s `waits`). Its cancel was out, nothing is placed, and its old order's end is
    /// unproven here.
    pub(crate) waiting: bool,
    /// Whether it has sent its old order's cancel (`ModifyReplace::cancel_sent`); a waiting one, whether THIS process
    /// has sent it again (a resumed one's first boundary, `CoreThread::resume_told`).
    pub(crate) cancel_sent: bool,
    /// Its old order.
    pub(crate) old: OrderAtVenueLeg,
    /// Its replacement, once placed.
    pub(crate) new: Option<OrderAtVenueLeg>,
    /// The replacement's key, once placed.
    pub(crate) new_key: Option<OrderIdKey>,
}

impl OrderAtVenueModify {
    /// A modify in flight whose machine is `fsm` (a resumed one still waiting for proof: `waits`, with whether it has
    /// sent its cancel again), its two orders read as `old` and `new`: [`CoreThread::order_at_venue_modify`]'s one
    /// construction of it, which the table's tests read too.
    ///
    /// How often: once per modify in flight a flatten's take reads; never on a core with no modify in flight.
    pub(crate) fn in_flight(
        fsm: &ModifyReplace,
        waits: Option<bool>,
        (old, new): (OrderAtVenueLeg, Option<OrderAtVenueLeg>),
        new_key: Option<OrderIdKey>,
    ) -> Self {
        // a resumed one still waiting for proof re-sends its cancel and places at what is left, as at a bind
        let (waiting, cancel_sent) = match waits {
            Some(resent) => (true, resent),
            None => (false, fsm.cancel_sent()),
        };
        OrderAtVenueModify { placement: fsm.placement(), waiting, cancel_sent, old, new, new_key }
    }
}

/// An order of a modify as the registry holds it (`status`), its cancel `out` or not ([`CoreThread::cancel_out`]).
///
/// How often: once per order (the old one, and the replacement once placed) of each modify a flatten's take reads.
pub(crate) fn modify_leg(
    status: vike_execution::modify::ModifyOrderStatus,
    out: bool,
) -> OrderAtVenueLeg {
    use vike_execution::modify::ModifyOrderStatus as S;
    match status {
        S::Pending | S::Resting | S::Partly if out => OrderAtVenueLeg::Leaving,
        S::Pending | S::Resting | S::Partly => OrderAtVenueLeg::Stands,
        S::Gone => OrderAtVenueLeg::Gone,
        S::Filled => OrderAtVenueLeg::Filled,
        S::Refused => OrderAtVenueLeg::Refused,
        S::Unknown => OrderAtVenueLeg::Unknown,
    }
}

/// What the take counts of a modify in flight, each order once, and what taking it does ([`order_take_modify`]'s row).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OrderTakeModify {
    /// Its old order, counted in the walk.
    pub(crate) old: bool,
    /// Its replacement, counted in the walk.
    pub(crate) new: bool,
    /// Its replacement still to place, counted at its planned size.
    pub(crate) future: bool,
    /// Taking the old order alone withdraws the modify (cancel-first: its fall would place the replacement).
    pub(crate) old_withdraws: bool,
    /// Its replacement counted at no less than what its standing old order has left: unanswered, it may be refused,
    /// and the old order then rests.
    pub(crate) at_old: bool,
    /// Kept, what is live of it and not counted stays on the take as WATCHED: the modify is ending it.
    pub(crate) watch: bool,
}

/// Nothing counted, nothing withdrawn: the rows the modify ends on its own.
const NOTHING: OrderTakeModify = OrderTakeModify {
    old: false,
    new: false,
    future: false,
    old_withdraws: false,
    at_old: false,
    watch: false,
};

/// **The table** (this module's doc, one arm per row in its order): what the take counts of the modify standing at
/// `state`, and what taking it does.
///
/// How often: once per modify a flatten's take considers (`take_resting_closes`).
pub(crate) fn order_take_modify(state: OrderAtVenueModify) -> OrderTakeModify {
    use ModifyPlacement::{CancelFirst as CF, NewFirst as NF};
    use OrderAtVenueLeg::{Filled, Gone, Leaving, Refused, Stands, Unknown};
    // waiting first in the tuple, its row last: an in-flight row is `false`
    match (state.waiting, state.placement, state.cancel_sent, state.old, state.new) {
        // cancel_first_to_place
        (false, CF, _, Leaving | Gone | Unknown, None) => {
            OrderTakeModify { future: true, watch: true, ..NOTHING }
        }
        // cancel_first_cancel_not_out
        (false, CF, _, Stands, None) => {
            OrderTakeModify { old: true, old_withdraws: true, ..NOTHING }
        }
        // cancel_first_placed
        (false, CF, _, _, Some(Stands)) => OrderTakeModify { new: true, ..NOTHING },
        // cancel_first_ended
        (false, CF, _, Filled | Refused, None)
        | (false, CF, _, _, Some(Leaving | Gone | Filled | Refused | Unknown)) => {
            OrderTakeModify { watch: true, ..NOTHING }
        }
        // new_first_pair
        (false, NF, false, Stands | Leaving, Some(Stands))
        | (false, NF, true, Leaving | Gone | Unknown | Refused, Some(Stands)) => {
            let standing = state.old == Stands;
            OrderTakeModify { new: true, at_old: standing, watch: !standing, ..NOTHING }
        }
        // new_first_cancel_refused
        (false, NF, true, Stands, Some(Stands)) => {
            OrderTakeModify { old: true, new: true, ..NOTHING }
        }
        // new_first_old_stands
        (false, NF, false, Stands, Some(Refused | Unknown) | None)
        | (false, NF, true, Stands, Some(Filled)) => OrderTakeModify { old: true, ..NOTHING },
        // new_first_ended
        (false, NF, false, Stands, Some(Leaving | Gone | Filled))
        | (false, NF, false, Leaving, Some(Leaving | Gone | Filled | Refused | Unknown) | None)
        | (false, NF, false, Gone | Unknown | Filled | Refused, _)
        | (false, NF, true, Filled, _)
        | (
            false,
            NF,
            true,
            Leaving | Gone | Unknown | Refused,
            Some(Leaving | Gone | Filled | Refused | Unknown) | None,
        )
        | (false, NF, true, Stands, Some(Leaving | Gone | Refused | Unknown) | None) => {
            OrderTakeModify { watch: true, ..NOTHING }
        }
        // waiting_for_its_mount
        (true, ..) => OrderTakeModify { future: true, watch: true, ..NOTHING },
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Where the modify of `old` on engine `engine_index`, not withdrawn, stands, read once for [`order_take_modify`]: in
    /// flight (its placement, whether it has sent its old order's cancel, its two orders as the registry holds them; a
    /// resumed one still waiting for proof is `waiting`), else waiting for its mount or account
    /// (`CoreCold::pending_modifies`). `None` when none moves `old`.
    ///
    /// How often: once per modify a flatten's take considers (`take_resting_closes`, behind `modifies_open`).
    pub(crate) fn order_at_venue_modify(
        &self,
        engine_index: usize,
        old: OrderIdKey,
    ) -> Option<OrderAtVenueModify> {
        use vike_execution::modify::ModifyOrderStatus as S;
        let leg = |key: OrderIdKey| {
            let status = S::of(self.engine(engine_index).registry.status_of(&key));
            modify_leg(status, self.cancel_out(engine_index, key))
        };
        // each read through its stage's one `match` (`OrderStageModify::matched`)
        let in_flight = self
            .cold
            .modifies
            .iter()
            .map(|a| (a, a.matched()))
            .find(|(a, m)| a.engine_index == engine_index && a.old == old && !m.withdrawn);
        if let Some((a, m)) = in_flight {
            let legs = (leg(a.old), m.new.map(leg));
            return Some(OrderAtVenueModify::in_flight(&a.fsm, m.waits, legs, m.new));
        }
        // on the engine its route key names, as the withdrawal law reads it (`CoreThread::open_modifies`)
        let here = |m: &vike_journal::JournalSnapshotOrderModify| {
            m.old == old && self.engine_index_for_route_key(m.route_key) == Some(engine_index)
        };
        let waiting = self.cold.pending_modifies.iter().find_map(|(m, stage)| {
            let w = stage.matched(engine_index, (m.root, m.old), &m.request);
            (!w.withdrawn && here(m)).then_some(w)
        });
        waiting.map(|w| OrderAtVenueModify {
            placement: ModifyPlacement::CancelFirst,
            waiting: w.waits.is_some(),
            cancel_sent: w.waits.unwrap_or(false),
            old: leg(old),
            new: w.new.map(leg),
            new_key: w.new,
        })
    }
}

#[path = "modify_rest_tests.rs"]
#[cfg(test)]
mod modify_rest_tests;
