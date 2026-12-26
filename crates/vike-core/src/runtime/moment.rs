//! A LIVE MOMENT (decision 0307's step 3): the closed bars of ONE venue that close at ONE instant, whatever their
//! interval, fold together in the simulator's phases (`CoreThread::fold_moment`), as a backtest's moment does
//! (`crate::history::CoreStepper::moment`). Live, the feed hands them one message at a time, so the `Ingest::BarClose`
//! arm ASSEMBLES them here, and a moment is decided once every bar it expects came, or its timeout passed. It replaced
//! decision 0271's shared close: a mount's decision at a close it shares with an input bar waits as its whole moment.
//!
//! The role is three files: this page (its contract, the timeout's default, and the types the core's state holds),
//! `crates/vike-core/src/runtime/hot/moment.rs` (the fold the history stepper's moment door and a live moment
//! share, `fold_moment_held`) and `crates/vike-core/src/runtime/cold/moment.rs` (the live assembly and everything a
//! waiting moment or a held step does: `assemble_bar`, `open_moment`, `release_complete_moments`, `release_moment`,
//! `next_moment_deadline`, `fold_late`, `plan_mounted_series`, `rebuild_set_slots`, `refuse_run_sets`, `hold_steps`,
//! `release_held_steps`, the lines).
//!
//! # What a moment expects
//!
//! A moment `(V, T)` opens at the first bar of venue `V` closing at `T` ([`CoreThread::open_moment`]) and expects:
//!
//! - every other series of `V` a mount hears whose NEXT bar on its grid closes at `T` (`bar_grid::next_bar` of its
//!   newest bar; a moment no bar of the venue opened is no miss, the grid catches up over it), unless it SLEEPS: it
//!   missed more than `vike_model::run_request::gap::MAX_MISSING_BARS_HELD` moments in a row, and is waited for again
//!   from its next bar on. A series a mount TRADES (its own, a declared leg on its venue) is expected before its first
//!   bar too, from the first close on its UTC grid: at boot the first moment waits for every one, as a backtest's
//!   first moment holds them all, and a first bar that missed it is late. At every mount change
//!   [`CoreThread::plan_mounted_series`] turns the assembly on when two of them share a venue, and the next moment
//!   that opens files them all;
//! - the INPUT bar closing at `T` of each mount that hears one of those series or the bar that opened it
//!   (`MountInputs::awaited`, the inputs' own rule), filed into the inputs as it comes (`feed_inputs`).
//!
//! A moment that expects nothing goes at once, in the dispatch of its bar. A series alone on its venue with no input
//! read anywhere does not even assemble: the `Ingest::BarClose` arm folds its bar as before.
//!
//! # While it waits
//!
//! Only its bars wait, held untouched in [`CoreCold::open_moments`], one moment a venue: ticks, fills, commands,
//! timers, other venues' moments and input bars keep flowing. It goes ahead exactly ONCE, at the first of:
//!
//! - its last expected bar or input bar coming: inside that dispatch;
//! - its TIMEOUT (`CoreConfig::moment_timeout_ms`, from the core clock at its first bar) passing: at the drain-loop
//!   boundary ([`CoreThread::release_due_moments`]);
//! - a LATER bar of its venue coming: the open moment goes first, then that bar opens its own
//!   ([`CoreThread::assemble_bar`]);
//! - the core stopping (`teardown`).
//!
//! Each but the first is a TIMEOUT: said once (a WARN and a ring line naming what it waited for) and journaled
//! write-ahead of its fold (`vike_journal::JournalRecord::MomentTimeout`, with its cause). A series it expected and did
//! not get is one miss nearer its sleep, and its bar does not exist for that moment, as a bar missing from a
//! backtest's data does not exist for the backtest's.
//!
//! # A late bar
//!
//! A bar whose moment went ahead without it, or that closed before the moment its venue holds open
//! ([`CoreThread::fold_late`]), folds at once WITHOUT the strategies: P0 to P5, its fills at the open, its history,
//! its closing price, the account checks and the conditionals. It is said once (`LATE BAR`): the decision at its close
//! was taken, and the next one reads it in its history at the index the backtest reads it at; only a strategy whose SET
//! holds it and that has not decided at its close steps on it, below.
//!
//! # A strategy's set (decision 0307 as amended 2026-12-13)
//!
//! A strategy decides only with the newest bar of EVERY series it decides on, its SET: its own series, each declared
//! leg on ANY venue (one named by its account included), at its interval, and each input a venue streams
//! (`InputRead::streamed`). The venue moment above is unchanged and is not widened to a foreign leg: it still holds
//! one venue's bars up to its timeout, then P0 to P5 fold on what came. What waits is the strategy's STEP:
//!
//! - **The hold.** Before a moment folds, [`CoreThread::hold_steps`] visits every slot whose set holds a member
//!   ([`CoreCold::set_slots`], built only for a slot whose set is more than its own series): a slot whose set misses a
//!   bar at the moment's close (a series whose grid, under its market's calendar, `CoreConfig::series_calendar`, owes
//!   a bar closing at or before it; a streamed input that owes one, `MountInputs::owed_at`) is HELD
//!   ([`HeldStep`]). A held slot's step row says `stopped` (`plans.rs`'s `StepHearer`, setting or clearing a hold
//!   moves the plan generation), so the fold's P6 skips it with no line of its own, and its opening orders are refused
//!   at the drain from any lane (`broker_drain.rs`'s `OpeningHold::Awaiting`). A held slot visited at a later close
//!   moves its hold there, an older close skipped: it decides on its set's LAST bars.
//! - **The release.** After every fold, and after an input bar is filed, [`CoreThread::release_held_steps`] steps
//!   every held slot whose set is complete at its close ONCE, over its heard members whose bar closes then (its own,
//!   then its legs on its venue), on one equity, then its close fills (P7).
//! - **A late bar** steps the strategies it completes: every slot whose set holds it is held over its fold and
//!   released after it. A strategy on one series takes no step at it, as before.
//! - **The lines.** `STRATEGY WAITING` once a hold outlives the timeout (a [`TimerKind::StepAwaiting`] armed at its
//!   start, woken like a moment), once a stretch; `STRATEGY RESUMED` when it then steps. Neither is journaled.
//! - **What never waits**: P1 to P5 of every moment, the risk clock, the quote and venue lanes; a strategy on one
//!   series with no streamed input is never held.
//!
//! # Replay, a restart, the cost
//!
//! A moment's release is not journaled: what it decided rides its own `StrategySubmit` records in fold order, and a
//! replay core hears no bar (its boundary reads no clock here: `open_moments` stays empty). A restart forgets an open
//! moment and a held step, as a bar that came while the node was down; the seed brings its bars back into the history. A core whose
//! venues hold one series each and whose mounts read no input folds every bar as before, past one bool
//! (`RARE_ASSEMBLE_MOMENTS`), and its boundary reads one `is_empty()`. A moment costs a walk over the series as it opens, one `Vec` push a
//! bar, and one short thread while it waits ([`WAKE_THREAD`]): never per message. The mounted series are filed by
//! name once per mount change, at the next moment's open; every other open reads one bool for it.

