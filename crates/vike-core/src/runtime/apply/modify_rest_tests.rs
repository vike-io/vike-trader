//! [`super::order_take_modify`]'s table, one test per row and named after it, in the table's order, then the machine's next
//! step at each row (the "will leave" column). What a flatten's take does with each row is
//! `crates/vike-core/src/runtime/tests/apply/flatten_takes_closes.rs`'s, each test there named after its row too.

use super::*;
use ModifyPlacement::{CancelFirst as CF, NewFirst as NF};
use OrderAtVenueLeg::{Filled, Gone, Leaving, Refused, Stands, Unknown};

const ALL: [OrderAtVenueLeg; 6] = [Stands, Leaving, Gone, Filled, Refused, Unknown];
/// The two cancel-first rows: the replacement still to place, and the old order its move is cancelling watched.
const FUTURE: OrderTakeModify = OrderTakeModify { future: true, watch: true, ..NOTHING };
const NEW: OrderTakeModify = OrderTakeModify { new: true, ..NOTHING };
const OLD: OrderTakeModify = OrderTakeModify { old: true, ..NOTHING };
const WATCH: OrderTakeModify = OrderTakeModify { watch: true, ..NOTHING };

/// The row of a modify in flight placed `placement`, its cancel sent or not, its old order `old` and its replacement
/// `new`.
fn row(
    placement: ModifyPlacement,
    cancel_sent: bool,
    old: OrderAtVenueLeg,
    new: Option<OrderAtVenueLeg>,
) -> OrderTakeModify {
    let waiting = false;
    order_take_modify(OrderAtVenueModify {
        placement,
        waiting,
        cancel_sent,
        old,
        new,
        new_key: None,
    })
}

#[test]
fn cancel_first_to_place() {
    for old in [Leaving, Gone, Unknown] {
        assert_eq!(row(CF, true, old, None), FUTURE, "{old:?}");
    }
}

#[test]
fn cancel_first_cancel_not_out() {
    assert_eq!(row(CF, true, Stands, None), OrderTakeModify { old_withdraws: true, ..OLD });
}

#[test]
fn cancel_first_placed() {
    for old in ALL {
        assert_eq!(row(CF, true, old, Some(Stands)), NEW, "{old:?}");
    }
}

#[test]
fn cancel_first_ended() {
    for old in [Filled, Refused] {
        assert_eq!(row(CF, true, old, None), WATCH, "{old:?}");
    }
    for new in [Leaving, Gone, Filled, Refused, Unknown] {
        for old in ALL {
            assert_eq!(row(CF, true, old, Some(new)), WATCH, "{old:?} {new:?}");
        }
    }
}

#[test]
fn new_first_pair() {
    let unanswered = OrderTakeModify { at_old: true, ..NEW };
    assert_eq!(row(NF, false, Stands, Some(Stands)), unanswered, "counted at the larger");
    assert_eq!(
        row(NF, false, Leaving, Some(Stands)),
        OrderTakeModify { watch: true, ..NEW },
        "cancelled by key"
    );
    for old in [Leaving, Gone, Unknown, Refused] {
        assert_eq!(
            row(NF, true, old, Some(Stands)),
            OrderTakeModify { watch: true, ..NEW },
            "{old:?}"
        );
    }
}

#[test]
fn new_first_cancel_refused() {
    assert_eq!(row(NF, true, Stands, Some(Stands)), OrderTakeModify { new: true, ..OLD });
}

/// Pins the table as it stood before the round-5 review asked for rows: a new-first old order that stands beside no
/// live replacement is counted (this row was never red).
#[test]
fn new_first_old_stands() {
    for new in [Some(Refused), Some(Unknown), None] {
        assert_eq!(row(NF, false, Stands, new), OLD, "{new:?}");
    }
    assert_eq!(
        row(NF, true, Stands, Some(Filled)),
        OLD,
        "the replacement filled, the old order's cancel refused"
    );
}

