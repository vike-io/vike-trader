//! The OTO/OCO/OUO drive's root page: its contract (below) and its types, the race a fill's cancel starts
//! (`ContingencyRace`) and the OUO legs' state between fills (`ContingencyOuoLegs`). The drive, whole, and the
//! types' methods: `crates/vike-core/src/runtime/cold/contingency.rs` (a plain order never reaches it).
//!
//! The core-emulated OTO/OCO/OUO drive: fill and terminal cascades, held and conditional scope
//! clears, and the double-fill note.
//!
//! An OUO leg's fill (a ladder's target or stop, partial fills included) RESIZES its siblings: the
//! quantity it just filled is spent over them by `vike_execution::ouo_sibling_sizes` (the one choice the paper
//! book and the simulator make too), and each sibling is changed through the modify of
//! `apply/modify.rs` (decision 0244: in place where the venue can, else a reduce-only stop is placed
//! NEW first) or cancelled when nothing of it is left. A sibling that fills after its cancel was sent
//! (the venue filled both legs before the cancel landed) is noted on the ring as a DOUBLE FILL,
//! judged at the drain-loop boundary, never on the fold.
//!
//! An OTO parent that ENDS after a partial fill arms its held children for their share of what it filled
//! (`CoreThread::drive_contingency_on_terminal`): what a parent filled when its fills are over is its full fill.
//!
//! A HELD leg (never sent) that the book drops, an OTO child whose parent ended unfilled, an OCO sibling a fill
//! resolved away, one its own cancel or a mass cancel (the operator's, the link dead-man's, the budget latch's)
//! cleared, is told to the mount that minted it as a terminal `Canceled` naming why (decision 0305's defect 2,
//! 0303's no silent end): it was minted and journaled, and a ring line alone left its mount waiting.
//!
//! Two facts are kept between fills ([`ContingencyOuoLegs`]), so fast fills neither oversize a leg nor count
//! twice. A leg's SIZE is driven toward the size its fills so far give it, not by deltas: the spend
//! reads the leg's wanted size (the registry lags a modify in flight), a fill that lands while the
//! leg's cancel-then-new modify is in flight only moves the wanted size, and when that modify ends one
//! more resize sends what changed. Each OUO order's fills already DRIVEN are counted by its order's number, so a
//! terminal or a modify's re-key drives only what was not (an old order's fills after the re-key drive the
//! replacement's leg as they land, `CoreThread::rekeyed_leg_of`, and the modify's end only what none drove).
//!
//! **Every leg is named by its NUMBER** here ([`OrderCoreId`], plan D's N4′), as the book, the held map, the OUO
//! sizes and the races key it: an event's name becomes its number once, where it is classified
//! (`CoreThread::contingency_terminal`); a leg's order client id is read off the core's facts only where an engine is
//! told (a cancel, a modify) or a person reads it (a note, a log line). The OUO spend breaks a tie by the group's
//! `linked` order, never by an id.

use super::*;

/// A live leg the fill drive sent a cancel to, watched until it ends: did it fill after all?
/// Core-local, never snapped (a restart reads the venue).
#[derive(Debug)]
pub(crate) struct ContingencyRace {
    pub(in crate::runtime) leg: OrderCoreId,
    /// the leg whose fill sent the cancel
    pub(in crate::runtime) twin: OrderCoreId,
    pub(in crate::runtime) engine_index: usize,
    /// what `leg` had filled when the cancel was sent
    pub(in crate::runtime) filled: f64,
}

/// The OUO legs' state between fills (this module's doc). Core-local, never snapped or journaled: a
/// restart reads the registry, and `CoreThread::seed_ouo_driven` counts a restored leg's fills driven. Each a short
/// list by number (the OUO legs in flight), found by a walk.
#[derive(Debug, Default)]
pub(crate) struct ContingencyOuoLegs {
    /// A live leg's WANTED unfilled size, keyed by its book number (re-keyed with it), once a sibling's
    /// fill has moved it; `asked` is the size its cancel-then-new modify in flight places.
    pub(in crate::runtime) sizes: Vec<(OrderCoreId, OuoSize)>,
    /// The quantity of each OUO order's fills already driven, keyed by the ORDER's number (a modify's
    /// old and new orders apart). Absent = nothing driven yet.
    pub(in crate::runtime) driven: Vec<(OrderCoreId, f64)>,
}

#[derive(Debug)]
pub(in crate::runtime) struct OuoSize {
    pub(in crate::runtime) want: f64,
    pub(in crate::runtime) asked: Option<f64>,
}
