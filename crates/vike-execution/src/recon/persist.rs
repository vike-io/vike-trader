//! The PERSISTENCE FILTER of a live reconcile pass (decision 0043 as amended 2026-11-21): a divergence is held,
//! alerted or applied only when [`RECONCILE_CONFIRM_PASSES`] delivered passes IN A ROW raise it, under every policy.
//! Pure: the caller keeps each account's [`ReconcileStreak`] between passes (`vike_core`'s `ReconcilePassMark`) and
//! hands [`persist`]'s confirmed divergences, and nothing else, to [`crate::recon::resolve`].
//!
//! **Why.** A pass compares venue reads taken one after another (orders, fills, positions, balance: 1 to 3.5 s on
//! bybit) with the book at FOLD time, so an order created or filled in between reads as an `OrphanLocalOrder`, a
//! one-lot `PositionDrift` or a `MissingFill` that the next pass no longer raises: 242 holds on bybit#DEMO on
//! 2026-11-20, every one healed by itself, and under `hybrid` each `PositionDrift` among them would have rewritten
//! the book from a stale read. One pass is never proof; a real divergence is held one pass interval later.
//!
//! **The same divergence** is its kind and [`ReconcileDivergence::identity_detail`], the identity a held row is
//! refreshed under, so the orphan orders `resolve` folds into one row ([`crate::recon::ORPHAN_LOCAL_ORDER_KEY`])
//! are judged one ORDER at a time. A `PositionDrift` also carries its signed gap (venue minus local): the race
//! moves the gap by the fill in flight, in either direction, while a missed fill leaves it standing.
//!
//! **What a pass can judge.** A pass that does not judge a divergence (`judges` false: no position rows, no balance
//! figure, no journal view, a position, a missed fill or an order on a symbol it did not read) does not break its
//! streak: not raising it says nothing. Raising it still counts as a sighting (a venue may report a row of a symbol its
//! client was not told). A pass that judges it and does not raise it drops its streak. The key carries the symbol a
//! pass must have read for that ([`read_symbol`]).
//!
//! **Proven at once.** A divergence other evidence already proves (`proven`) is confirmed on its first pass and
//! counts as seen. `vike_core` names two: a fill of our own order that the restore found FILLED WHILE DOWN, and a
//! balance move that a fill or a liquidation this book refused explains.
//!
//! **What the pass's own fold explains is no sighting** (decision 0043 as amended 2026-12-18). `persist` runs before
//! the pass folds anything, so a position or cash gap of exactly a missed fill the same pass folds (its booking, or a
//! policy's own fold) counted as seen, and a race of the same size on the next pass confirmed it on that ONE sighting
//! (bybit#DEMO, 2026-12-13 11:17:41). Once such a pass has folded, [`ReconcileStreak::forget_explained`] forgets
//! each entry of a kind a fill can explain ([`a_fill_can_explain`]) that the folded book no longer raises, pending or
//! confirmed; the next pass counts a reading of the same key as its first.
//!
//! Cold path: one call per delivered pass, bounded by the divergences the pass raised.

use std::collections::BTreeMap;

use super::types::ReconcileDivergence;
use vike_marketdata::Symbol;
use vike_model::ReconcileDivergenceKind;
use vike_model::orders::client_id::OrderSessionsRender;

/// How many delivered passes in a row must raise one divergence before it is held, alerted or applied. A mechanism
/// constant, kept apart from `RESTORE_QUIET_PASSES` (how many quiet passes prove a restored order gone) because the
/// reasons differ.
pub const RECONCILE_CONFIRM_PASSES: u32 = 2;

/// One account's memory between passes: how many passes in a row raised each divergence (the module doc says
/// what "the same divergence" is). Empty for an account with no pass yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileStreak(BTreeMap<(ReconcileDivergenceKind, Option<Symbol>, String), u32>);

impl ReconcileStreak {
    /// No divergence is pending or standing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether a divergence of a kind `of` accepts is raised and not confirmed yet: a pass that holds nothing still
    /// SAW it (`vike_core`'s balance adoptions do not take a figure beside one that may owe the same money).
    pub fn pending(&self, of: impl Fn(ReconcileDivergenceKind) -> bool) -> bool {
        self.0.iter().any(|((kind, _, _), &n)| n < RECONCILE_CONFIRM_PASSES && of(*kind))
    }

