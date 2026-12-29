//! The ONE path a refusal takes into [`crate::OrderBrokerSimulator::dropped`].
//!
//! **Every drop is pushed from a typed refusal**, a catalog value of the crate whose rule refused: the backtest's own
//! words are `vike_model::RefusalBacktestOrder` and `vike_model::RefusalBacktestFill` (beside `vike_model::OrderDrop`,
//! below every engine, so a backtest on any engine drops with the same ids), the gate's `vike_risk::RefusalExecutionRisk`,
//! the order rules' `vike_model::RefusalOrderTerms`, and so on. `push_drop` takes any of them (`DropReason`) and writes
//! the row; a helper that refuses from more than one source returns `Refused`.
//!
//! **The row's `reason` is the refusal itself** (`vike_model::OrderDrop::reason`, a `vike_errors::KeptError`: its
//! catalog id and figures, the owner's yes of 2026-12-13): the run record, the record wire and the report's grouped
//! rows carry the id, and a screen puts it into the words the row always held (`vike-errors-table`). The one cold
//! function builds it ([`DropReason::kept`]) from the figures each refusal holds (`error_code()`; the gate's lanes
//! `vike_risk::RefusalExecutionRisk::code`, decision 0319's hot-lane exception), held to the gate by a debug assertion
//! on every drop and, per variant, by `vike_model`'s `drop_tests.rs` and each live catalog's own suite.
//!
//! An emulated order its law refused or ended short drops with what that law's end carries, by its own id
//! (`vike_execution::emulated::OrderEmulationEnded`: a refusal, the iceberg's stop, the chaser's stop). An exercise
//! its terms refuse drops with `vike_model::ExerciseSpec::validate`'s own typed refusal
//! (`vike_model::RefusalOrderExercise`).

use std::fmt;

use vike_errors::KeptError;
use vike_execution::emulated::chase::OrderEmulationChaseStop;
use vike_execution::emulated::iceberg::OrderEmulationIcebergStop;
use vike_execution::emulated::{OrderEmulationEnded, RefusalOrderEmulation};
use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_execution::rebalance::{RebalanceBroken, RebalanceLegDenied};
use vike_marketdata::Symbol;
use vike_model::{
    ComboError, OrderDrop, RefusalBacktestFill, RefusalBacktestOrder, RefusalOrderDenial,
    RefusalOrderExercise, RefusalOrderList, RefusalOrderTerms,
};
use vike_risk::RefusalExecutionRisk;
use vike_venues::PreflightDeny;

/// A refusal of any source a helper that refuses from more than one returns: what [`push_drop`] writes, its words the
/// source's own.
#[derive(Debug)]
pub(crate) enum Refused {
    Backtest(RefusalBacktestOrder),
    Risk(RefusalExecutionRisk),
    Terms(RefusalOrderTerms),
    List(RefusalOrderList),
    Combo(ComboError),
    Preflight(PreflightDeny),
    Rebalance(RebalanceBroken),
    IcebergStop(OrderEmulationIcebergStop),
    ChaseStop(Box<OrderEmulationChaseStop>),
    Emulation(RefusalOrderEmulation),
    Exercise(RefusalOrderExercise),
}

/// What an emulated parent drops with when its law ends it short: the refusal or the stop the end carries, by its own
/// id, as the live core's end states it (`vike_execution::execution_engine::law_ended`).
impl From<OrderEmulationEnded> for Refused {
    fn from(ended: OrderEmulationEnded) -> Self {
        match ended {
            OrderEmulationEnded::Stopped { why } => Refused::Emulation(*why),
            OrderEmulationEnded::IcebergStopped { stop } => Refused::IcebergStop(*stop),
            OrderEmulationEnded::ChaseStopped { stop } => Refused::ChaseStop(stop),
        }
    }
}

macro_rules! refused_from {
    ($($variant:ident($source:ty)),+ $(,)?) => {
        $(impl From<$source> for Refused {
            fn from(refusal: $source) -> Self {
                Refused::$variant(refusal)
            }
        })+
    };
}

