//! The history stepper's types: its series handles, its kept rejections, the step sink and the core's read between steps.

use super::*;
use vike_execution::Engine;

/// One order a venue REJECTED during a history run ([`CoreStepper::rejections`]): its client id as the core's key, the
/// history clock when its rejection was delivered, its symbol and the refusal as it travels (an id and its params, put
/// into words only on a screen).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoreRejection {
    pub order_client_id: vike_model::orders::client_id::OrderIdKey,
    pub at: i64,
    pub symbol: Symbol,
    pub error: vike_errors::NestedError,
}

/// What a history run keeps of its rejections (`CoreCold::history_rejections`): the newest of them, as many as the
/// denials it keeps (`CoreSnapshot::denied_orders`), so a run that rejects an order every bar holds a bounded list,
/// and how many it was told, so its record says what it cut ([`CoreStepper::rejections_total`]).
#[derive(Debug, Default)]
pub(crate) struct HistoryRejections {
    /// The newest, in delivery order.
    pub(crate) kept: Vec<CoreRejection>,
    /// Every rejection delivered, those that rolled off included.
    pub(crate) total: u64,
}

/// A series [`CoreStepper::series`] filed: its handle for [`CoreStepper::moment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesId(pub(crate) usize);

/// A trade-count series [`CoreStepper::count_series`] filed: its handle for [`CoreStepper::count_run`] and
/// [`CoreStepper::count_moment`], which carries the series' closes, so a time series' handle can never reach a count
/// door, nor a count one the time doors.
/// The stepper keeps no closes of its own: a field beside the time door's moved its codegen (F0, 2026-12-01: `sim`
/// +10 instr/bar in the bench binary both share).
#[derive(Debug, Clone)]
pub struct CountSeriesId {
    pub(crate) id: usize,
    pub(crate) closes: Arc<Vec<i64>>,
}

/// What [`CoreStepper::run_sampled`] tells after each step of its run. A sink must not panic: told inside a stretch of
/// plain steps, under the fold's panic guard, its panic is taken for the fold's (the core enters its safe state and
/// [`CoreStepper::fault`] names the sink's panic as the fold's), the step is not plain, so it goes through its boundary
/// and the sink is told it AGAIN at the same close; told after a boundary, its panic unwinds out of
/// [`CoreStepper::run_sampled`].
pub trait StepSink<C: ExecutionClient> {
    /// The step that closed at `ts` is folded (its boundary too, when it had one): `read` reads the core as it left it.
    fn step(&mut self, ts: i64, read: CoreRead<'_, C>);
}

/// [`CoreStepper::run`]'s sink: told nothing.
impl<C: ExecutionClient> StepSink<C> for () {
    fn step(&mut self, _ts: i64, _read: CoreRead<'_, C>) {}
}

/// The core between two steps of [`CoreStepper::run_sampled`], read only.
pub struct CoreRead<'a, C: ExecutionClient> {
    pub(crate) core: &'a CoreThread<C>,
}

impl<'a, C: ExecutionClient> CoreRead<'a, C> {
    /// The engine at routing index `i`, as [`CoreStepper::engine`].
    pub fn engine(&self, i: usize) -> &Engine<C> {
        self.core.engine(i)
    }

    /// How many engines the core routes to: `new`'s engine and its extras.
    pub fn engines(&self) -> usize {
        1 + self.core.hot.extra_engines.len()
    }

    /// Mount slot `mount`'s closed-trade ledger, as [`CoreStepper::closed_ledger`] (the one body of both): borrowed for
    /// the core's whole borrow, not this reader's.
    ///
    /// # Panics
    /// When no mount has slot `mount`.
    pub fn closed_ledger(&self, mount: usize) -> Option<&'a vike_trade_ledger::TradeClosedLedger> {
        self.core.hot.mount_closed[mount].as_deref()
    }
}
