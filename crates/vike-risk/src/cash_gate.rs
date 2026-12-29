//! **The shared-cash admission of one step** (`exchange.cash_gate`, which `run.decide = "simultaneous"` implies): which
//! of a step's triggered orders the shared free cash admits, and in what order. The backtest simulator carried this law
//! alone (`vike_simulator`'s `StrategyEngine::fill_step_gated`); it moved here unchanged, so any engine takes it from one
//! place. Figures in, verdict out.
//!
//! # The law
//!
//! It runs over the step's triggered orders across EVERY symbol, all collected before any is admitted, so the engine
//! that runs it has its one cross-sectional allocator here:
//!
//! 1. **The releases go first, and the cash never refuses them**: an order that asserts `reduce_only` or opposes its
//!    position ([`is_open`] answers `false`) frees cash. They fill in [`order_releases`]'s order.
//! 2. **Then the opens, highest declared weight first** ([`order_opens`]), ties broken by the step's `rank`.
//! 3. **Each open, in that order, is admitted only if the shared cash after it is not negative** ([`cash_refuses`]),
//!    the cash being what the fills before it left.
//!
//! # The tie-break IS the decision
//!
//! `weight` is `vike_model::OrderResting::weight`, the declared cross-symbol fill priority. Only two writers set it:
//! `vike_model::OrderResting::from_request` copies `OrderRequest::weight`, and the simulator's own submit verbs
//! (`crates/vike-simulator/src/engine/sim_broker/intake.rs`'s `submit` and its siblings) take one. A strategy's
//! `vike_model::OrderBroker::place` takes none, so its orders all tie at `0.0`, and then the tie-break alone decides
//! which symbol gets the last of the shared cash. The step's `rank` sets the tie-break
//! (`vike_model::run_request::decide::DecideMode`):
//! - **empty** (`Sequential`, the frozen answer every parity fixture pins): the collection order `seq`, which is the
//!   order the operator listed the symbols in. The releases stay in the order they came, and the opens sort stably
//!   on `seq` (Python's `sorted`).
//! - **[`cross_section_rank`]** (`Simultaneous`): the place of each order's symbol in the canonical cross-section (its
//!   own name), then `seq`, so permuting the symbol list changes nothing here. The rank is looked up rather than
//!   compared by name so that this order agrees with every cross-sectional fold by construction.
//!
//! ⚠ **The releases' ORDER matters even though the cash refuses none of them.** Each release moves the shared cash, so
//! their sequence decides (a) the f64 accumulation order of the cash the opens are judged against (addition is not
//! associative, and [`cash_refuses`] is an inequality against that exact value, so one ULP can flip an admission) and
//! (b) the order of the trades and fill callbacks, which a report and a fixture compare by position.
//!
//! # What stays with the caller
//!
//! - The gather: each symbol's book walked through its gate sequence, and the triggered orders in collection order with
//!   their `seq`.
//! - Every size: an order-list leg's, a reduce-only order's room, the volume cap.
//! - The fill's price, size and commission as its booking will charge them (the simulator's `OrderBrokerSimulator::fill_terms`).
//! - The position caps and an inactive member's drop, which the simulator judges on its every lane.
//! - The fills, the refusals' words and the events.

use std::cmp::Ordering;

/// Whether a triggered order is an OPEN the shared cash judges: it does not assert `reduce_only` and does not oppose
/// `position` (`vike_model::is_reducing_direction`). A reduce-only order is never an open: it takes the releases'
/// path, where its fill caps it to the position (or drops it) at its turn.
#[must_use]
#[inline]
pub fn is_open(reduce_only: bool, side: i32, position: f64) -> bool {
    !reduce_only && !vike_model::is_reducing_direction(side, position)
}

/// The step's `rank` under `Simultaneous`: `rank[si]` is symbol `si`'s place in `cross_section`, the canonical walk
/// order. `cross_section` is a permutation of `0..n`, so every symbol is assigned exactly once.
#[must_use]
#[inline]
pub fn cross_section_rank(cross_section: &[usize]) -> Vec<usize> {
    let mut r = vec![0usize; cross_section.len()];
    for (pos, &si) in cross_section.iter().enumerate() {
        r[si] = pos;
    }
    r
}

/// The releases' order (the module doc's rule 1). With a `rank`, they sort by their symbol's rank, then `seq`; with an
/// empty one, they stay as they came. `key` reads a release's `(symbol, seq)`.
pub fn order_releases<T>(releases: &mut [T], rank: &[usize], key: impl Fn(&T) -> (usize, usize)) {
    if !rank.is_empty() {
        releases.sort_by(|a, b| {
            let (a, b) = (key(a), key(b));
            rank[a.0].cmp(&rank[b.0]).then(a.1.cmp(&b.1))
        });
    }
}

/// The opens' order (rule 2): highest `weight` first, where an unordered pair (a NaN) ties. A tie goes by the symbol's
/// rank and then `seq` when there is a `rank`, and by `seq` alone when it is empty. `key` reads an open's
/// `(weight, symbol, seq)`.
pub fn order_opens<T>(opens: &mut [T], rank: &[usize], key: impl Fn(&T) -> (f64, usize, usize)) {
    opens.sort_by(|a, b| {
        let (a, b) = (key(a), key(b));
        let tie = if rank.is_empty() {
            a.2.cmp(&b.2)
        } else {
            rank[a.1].cmp(&rank[b.1]).then(a.2.cmp(&b.2))
        };
        b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal).then(tie)
    });
}

/// Whether the shared `cash` refuses an open (rule 3): the fill would leave it below zero. `size` is what the fill
/// will book, `leg` the ledger's signed cash leg of that fill (its notional, a coin leg on an inverse contract) and
/// `fee` its commission, all as the booking will charge them. A fill whose `size` is not positive (the grid refused it)
/// moves no cash, so the cash never refuses it: the fill itself drops it. A cost past the cash by no more than the float
/// dust of this judgement is funded ([`vike_model::cap_on_step`], decision 0346): `seed` is the cash the run started
/// with (the scale, with the cash itself) and `lot_cost` what one lot of the fill costs, `0.0` with no lot. The dust
/// is this judgement's own; the drift a long run's turnover leaves in `cash` is not covered, so a refusal by that
/// drift stays one.
///
/// How often: once per open the shared cash judges (a cash-gated run's opening fills).
#[must_use]
#[inline]
pub fn cash_refuses(
    cash: f64,
    size: f64,
    leg: f64,
    commission: f64,
    seed: f64,
    lot_cost: f64,
) -> bool {
    let cost = leg + commission;
    // the plain comparison first: the dust is read only for a cost past the cash (`crate::past_dust`)
    size > 0.0 && cost > cash && crate::past_dust(cost, cash, seed, lot_cost)
}