refused_from!(
    Backtest(RefusalBacktestOrder),
    Risk(RefusalExecutionRisk),
    Terms(RefusalOrderTerms),
    List(RefusalOrderList),
    Combo(ComboError),
    Preflight(PreflightDeny),
    Rebalance(RebalanceBroken),
    IcebergStop(OrderEmulationIcebergStop),
    ChaseStop(Box<OrderEmulationChaseStop>),
    Emulation(RefusalOrderEmulation),
    Exercise(RefusalOrderExercise),
);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::Backtest(r) => fmt::Display::fmt(r, f),
            Refused::Risk(r) => fmt::Display::fmt(r, f),
            Refused::Terms(r) => fmt::Display::fmt(r, f),
            Refused::List(r) => fmt::Display::fmt(r, f),
            Refused::Combo(r) => fmt::Display::fmt(r, f),
            Refused::Preflight(r) => fmt::Display::fmt(r, f),
            Refused::Rebalance(r) => fmt::Display::fmt(r, f),
            Refused::IcebergStop(r) => fmt::Display::fmt(r, f),
            Refused::ChaseStop(r) => fmt::Display::fmt(r, f),
            Refused::Emulation(r) => fmt::Display::fmt(r, f),
            Refused::Exercise(r) => fmt::Display::fmt(r, f),
        }
    }
}

/// A typed refusal [`push_drop`] takes: a catalog value, never words. Implemented for the catalogs the simulator drops
/// with directly and for [`Refused`].
pub(crate) trait DropReason: fmt::Display {
    /// This refusal as its row keeps it (`vike_model::OrderDrop::reason`): its catalog id and figures.
    fn kept(&self) -> KeptError;
}

/// The gate's lanes: built from the figures they hold, no format (`RefusalExecutionRisk::code`'s doc;
/// `crates/vike-execution/src/refusal_tests.rs` proves each variant renders back).
impl DropReason for RefusalExecutionRisk {
    fn kept(&self) -> KeptError {
        KeptError::from(self.code())
    }
}

/// Every other catalog: its `error_code()`, held to the gate (`checked_error()`, `vike_errors::error_enum!`'s "The
/// gate: an error renders back to its text") by a debug assertion on every drop the suites make, beside the
/// per-variant proofs. Not the gate itself on this path: its per-variant render closures are a vtable each, whose
/// relocations cost every process that links the simulator ~15k instructions at load, drop or none (F0,
/// 2026-12-13). A value that failed it would render other words than its `Display`; no suite's drop does.
macro_rules! drop_reason_gated {
    ($($source:ty),+ $(,)?) => {$(
        impl DropReason for $source {
            fn kept(&self) -> KeptError {
                let code = self.error_code();
                debug_assert_eq!(self.checked_error(), Some(code), "{self} renders back to its words");
                KeptError::from(code)
            }
        }
    )+};
}

drop_reason_gated!(
    RefusalBacktestOrder,
    RefusalBacktestFill,
    RefusalOrderDenial,
    RefusalOrderTerms,
    RefusalOrderList,
    RefusalExecutionOrder,
    RebalanceLegDenied,
    ComboError,
    PreflightDeny,
    RebalanceBroken,
    OrderEmulationIcebergStop,
    RefusalOrderEmulation,
    RefusalOrderExercise,
);

/// A chaser's stop: its `error_code()`, NOT held to the gate: a stop of a refused child carries its event's error, whose
/// words render only at a screen (`vike-errors-table`), so `checked_error()` is `None` for it by design.
impl DropReason for OrderEmulationChaseStop {
    fn kept(&self) -> KeptError {
        KeptError::from(self.error_code())
    }
}

impl DropReason for Refused {
    fn kept(&self) -> KeptError {
        match self {
            Refused::Backtest(r) => r.kept(),
            Refused::Risk(r) => r.kept(),
            Refused::Terms(r) => r.kept(),
            Refused::List(r) => r.kept(),
            Refused::Combo(r) => r.kept(),
            Refused::Preflight(r) => r.kept(),
            Refused::Rebalance(r) => r.kept(),
            Refused::IcebergStop(r) => r.kept(),
            Refused::ChaseStop(r) => r.kept(),
            Refused::Emulation(r) => r.kept(),
            Refused::Exercise(r) => r.kept(),
        }
    }
}

