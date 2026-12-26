//! `BudgetLine` — ONE counter: a [`BudgetCeiling`], its [`BudgetSplit`], the two sliding windows that count against
//! it, and the would-throttle detector's warn state. A pure state machine: every method takes
//! `now`, none reads a clock, none logs (the caller logs when [`BudgetObservation::announce`] says to).

use std::time::{Duration, Instant};

use serde::Serialize;
use vike_venues::BudgetClass;

use super::ceiling::{BudgetCeiling, BudgetCeilingAxis};
use super::key::BudgetKey;
use super::mode::{BudgetAdmission, BudgetMode};
use super::reserve::{self, BudgetSplit};
use super::window::SlidingWindow;

/// What [`BudgetLine::spend`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetObservation {
    /// The request, judged against the split, exceeds what its class may draw: under
    /// [`BudgetMode::Enforce`] it would be refused, and in [`BudgetMode::Shadow`] it WOULD have been.
    pub over: bool,
    /// The caller should WARN now: the request is over and no warning has been announced for this
    /// line in the last window or the last [`WARN_EVERY`], whichever is longer. ONE warning per line per
    /// that span, whatever the request rate.
    pub announce: bool,
    /// The over-requests the announcement sums up: every one since the line's previous announcement, this
    /// one included (0 when it does not announce). The counters ([`BudgetLineSnapshot::would_throttle`]) are
    /// exact whatever is announced.
    pub over_since_warned: u64,
    /// What the mode decided: [`BudgetAdmission::Admit`] always in shadow mode.
    pub admission: BudgetAdmission,
}

/// One line's counters as a value a status verb can serialise. Taken at an instant: the `*_used`
/// figures are the window's sum as of the snapshot's `now`, so an idle line reads zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BudgetLineSnapshot {
    /// Whose budget this is.
    pub key: BudgetKey,
    /// Which meter of the venue's row.
    pub axis: BudgetCeilingAxis,
    /// The window length, in milliseconds.
    pub window_ms: u64,
    /// The venue's published cap per window, or `None` when the venue publishes none.
    pub published: Option<u64>,
    /// The cap this line judges against (a margin under `published` where there is one).
    pub admitted: u64,
    /// The part of `admitted` only orders draw first.
    pub order_reserve: u64,
    /// The part every class draws.
    pub shared_pool: u64,
    /// Units spent from the order reserve inside the window.
    pub order_used: u64,
    /// Units spent from the shared pool inside the window (an order's overflow included).
    pub shared_used: u64,
    /// Units counted since the daemon started (a refused request is not counted).
    pub counted: u64,
    /// Requests since the daemon started that were judged over their split.
    pub would_throttle: u64,
}

/// The shortest span between two would-throttle warnings of one line: a line whose window is shorter (bybit's order
/// meter, 9 per 1 s) is crossed every few seconds by a busy maker, and a warning per window was ~3,000 lines a day
/// (the CI box, 2026-11-24). Each warning carries the count it sums up ([`BudgetObservation::over_since_warned`]).
pub const WARN_EVERY: Duration = Duration::from_secs(60);

/// See the module doc.
#[derive(Debug, Clone)]
pub struct BudgetLine {
    ceiling: BudgetCeiling,
    split: BudgetSplit,
    order: SlidingWindow,
    shared: SlidingWindow,
    counted: u64,
    would_throttle: u64,
    warned_at: Option<Instant>,
    /// [`Self::would_throttle`] at the last announcement.
    warned_over: u64,
}

impl BudgetLine {
    /// A line over `ceiling`, split by the axis's order share ([`BudgetCeilingAxis::order_share_percent`]) of the
    /// cap the line judges against (`ceiling.admitted`).
    #[must_use]
    pub fn new(ceiling: BudgetCeiling) -> Self {
        let split = reserve::split(ceiling.admitted, ceiling.axis.order_share_percent());
        Self {
            ceiling,
            split,
            order: SlidingWindow::new(ceiling.window),
            shared: SlidingWindow::new(ceiling.window),
            counted: 0,
            would_throttle: 0,
            warned_at: None,
            warned_over: 0,
        }
    }

    /// The ceiling this line follows.
    #[must_use]
    pub fn ceiling(&self) -> &BudgetCeiling {
        &self.ceiling
    }

    /// Spend `cost` units of `class` at `now`.
    ///
    /// An [`BudgetClass::Order`] request draws the order reserve first and the shared pool only for the
    /// rest; every other class draws the pool alone. The request is OVER when the pool part would
    /// push the pool past its size — an order that fits the reserve is never over, however busy the
    /// pool is. Under [`BudgetMode::Shadow`] the request is counted whatever it is judged; under
    /// [`BudgetMode::Enforce`] an over request is refused and NOT counted.
    pub fn spend(
        &mut self,
        class: BudgetClass,
        cost: u64,
        now: Instant,
        mode: BudgetMode,
    ) -> BudgetObservation {
        let order_used = self.order.used(now);
        let shared_used = self.shared.used(now);
        let (from_reserve, from_pool) = if class.draws_order_reserve() {
            let from_reserve = cost.min(self.split.order_reserve.saturating_sub(order_used));
            (from_reserve, cost - from_reserve)
        } else {
            (0, cost)
        };
        let over = from_pool > 0 && shared_used.saturating_add(from_pool) > self.split.shared_pool;
        let admission = if over && mode == BudgetMode::Enforce {
            BudgetAdmission::Refuse
        } else {
            BudgetAdmission::Admit
        };
        if admission == BudgetAdmission::Admit {
            self.order.add(now, from_reserve);
            self.shared.add(now, from_pool);
            self.counted = self.counted.saturating_add(cost);
        }
        if over {
            self.would_throttle = self.would_throttle.saturating_add(1);
        }
        let announce = over && self.warn_due(now);
        let over_since_warned = if announce {
            let since = self.would_throttle.saturating_sub(self.warned_over);
            self.warned_over = self.would_throttle;
            since
        } else {
            0
        };
        BudgetObservation { over, announce, over_since_warned, admission }
    }

    /// Is a warning due at `now` — none announced yet, or the last one a whole window ago and at least
    /// [`WARN_EVERY`]? Marks `now` as announced when it is.
    fn warn_due(&mut self, now: Instant) -> bool {
        let due = match self.warned_at {
            None => true,
            Some(at) => now.saturating_duration_since(at) >= self.ceiling.window.max(WARN_EVERY),
        };
        if due {
            self.warned_at = Some(now);
        }
        due
    }

    /// This line's counters as of `now`, labelled with its `key`.
    pub fn snapshot(&mut self, key: &BudgetKey, now: Instant) -> BudgetLineSnapshot {
        BudgetLineSnapshot {
            key: *key,
            axis: self.ceiling.axis,
            window_ms: u64::try_from(self.ceiling.window.as_millis()).unwrap_or(u64::MAX),
            published: self.ceiling.published,
            admitted: self.ceiling.admitted,
            order_reserve: self.split.order_reserve,
            shared_pool: self.split.shared_pool,
            order_used: self.order.used(now),
            shared_used: self.shared.used(now),
            counted: self.counted,
            would_throttle: self.would_throttle,
        }
    }
}