    /// Forget what a fold of missed fills explained (the module doc): every entry of a kind
    /// [`a_fill_can_explain`] names and the pass `judges` (by its kind and its `read_symbol`) whose divergence
    /// `still` (the pass's own rows diffed again against the folded book) no longer raises. Every other entry keeps
    /// its count.
    pub fn forget_explained(
        &mut self,
        still: &[ReconcileDivergence],
        sessions: &dyn OrderSessionsRender,
        judges: impl Fn(ReconcileDivergenceKind, Option<Symbol>) -> bool,
    ) {
        let raised: Vec<_> = still.iter().map(|d| streak_key(d, sessions)).collect();
        self.0.retain(|key, _| {
            !(a_fill_can_explain(key.0) && judges(key.0, key.1)) || raised.contains(key)
        });
    }
}

/// The kinds a folded fill can explain: a position kind and `BalanceDrift` (a fill moves only the book's positions and
/// cash).
#[must_use]
pub const fn a_fill_can_explain(kind: ReconcileDivergenceKind) -> bool {
    matches!(
        kind,
        ReconcileDivergenceKind::PositionDrift
            | ReconcileDivergenceKind::PositionOnlyExternal
            | ReconcileDivergenceKind::OrphanLocalPosition
            | ReconcileDivergenceKind::BalanceDrift
    )
}

/// Split this pass's `raised` divergences: the CONFIRMED ones (raised by the previous pass too, or `proven`), in
/// their order, and the streak the next pass reads (the module doc). `judges` answers whether this pass could have
/// raised a divergence of a kind on the `read_symbol` it names (`None`: one naming none). A report's key
/// enters the streak's key as its text, rendered by `sessions` (the table it was parsed into), so one divergence is one
/// key across passes.
pub fn persist(
    previous: &ReconcileStreak,
    raised: Vec<ReconcileDivergence>,
    sessions: &dyn OrderSessionsRender,
    judges: impl Fn(ReconcileDivergenceKind, Option<Symbol>) -> bool,
    proven: impl Fn(&ReconcileDivergence) -> bool,
) -> (Vec<ReconcileDivergence>, ReconcileStreak) {
    let mut next: BTreeMap<_, _> = previous
        .0
        .iter()
        .filter(|((kind, symbol, _), _)| !judges(*kind, *symbol))
        .map(|(key, &n)| (key.clone(), n))
        .collect();
    let confirmed = raised
        .into_iter()
        .filter(|d| {
            let key = streak_key(d, sessions);
            let n = if proven(d) {
                RECONCILE_CONFIRM_PASSES
            } else {
                previous.0.get(&key).map_or(1, |n| (n + 1).min(RECONCILE_CONFIRM_PASSES))
            };
            next.insert(key, n);
            n >= RECONCILE_CONFIRM_PASSES
        })
        .collect();
    (confirmed, ReconcileStreak(next))
}

/// What makes two passes' divergences the same one (the module doc).
fn streak_key(
    d: &ReconcileDivergence,
    sessions: &dyn OrderSessionsRender,
) -> (ReconcileDivergenceKind, Option<Symbol>, String) {
    let identity = d.identity_detail(sessions);
    let identity = match d {
        // Eight places: a gap of whole lots never moves there by float noise.
        ReconcileDivergence::PositionDrift { report, local_quantity } => {
            format!("{identity} gap={:.8}", report.qty - local_quantity)
        }
        _ => identity,
    };
    (d.kind(), read_symbol(d), identity)
}

/// The symbol a pass must have read to judge a divergence, since a venue may read positions, fills and orders per
/// symbol: a position's (a venue position row's, a local orphan's), a missed fill's and a venue order's. The same
/// symbol names its held row (`ReconAlert::read_symbol`). `None` for a kind that names none: the cash and journal
/// kinds, and an `OrphanLocalOrder`, which carries only the order's key (`diff` raises none on an unread symbol). A
/// TOTAL match, so a new variant states whether it names one.
pub(crate) fn read_symbol(d: &ReconcileDivergence) -> Option<Symbol> {
    match d {
        ReconcileDivergence::PositionDrift { report, .. }
        | ReconcileDivergence::PositionOnlyExternal(report) => Some(report.symbol),
        ReconcileDivergence::OrphanLocalPosition { symbol, .. }
        | ReconcileDivergence::OrderTermsDrift { symbol, .. } => Some(Symbol::new(symbol)),
        ReconcileDivergence::MissingFill(fill) => Some(fill.symbol),
        ReconcileDivergence::MissingTerminal { order }
        | ReconcileDivergence::UnknownOrder(order) => Some(order.symbol),
        ReconcileDivergence::OrphanLocalOrder { .. }
        | ReconcileDivergence::BalanceDrift { .. }
        | ReconcileDivergence::JournalDivergence { .. } => None,
    }
}

#[path = "persist_tests.rs"]
#[cfg(test)]
mod persist_tests;