/// Record one refused order in `dropped` (`OrderBrokerSimulator::dropped`): on `symbol`, of `size` and `weight`, its
/// `reason` `why` itself ([`DropReason::kept`]). Every drop of the simulator is written here or by [`push_refused`],
/// out of line, so no order path builds a row; a free function, because a lane pushes from inside a `retain` that
/// borrows the broker. Stamped with the clock as it moves on (`OrderBrokerSimulator::stamp_drops`): a site an order a
/// strategy's decision sends can reach pushes through [`drop_order!`] instead, so it is stamped at the time it is
/// judged; a fill's site (a fill is never a decision) keeps this one. `symbol` is the name the site holds (a slot's is
/// text, `OrderBrokerSimulator::symbols`), interned here (`vike_marketdata::Symbol`), so no order path does it.
#[cold]
#[inline(never)]
pub(crate) fn push_drop(
    dropped: &mut Vec<OrderDrop>,
    symbol: &str,
    why: &dyn DropReason,
    size: f64,
    weight: f64,
) {
    let symbol = Symbol::new(symbol);
    dropped.push(OrderDrop { symbol, reason: why.kept(), size, weight });
}

/// [`push_drop`] stamped by `clock`, `OrderBrokerSimulator::drop_clock`'s ([`stamp_judged`]): [`drop_order!`]'s.
#[cold]
#[inline(never)]
pub(crate) fn push_drop_judged(
    clock: (i64, i64),
    dropped_at: &mut Vec<i64>,
    dropped: &mut Vec<OrderDrop>,
    symbol: &str,
    why: &dyn DropReason,
    size: f64,
    weight: f64,
) {
    push_drop(dropped, symbol, why, size, weight);
    stamp_judged(clock, dropped_at, dropped.len());
}

/// [`push_drop`] of an order its STRATEGY refused (`vike_model::OrderBroker::deny`): the row's reason is the strategy's
/// own refusal as it sent it, its catalog id and figures (a trade size under one lot, `tactics.order.size_below_lot`),
/// so a report counts and words it as it does any gate's drop.
#[cold]
#[inline(never)]
pub(crate) fn push_refused(
    clock: (i64, i64),
    dropped_at: &mut Vec<i64>,
    dropped: &mut Vec<OrderDrop>,
    symbol: &str,
    error: vike_errors::ErrorCode,
    size: f64,
) {
    let (symbol, reason) = (Symbol::new(symbol), KeptError::from(error));
    dropped.push(OrderDrop { symbol, reason, size, weight: 0.0 });
    stamp_judged(clock, dropped_at, dropped.len());
}

/// [`push_drop_judged`] onto a broker's own drops (`OrderBrokerSimulator::dropped`), stamped by its clock:
/// `drop_order!(broker, symbol, why, size, weight)`, every drop site of an order path a decision reaches.
/// `OrderBrokerSimulator::drop_clock` is `#[inline(always)]`, its loads in the site's cold branch: the same drops
/// through an out-of-line call handed the broker raised every order row, +0.4 to +0.6 instr/bar on `sim` (F0
/// 2026-12-23), and a fill's site that took either form raised them more.
macro_rules! drop_order {
    ($broker:expr, $($rest:expr),+ $(,)?) => {
        $crate::refusals::push_drop_judged(
            $broker.drop_clock(),
            &mut $broker.dropped_at,
            &mut $broker.dropped,
            $($rest),+
        )
    };
}
pub(crate) use drop_order;

/// The time the drop just pushed (the `len`th) was refused at, `clock` = `(now, judged)`: one judged at the clock waits
/// for the clock's next move (`OrderBrokerSimulator::stamp_drops`); one judged at another time (a bar step's close,
/// `OrderBrokerSimulator::judge_now`) is stamped now, every drop before it with the clock first.
fn stamp_judged((now, at): (i64, i64), dropped_at: &mut Vec<i64>, len: usize) {
    if at != now {
        dropped_at.resize(len - 1, now);
        dropped_at.push(at);
    }
}

#[cfg(test)]
#[path = "refusals_tests.rs"]
mod refusals_tests;