#[test]
fn new_first_ended() {
    for new in [Leaving, Gone, Filled] {
        assert_eq!(row(NF, false, Stands, Some(new)), WATCH, "{new:?}");
    }
    for new in [Some(Leaving), Some(Gone), Some(Filled), Some(Refused), Some(Unknown), None] {
        assert_eq!(row(NF, false, Leaving, new), WATCH, "{new:?}");
    }
    for old in [Gone, Unknown, Filled, Refused] {
        for new in ALL.map(Some).into_iter().chain([None]) {
            assert_eq!(row(NF, false, old, new), WATCH, "{old:?} {new:?}");
        }
    }
    for new in ALL.map(Some).into_iter().chain([None]) {
        assert_eq!(row(NF, true, Filled, new), WATCH, "{new:?}");
    }
    for old in [Leaving, Gone, Unknown, Refused] {
        for new in [Some(Leaving), Some(Gone), Some(Filled), Some(Refused), Some(Unknown), None] {
            assert_eq!(row(NF, true, old, new), WATCH, "{old:?} {new:?}");
        }
    }
    for new in [Some(Leaving), Some(Gone), Some(Refused), Some(Unknown), None] {
        assert_eq!(row(NF, true, Stands, new), WATCH, "{new:?}");
    }
}

#[test]
fn waiting_for_its_mount() {
    for old in ALL {
        let state = OrderAtVenueModify {
            placement: CF,
            waiting: true,
            cancel_sent: true,
            old,
            new: None,
            new_key: None,
        };
        assert_eq!(order_take_modify(state), FUTURE, "{old:?}");
    }
}