use super::*;

/// **How long a live moment waits for the bars it expects** unless `config.bar_moment_timeout_ms` says otherwise
/// (`CoreConfig::moment_timeout_ms`): 2 s.
///
/// Long enough to cover the normal spread between two closes of one instant: they come over the strategy lane from
/// the same bar keeper, usually milliseconds apart, and a cTrader trendbar closes only when the next period's first
/// snapshot arrives (`crates/bridges/ctrader/src/feed/bar.rs`'s `TrendbarCloses`), the first tick after the close,
/// well under a second on a traded symbol. Short enough that a decision is late by at most a thin slice of the
/// shortest bar a mount trades in practice (2 s of a 1m bar, under 0.06% of a 1h one), and that a lost bar costs one
/// late decision, never a stuck mount.
pub const MOMENT_TIMEOUT_DEFAULT_MS: i64 = 2_000;

/// A closed bar a moment holds: its series' id, the bar, and the bar's quote sides (`BarUpdate::sides`).
pub(super) type HeldBar = (usize, Bar, Option<Box<vike_marketdata::BarSides>>);

/// One live moment waiting for the bars it expects ([`CoreCold::open_moments`]).
#[derive(Debug)]
pub(crate) struct OpenMoment {
    /// Its venue (its series' `CoreSeries::key`'s), and the instant its bars close at.
    pub(super) venue: vike_model::Venue,
    pub(super) close: i64,
    /// The core clock at which its timeout has passed.
    pub(super) deadline: i64,
    /// The bars that came, in arrival order (the fold ranks them).
    pub(super) arrived: Vec<HeldBar>,
    /// The series it expects, each `true` once its bar came.
    pub(super) expected: Vec<(usize, bool)>,
    /// The mounts whose input bar closing at `close` it waits for (`CoreThread::input_awaited`).
    pub(super) input_mounts: Vec<usize>,
}

/// A strategy step HELD for a bar of its set ([`CoreCold::held_steps`], one per slot; the module doc's "A strategy's
/// set").
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeldStep {
    /// The close it steps at once its set is complete: the newest its set was visited at.
    pub(super) close: i64,
    /// The core clock its wait runs from: its moment's first bar's (the fold's own when no moment waited).
    pub(super) since: i64,
    /// How many older closes it moved past without a step.
    pub(super) skipped: usize,
    /// `STRATEGY WAITING` was said (its stretch's once), so `STRATEGY RESUMED` is said when it steps.
    pub(super) said: bool,
    /// Its [`TimerKind::StepAwaiting`] was armed.
    pub(super) armed: bool,
}

#[cfg(test)]
impl HeldStep {
    /// A hold at `close` from `since`, its timer armed and its line not said yet: one `hold_steps` filed (white-box tests).
    pub(crate) fn unsaid(close: i64, since: i64) -> Self {
        Self { close, since, skipped: 0, said: false, armed: true }
    }
}