/// **The "will leave" column is the machine's** (`vike_execution::modify::ModifyReplace::step`): a modify stands at each
/// row, read as the take reads it (`OrderAtVenueModify::in_flight`, `modify_leg`: the machine's own placement and sent
/// cancel, the registry's two orders) and sent through the table, and its next step says what it sends or how it ends.
/// What the table counts is what that step leaves resting.
#[test]
fn each_rows_will_leave_column_is_the_machines_next_step() {
    use vike_execution::modify::{
        CANCEL_GIVE_UP_MS, CANCEL_WAIT_MS, ModifyAct as Act, ModifyEnd as End,
        ModifyOrderStatus as S, ModifyReplace, ModifyStep,
    };
    let (cf, nf) = (ModifyPlacement::CancelFirst, ModifyPlacement::NewFirst);
    let goes = |send| ModifyStep { send, end: None };
    let ends = |send, end| ModifyStep { send, end: Some(end) };
    /// A modify begun at 0 as `placement` (`waits`: resumed, waiting for proof, with whether its cancel went again) and
    /// stepped through `before`, standing with its orders at `now`'s statuses, its old order's cancel `out` or not: the
    /// row it reads, and its next step.
    struct Row {
        name: &'static str,
        placement: ModifyPlacement,
        waits: Option<bool>,
        before: &'static [(S, S, i64)],
        now: (S, S, i64),
        out: bool,
        rest: OrderTakeModify,
        step: ModifyStep,
    }
    let rows = [
        // the replacement, once the old order is gone (leaving: it waits)
        Row {
            name: "cancel_first_to_place",
            placement: cf,
            waits: None,
            before: &[],
            now: (S::Gone, S::Unknown, 1),
            out: false,
            rest: FUTURE,
            step: goes(Act::SubmitNew),
        },
        Row {
            name: "cancel_first_to_place",
            placement: cf,
            waits: None,
            before: &[],
            now: (S::Resting, S::Unknown, 1),
            out: true,
            rest: FUTURE,
            step: goes(Act::Nothing),
        },
        // the old order, its cancel no longer out: nothing placed
        Row {
            name: "cancel_first_cancel_not_out",
            placement: cf,
            waits: None,
            before: &[],
            now: (S::Resting, S::Unknown, CANCEL_GIVE_UP_MS + 1),
            out: false,
            rest: OrderTakeModify { old_withdraws: true, ..OLD },
            step: ends(Act::Nothing, End::CancelUnconfirmed),
        },
        // the replacement rests
        Row {
            name: "cancel_first_placed",
            placement: cf,
            waits: None,
            before: &[(S::Gone, S::Unknown, 1)],
            now: (S::Gone, S::Resting, 2),
            out: false,
            rest: NEW,
            step: ends(Act::Nothing, End::Replaced),
        },
        // nothing: the old order filled, or the replacement ended
        Row {
            name: "cancel_first_ended",
            placement: cf,
            waits: None,
            before: &[],
            now: (S::Filled, S::Unknown, 1),
            out: false,
            rest: WATCH,
            step: ends(Act::Nothing, End::OldFilled),
        },
        Row {
            name: "cancel_first_ended",
            placement: cf,
            waits: None,
            before: &[(S::Gone, S::Unknown, 1)],
            now: (S::Gone, S::Gone, 2),
            out: false,
            rest: WATCH,
            step: ends(Act::Nothing, End::NewGone),
        },
        // the replacement: the machine cancels the old order (refused instead, the old order rests: the next row
        // but one's step)
        Row {
            name: "new_first_pair",
            placement: nf,
            waits: None,
            before: &[],
            now: (S::Resting, S::Resting, 1),
            out: false,
            rest: OrderTakeModify { at_old: true, ..NEW },
            step: goes(Act::CancelOld),
        },
        // both
        Row {
            name: "new_first_cancel_refused",
            placement: nf,
            waits: None,
            before: &[(S::Resting, S::Resting, 1)],
            now: (S::Resting, S::Resting, 2 + CANCEL_WAIT_MS),
            out: false,
            rest: OrderTakeModify { new: true, ..OLD },
            step: ends(Act::Nothing, End::OldNotCancelled),
        },
        // the old order
        Row {
            name: "new_first_old_stands",
            placement: nf,
            waits: None,
            before: &[],
            now: (S::Resting, S::Refused, 1),
            out: false,
            rest: OLD,
            step: ends(Act::Nothing, End::NewRefused { old_stands: true }),
        },
        // nothing: the old order follows the replacement, or the replacement the old order
        Row {
            name: "new_first_ended",
            placement: nf,
            waits: None,
            before: &[],
            now: (S::Resting, S::Gone, 1),
            out: false,
            rest: WATCH,
            step: ends(Act::CancelOld, End::NewGone),
        },
        Row {
            name: "new_first_ended",
            placement: nf,
            waits: None,
            before: &[],
            now: (S::Gone, S::Resting, 1),
            out: false,
            rest: WATCH,
            step: ends(Act::CancelNew, End::OldGone),
        },
        // resumed and waiting for proof (`resume_settled` begins it again as cancel-first): the replacement once the
        // old order is gone, as `cancel_first_to_place`
        Row {
            name: "waiting_for_its_mount",
            placement: cf,
            waits: Some(false),
            before: &[],
            now: (S::Gone, S::Unknown, 1),
            out: false,
            rest: FUTURE,
            step: goes(Act::SubmitNew),
        },
    ];
    for row in rows {
        let mut m = ModifyReplace::begin(row.placement, 0);
        // placed at its start (new-first), or once the machine said so
        let mut placed = row.placement == nf;
        for &(old, new, at) in row.before {
            placed |= m.step(old, new, at).send == Act::SubmitNew;
        }
        let (old, new, at) = row.now;
        let legs = (modify_leg(old, row.out), placed.then(|| modify_leg(new, false)));
        let state = OrderAtVenueModify::in_flight(&m, row.waits, legs, None);
        assert_eq!(order_take_modify(state), row.rest, "{}: {state:?}", row.name);
        assert_eq!(m.step(old, new, at), row.step, "{}: {:?}", row.name, row.now);
    }
}
