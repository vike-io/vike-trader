//! A LIVE MOMENT (decision 0307's step 3): the closed bars of ONE venue that close at ONE instant, whatever their
//! interval, fold together in the simulator's phases (`CoreThread::fold_moment`), as a backtest's moment does
//! (`crate::history::CoreStepper::moment`). Live, the feed hands them one message at a time, so the `Ingest::BarClose`
//! arm ASSEMBLES them here, and a moment is decided once every bar it expects came, or its timeout passed. It replaced
//! decision 0271's shared close: a mount's decision at a close it shares with an input bar waits as its whole moment.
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

use std::borrow::Cow;

use super::*;
use vike_journal::MomentTimeoutCause;
use vike_marketdata::interval::bar_close;
use vike_model::run_request::gap::MAX_MISSING_BARS_HELD;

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

/// The name of the thread that wakes a core at a waiting moment's timeout (at most 15 bytes).
const WAKE_THREAD: &str = "th-core-moment";

/// How much later than the timeout the wake lands, so the boundary's clock is past the deadline when it comes.
const WAKE_SLACK_MS: u64 = 5;

/// A closed bar a moment holds: its series' id, the bar, and the bar's quote sides (`BarUpdate::sides`).
type HeldBar = (usize, Bar, Option<Box<vike_marketdata::BarSides>>);

/// One live moment waiting for the bars it expects ([`CoreCold::open_moments`]).
#[derive(Debug)]
pub(crate) struct OpenMoment {
    /// Its venue (its series' `CoreSeries::key`'s), and the instant its bars close at.
    venue: vike_model::Venue,
    close: i64,
    /// The core clock at which its timeout has passed.
    deadline: i64,
    /// The bars that came, in arrival order (the fold ranks them).
    arrived: Vec<HeldBar>,
    /// The series it expects, each `true` once its bar came.
    expected: Vec<(usize, bool)>,
    /// The mounts whose input bar closing at `close` it waits for (`CoreThread::input_awaited`).
    input_mounts: Vec<usize>,
}

/// A strategy step HELD for a bar of its set ([`CoreCold::held_steps`], one per slot; the module doc's "A strategy's
/// set").
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeldStep {
    /// The close it steps at once its set is complete: the newest its set was visited at.
    pub(super) close: i64,
    /// The core clock its wait runs from: its moment's first bar's (the fold's own when no moment waited).
    since: i64,
    /// How many older closes it moved past without a step.
    pub(super) skipped: usize,
    /// `STRATEGY WAITING` was said (its stretch's once), so `STRATEGY RESUMED` is said when it steps.
    said: bool,
    /// Its [`TimerKind::StepAwaiting`] was armed.
    armed: bool,
}

#[cfg(test)]
impl HeldStep {
    /// A hold at `close` from `since`, its timer armed and its line not said yet: one `hold_steps` filed (white-box tests).
    pub(crate) fn unsaid(close: i64, since: i64) -> Self {
        Self { close, since, skipped: 0, said: false, armed: true }
    }
}

/// The series `key` as a note's list item ([`NoteCoreItem::Series`]).
fn series_item(key: &SeriesKey) -> NoteCoreItem {
    NoteCoreItem::Series {
        venue: key.instrument.venue,
        symbol: key.instrument.symbol,
        interval: key.interval,
    }
}

/// The series `key` as [`CoreThread::refuse_run_sets`]'s panic names it (none: no word). A plain function: the words
/// are built once in this crate, outside the core's generic code.
#[cold]
#[inline(never)]
fn series_word(key: Option<&SeriesKey>) -> String {
    key.map_or_else(String::new, |key| {
        format!("{}:{}:{}", key.instrument.venue, key.instrument.symbol, key.interval)
    })
}

/// What a strategy's set misses at a close ([`CoreThread::set_misses`]): a series, by its place in the set's row
/// (`CoreThread::set_series_of`), or an input, by its index in the mount's inputs.
enum SetMiss {
    Series(usize),
    Input(usize),
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **Assemble series `id`'s closed `bar`** (its quote `sides`) into its venue's moment, the `Ingest::BarClose` arm's
    /// for a bar that may share its close (the module doc): it joins the moment open at its close, lets a moment open
    /// at an earlier close go first, folds late when its moment went ahead without it, or opens its own. Then any
    /// moment nothing is missing from goes, inside this dispatch.
    #[cold]
    #[inline(never)]
    pub(crate) fn assemble_bar(
        &mut self,
        id: usize,
        bar: Bar,
        sides: Option<Box<vike_marketdata::BarSides>>,
    ) {
        // any bar of a series, on time or late, wakes it: the next moment expects the bar after this one
        let state = self.moment_series_of(id);
        let missed = state.1;
        (state.0, state.1) = (0, 0);
        let (venue, bar_ms) = (self.hot.bars[id].key.venue, self.hot.bars[id].bar_ms);
        if bar_ms <= 0 {
            // a series with no bar length closes at no instant another could share: its moment alone
            self.fold_held(vec![(id, bar, sides)], true, None);
        } else {
            let close = bar_close(bar.timestamp, bar_ms);
            let open = self.cold.open_moments.iter().position(|m| m.venue == venue);
            match open.map(|k| (k, self.cold.open_moments[k].close)) {
                Some((k, at)) if close == at => self.join_moment(k, id, bar, sides),
                Some((_, at)) if close < at => self.fold_late(id, bar, sides),
                open => {
                    if let Some((k, _)) = open {
                        // a later bar of the venue: the moment open before it goes first
                        let now = self.hot.engine.now_ms;
                        self.release_moment(k, Some((MomentTimeoutCause::Superseded, now)));
                    }
                    // a series' FIRST bar is late only when a moment waited for it and went ahead without it (at
                    // boot); one no moment waited for opens its own
                    let waited = missed > 0 || self.hot.bars[id].closed.last().is_some();
                    if waited && close <= self.venue_closed_through(venue) {
                        self.fold_late(id, bar, sides);
                    } else {
                        self.open_moment(id, venue, close, bar, sides);
                    }
                }
            }
        }
        self.release_complete_moments();
    }

    /// The latest close any series of `venue` holds a bar to: a bar closing then or before belongs to a moment that
    /// went ahead (or is a re-close or a stale bar of its own series, P0's).
    fn venue_closed_through(&self, venue: vike_model::Venue) -> i64 {
        self.hot
            .bars
            .values()
            .filter(|s| s.key.venue == venue && s.bar_ms > 0)
            .filter_map(|s| s.closed.last().map(|b| bar_close(b.timestamp, s.bar_ms)))
            .max()
            .unwrap_or(i64::MIN)
    }

    /// File series `id`'s `bar` into every mount input that reads the series as it comes, so a moment waiting for it
    /// as an input sees it came; its fold's P0 files it again, which replaces it with itself.
    fn feed_arrival(&mut self, id: usize, bar: &Bar) {
        if self.cold.inputs.keys.is_empty() {
            return;
        }
        let Some((&key, _)) = self.hot.bars.get_index(id) else { return };
        self.feed_inputs(&key, std::slice::from_ref(bar));
    }

    /// Series `id`'s `bar` joins open moment `k`: the newer bar of a window that closes again while it waits.
    fn join_moment(
        &mut self,
        k: usize,
        id: usize,
        bar: Bar,
        sides: Option<Box<vike_marketdata::BarSides>>,
    ) {
        self.feed_arrival(id, &bar);
        let m = &mut self.cold.open_moments.as_mut_slice()[k];
        match m.arrived.iter_mut().find(|held| held.0 == id) {
            Some(held) => *held = (id, bar, sides),
            None => m.arrived.push((id, bar, sides)),
        }
        if let Some(e) = m.expected.iter_mut().find(|e| e.0 == id) {
            e.1 = true;
        }
    }

    /// **Open the moment of venue `venue` closing at `close`** at series `id`'s `bar`: what it expects (the module
    /// doc), and either its fold now, when it expects nothing, or its wait, its timeout running from this dispatch's
    /// clock; a core spawned by `spawn_core` asks for a wake at its end.
    fn open_moment(
        &mut self,
        id: usize,
        venue: vike_model::Venue,
        close: i64,
        bar: Bar,
        sides: Option<Box<vike_marketdata::BarSides>>,
    ) {
        self.feed_arrival(id, &bar);
        if !self.cold.mounted_filed {
            self.file_mounted_series();
        }
        let expected = self.expected_series(id, venue, close);
        let input_mounts = self.awaited_input_mounts(id, &expected, close);
        if expected.is_empty() && input_mounts.is_empty() {
            let now = self.hot.engine.now_ms;
            self.fold_held(vec![(id, bar, sides)], true, Some(now));
            return;
        }
        // it waits: an order placed from now on must not fill on a bar that closed before it (the moments spec's
        // §3.8), so the venue's paper books hear the close (`ExecutionClient::bars_closed`)
        if self.hot.any_paper_engine {
            self.tell_paper_bars_closed(id, close);
        }
        let timeout = self.hot.config.moment_timeout_ms;
        let deadline = self.hot.engine.now_ms.saturating_add(timeout);
        let arrived = vec![(id, bar, sides)];
        let moment = OpenMoment { venue, close, deadline, arrived, expected, input_mounts };
        self.cold.open_moments.with(&mut self.rare, |open| open.push(moment));
        self.ask_wake(timeout);
    }

    /// A wake of this core `after_ms` from now (plus [`WAKE_SLACK_MS`]), so an idle core reaches its boundary then: one
    /// short [`WAKE_THREAD`], on a core spawned by `spawn_core` (`CoreCold::self_wake`); none on any other.
    fn ask_wake(&self, after_ms: i64) {
        if let Some(wake) = self.cold.self_wake.clone() {
            let sleep = std::time::Duration::from_millis(after_ms.unsigned_abs() + WAKE_SLACK_MS);
            // A thread that cannot start costs the wake only: the next message reaches the boundary.
            let _ = std::thread::Builder::new().name(WAKE_THREAD.into()).spawn(move || {
                std::thread::sleep(sleep);
                if let Some(tx) = wake.upgrade() {
                    // Full = the core is busy, so it reaches the boundary anyway; Closed = shutting down.
                    let _ = tx.try_send(Ingest::Watchdog);
                }
            });
        }
    }

    /// Tell every stated `paper` engine of series `id`'s venue that its bars closing at `close` arrived and wait
    /// (`ExecutionClient::bars_closed`): an order its book takes from now on waits for a bar that opened at or after
    /// `close`. The engines a closed bar of the series reaches (`series_route`), as P1 hands them the bar.
    #[cold]
    fn tell_paper_bars_closed(&mut self, id: usize, close: i64) {
        let (primary, engines) = self.series_route(id);
        let single = if self.rare & RARE_MULTI_ACCOUNT != 0 { None } else { primary };
        for engine_index in single.into_iter().chain(engines) {
            let engine = self.engine_mut(engine_index);
            if engine.stated_tier() == Some(vike_model::AccountTier::Paper) {
                engine.client.bars_closed(close);
            }
        }
    }

    /// The series mount `slot` (`m`) trades, each its venue and symbol, at its interval: its own, then each declared
    /// leg at its own venue (`mount_hears`' bar rule hears every one on the mount's venue; a leg on another venue is
    /// that venue's series, a member of the mount's SET: the module doc).
    fn traded_series<'a>(
        &'a self,
        slot: usize,
        m: &'a Mount,
    ) -> impl Iterator<Item = (vike_model::Venue, &'a String)> {
        let legs = self.hot.mount_symbols.get(slot).into_iter().flatten();
        let legs = legs.map(move |l| (l.venue.unwrap_or(m.venue), &l.symbol));
        std::iter::once((m.venue, &m.symbol)).chain(legs)
    }

    /// **At every mount change** (cold, `rebuild_mount_numbers`): when two series the mounts trade share a venue,
    /// they may close at one instant before either's first bar, so live bars assemble moments from then on, and so do
    /// they for a mount with a leg on another venue, whose step waits for that leg's bar (the module doc's "A
    /// strategy's set"); and the next moment that opens files every series they trade
    /// ([`Self::file_mounted_series`]). Compares no text unless two mounts share a venue, and allocates nothing.
    #[cold]
    pub(crate) fn plan_mounted_series(&mut self) {
        self.cold.mounted_filed = false;
        let mounts =
            || self.hot.mounts.iter().enumerate().filter_map(|(i, m)| Some((i, m.as_deref()?)));
        let shared = mounts().any(|(i, m)| {
            self.traded_series(i, m)
                .skip(1)
                .any(|(venue, leg)| venue != m.venue || *leg != m.symbol)
                || mounts().take_while(|&(j, _)| j < i).any(|(j, o)| {
                    o.venue == m.venue
                        && (o.symbol != m.symbol
                            || self.mount_interval(j) != self.mount_interval(i))
                })
        });
        if shared {
            self.rare |= RARE_ASSEMBLE_MOMENTS;
        }
    }

    /// File every series a mount trades, by name, a leg on another venue included, at the first moment that opens
    /// after a mount change ([`CoreCold::mounted_filed`]), so it expects the ones no bar filed yet and a strategy's set
    /// holds a leg with no bar yet (its step waits for it); a filed one keeps its id. A core that never opens a moment
    /// (a history stepper, a replay) never files them.
    #[cold]
    #[inline(never)]
    fn file_mounted_series(&mut self) {
        self.cold.mounted_filed = true;
        let mut keys: Vec<SeriesKey> = Vec::new();
        for (slot, m) in self.hot.mounts.iter().enumerate() {
            let Some(m) = m.as_deref() else { continue };
            // a mount whose interval word no `BarInterval` reads hears no bar (`MountHeard`): nothing to expect
            let Some(interval) = self.mount_interval(slot) else {
                continue;
            };
            let traded = self.traded_series(slot, m);
            keys.extend(traded.map(|(venue, s)| SeriesKey {
                instrument: vike_model::InstrumentKey {
                    venue,
                    symbol: vike_marketdata::Symbol::new(s),
                },
                interval,
            }));
        }
        for key in keys {
            self.series_id(key);
        }
    }

    /// The series the moment of `venue` closing at `close`, opened by series `id`, expects: every other series of the
    /// venue a mount hears, awake, whose next bar on its grid closes then; one with no bar yet from the first close on
    /// its UTC grid. Each one's next close is kept as its grid caught up.
    fn expected_series(
        &mut self,
        id: usize,
        venue: vike_model::Venue,
        close: i64,
    ) -> Vec<(usize, bool)> {
        let mut expected = Vec::new();
        for s in 0..self.hot.bars.len() {
            let (moment_next, missed, _) = *self.moment_series_of(s);
            let series = &self.hot.bars[s];
            if s == id
                || series.key.venue != venue
                || series.bar_ms <= 0
                || missed > MAX_MISSING_BARS_HELD
            {
                continue;
            }
            let bar_ms = series.bar_ms;
            // a series with no bar yet (at boot) starts at the grid's origin, caught up to this close below
            let last = series.closed.last().map(|b| b.timestamp);
            let grid = last.map_or(0, |last| super::bar_grid::next_bar(last, bar_ms, None).1);
            let mut next = grid.max(moment_next);
            if next < close {
                // the moments no bar of its venue opened are no miss: its grid catches up over them
                next = next
                    .saturating_add((close - next).saturating_add(bar_ms - 1) / bar_ms * bar_ms);
            }
            self.moment_series_of(s).0 = next;
            if next == close && self.bar_hearer(s, 0).is_some() {
                expected.push((s, false));
            }
        }
        expected
    }

    /// The mounts the moment closing at `close` waits for an input bar of: each mount that hears series `id` or an
    /// `expected` one and whose input's next bar closes then (`MountInputs::awaited`). None while no mount reads one.
    fn awaited_input_mounts(
        &mut self,
        id: usize,
        expected: &[(usize, bool)],
        close: i64,
    ) -> Vec<usize> {
        let mut mounts = Vec::new();
        if self.cold.inputs.keys.is_empty() {
            return mounts;
        }
        for s in std::iter::once(id).chain(expected.iter().map(|e| e.0)) {
            let mut k = 0;
            while let Some(m) = self.bar_hearer(s, k) {
                k += 1;
                if !mounts.contains(&m) && self.input_awaited(m, close).is_some() {
                    mounts.push(m);
                }
            }
        }
        mounts
    }

    /// Release every open moment nothing is missing from any more: its expected bars came and its mounts' inputs were
    /// filed. Inside the dispatch that brought the last. One bit (`RARE_OPEN_MOMENTS`) while none is open.
    #[inline]
    pub(crate) fn release_complete_moments(&mut self) {
        if self.rare & RARE_OPEN_MOMENTS != 0 {
            self.release_complete_moments_now();
        }
    }

    /// [`Self::release_complete_moments`] while a moment is open.
    #[cold]
    #[inline(never)]
    fn release_complete_moments_now(&mut self) {
        // a moment's fold may file the input bar another waits for: look again after each
        while let Some(k) = (0..self.cold.open_moments.len()).find(|&k| self.moment_complete(k)) {
            self.release_moment(k, None);
        }
    }

    /// Whether open moment `k` misses nothing: every series it expects came, and every mount it waits for has its
    /// input's bar closing then.
    fn moment_complete(&self, k: usize) -> bool {
        let m = &self.cold.open_moments[k];
        m.expected.iter().all(|e| e.1)
            && m.input_mounts.iter().all(|&mount| self.input_awaited(mount, m.close).is_none())
    }

    /// **The boundary's release** (`run_loop.rs`, behind `RARE_OPEN_MOMENTS`): every open moment whose timeout
    /// passed at `now` goes, its timeout said and journaled first at `now`. Guarded like a message
    /// (`fold_guarded`): a strategy's panic here puts the core in its safe state, never past the thread.
    pub(crate) fn release_due_moments(&mut self, now: i64) {
        self.fold_guarded(|core| {
            while let Some(k) = core.cold.open_moments.iter().position(|m| m.deadline <= now) {
                core.release_moment(k, Some((MomentTimeoutCause::Deadline, now)));
            }
            core.release_complete_moments();
        });
    }

    /// Every open moment goes as the core stops (`teardown`): its bars came, so they fold, said as a timeout first.
    pub(crate) fn release_open_moments_at_shutdown(&mut self) {
        let now = self.hot.engine.now_ms;
        while !self.cold.open_moments.is_empty() {
            self.release_moment(0, Some((MomentTimeoutCause::Shutdown, now)));
        }
    }

    /// The core clock at which the first open moment's timeout passes, `None` while none is open: the history
    /// stepper's wake (`crate::history::CoreStepper::next_deadline`), where a live core's is [`WAKE_THREAD`].
    pub(crate) fn next_moment_deadline(&self) -> Option<i64> {
        self.cold.open_moments.iter().map(|m| m.deadline).min()
    }

    /// **Release open moment `k`**: a `timeout` first said and journaled (its cause and its clock), then each series
    /// it expected and did not get one miss on (its next expected bar the one after), then ONE fold of the bars that
    /// came, ranked by the fold.
    fn release_moment(&mut self, k: usize, timeout: Option<(MomentTimeoutCause, i64)>) {
        let m = self.cold.open_moments.with(&mut self.rare, |open| open.remove(k));
        if let Some((cause, now)) = timeout {
            self.say_moment_timeout(&m, cause, now);
        }
        for &(s, came) in &m.expected {
            if !came {
                let next = m.close.saturating_add(self.hot.bars[s].bar_ms);
                let state = self.moment_series_of(s);
                (state.0, state.1) = (next, state.1.saturating_add(1));
            }
        }
        // a step it holds waits from its first bar's clock
        let since = m.deadline.saturating_sub(self.hot.config.moment_timeout_ms);
        self.fold_held(m.arrived, true, Some(since));
    }

    /// Series `id`'s moment state ([`CoreCold::moment_series`]), the table grown to hold it.
    fn moment_series_of(&mut self, id: usize) -> &mut (i64, u8, i64) {
        if self.cold.moment_series.len() <= id {
            self.cold.moment_series.resize(id + 1, (0, 0, 0));
        }
        &mut self.cold.moment_series[id]
    }

    /// Fold `held` as ONE moment, its strategies stepping when `steps`: `fold_moment` whatever the number of bars, so
    /// `fold_moment_one` keeps its two callers (the `Ingest::BarClose` arm's bar alone, the stepper's one-series
    /// moment) and its code. With `since` (the clock a step it holds waits from), the strategies' sets are asked
    /// around it ([`Self::fold_moment_held`]); `None` for a bar that closes at no instant.
    fn fold_held(&mut self, mut held: Vec<HeldBar>, steps: bool, since: Option<i64>) {
        let close = held.first().map(|h| h.1.timestamp.saturating_add(self.hot.bars[h.0].bar_ms));
        let sides: Vec<_> = held.iter_mut().map(|h| h.2.take()).collect();
        let mut bars: Vec<MomentBar<'_>> = held
            .into_iter()
            .zip(&sides)
            .map(|((id, bar, _), sides)| {
                MomentBar::new(id, Some(Cow::Owned(bar)), sides.as_deref())
            })
            .collect();
        // an earlier moment of this dispatch kept its step's equity for its deliveries: this one's closing prices come
        // first, which that equity's key does not count (`CoreThread::kept_step_equity`)
        self.hot.step_equity = None;
        self.fold_moment_held(&mut bars, steps, close.zip(since));
    }

    /// **A moment's fold with the strategies' sets asked around it** (the module doc's "A strategy's set"), `hold` its
    /// close and the clock a step it holds waits from: every slot whose set holds a member is held first when its set
    /// misses a bar at that close (when the moment does not step, a LATE bar's, every one: the release below steps the
    /// ones it completes), the moment folds ([`Self::fold_moment`]), then every held step whose set is complete steps
    /// and the rest are armed for their line. A live moment's ([`Self::fold_held`]) and the history stepper's moment
    /// door's (`crate::history::CoreStepper::moment`). One `is_empty` read on a core no such slot is on.
    #[inline(never)]
    pub(crate) fn fold_moment_held(
        &mut self,
        bars: &mut [MomentBar<'_>],
        steps: bool,
        hold: Option<(i64, i64)>,
    ) {
        if let Some((close, since)) = hold
            && !self.cold.set_slots.is_empty()
        {
            let ids: Vec<usize> = bars.iter().map(|b| b.id).collect();
            self.hold_steps(&ids, close, since, !steps);
        }
        self.fold_moment(bars, steps);
        if !self.cold.held_steps.is_empty() {
            self.release_held_steps();
            self.arm_held_waits();
        }
    }

    /// **A LATE bar**: series `id`'s `bar`, whose moment went ahead without it or which closed before the moment its
    /// venue holds open, folds now as a moment of its own WITHOUT the strategies (P0 to P5), and then steps every
    /// strategy whose set holds it and is complete at its close (the module doc's "A strategy's set"). Said once when
    /// it is new to its series; a re-close or a stale bar is P0's, silent as ever, and steps nothing.
    fn fold_late(&mut self, id: usize, bar: Bar, sides: Option<Box<vike_marketdata::BarSides>>) {
        let new = self.hot.bars[id].closed.last().is_none_or(|last| bar.timestamp > last.timestamp);
        if new {
            self.say_late_bar(id, &bar);
        }
        let now = self.hot.engine.now_ms;
        self.fold_held(vec![(id, bar, sides)], false, new.then_some(now));
    }

    /// Say ONCE that moment `m` goes ahead without what it waited for (a WARN, a ring line), journaled write-ahead of
    /// its fold (`MomentTimeout`, at `now`).
    #[cold]
    fn say_moment_timeout(&mut self, m: &OpenMoment, cause: MomentTimeoutCause, now: i64) {
        let series: Vec<SeriesKey> = m
            .expected
            .iter()
            .filter(|e| !e.1)
            .filter_map(|e| self.hot.bars.get_index(e.0))
            .map(|(key, _)| *key)
            .collect();
        // `input_mounts` holds a mount once and a mount awaits one input: each (mount, input) pair is unique before
        // it is named, so no name is compared
        let inputs: Vec<(MountId, compact_str::CompactString)> = m
            .input_mounts
            .iter()
            .filter_map(|&mount| {
                let k = self.input_awaited(mount, m.close)?;
                Some((self.hot.mount_ids.slot(mount), self.input_name(mount, k).into()))
            })
            .collect();
        if let Some(j) = self.cold.journal.get_mut() {
            j.append_moment_timeout(now, m.venue, m.close, &series, &inputs, cause)
                .expect("journal append");
            self.cold.journaled_since_snap += 1;
        }
        // each a typed item, written in its backticks as the line always wrote them; past
        // `vike_errors::MAX_LIST_ITEMS` the list says `…` for the rest
        let missing = NoteCoreItem::list(
            series
                .iter()
                .map(series_item)
                .chain(
                    inputs.iter().map(|(_, name)| NoteCoreItem::Named { name: name.to_string() }),
                )
                .collect(),
        );
        tracing::warn!(
            target: "vike_core::core",
            venue = m.venue.word(),
            close_ms = m.close,
            missing = %missing,
            cause = cause.word(),
            "MOMENT TIMEOUT: the moment's decision goes ahead without the bars it waited for (decision 0307)"
        );
        let (venue, close) = (m.venue, m.close);
        self.say_data(match cause {
            MomentTimeoutCause::Deadline => {
                let timeout_ms = self.hot.config.moment_timeout_ms;
                NoteCoreData::MomentDeadline { venue, close, missing, timeout_ms }
            }
            MomentTimeoutCause::Superseded => {
                NoteCoreData::MomentSuperseded { venue, close, missing }
            }
            MomentTimeoutCause::Shutdown => NoteCoreData::MomentShutdown { venue, close, missing },
        });
    }

    /// Say ONCE that series `id`'s `bar` came after its moment went ahead (a WARN, a ring line).
    #[cold]
    fn say_late_bar(&mut self, id: usize, bar: &Bar) {
        let Some((key, series)) = self.hot.bars.get_index(id) else { return };
        let (venue, symbol, interval) = (key.instrument.venue, key.instrument.symbol, key.interval);
        let close = bar_close(bar.timestamp, series.bar_ms);
        let late_ms = self.hot.engine.now_ms.saturating_sub(close);
        tracing::warn!(
            target: "vike_core::core",
            series = %format_args!("{venue}:{symbol}:{interval}"),
            close_ms = close,
            late_ms,
            "LATE BAR: the bar came after its moment went ahead; it folds, and only a strategy still waiting for it \
             decides on it (decision 0307)"
        );
        self.say_data(NoteCoreData::LateBar { venue, symbol, interval, close, late_ms });
    }

    /// **[`CoreCold::set_slots`] from the mounts as they stand** (cold: `rebuild_mount_numbers` at every mount change,
    /// and a filing that resolved a set's series): per series id, the slots whose set holds it, for each slot whose set
    /// is more than its own series (a declared leg, a streamed input). A held slot no set holds any more (unmounted,
    /// remounted without its legs) drops its hold, so unmounting is the way out of a wait.
    #[cold]
    #[inline(never)]
    pub(crate) fn rebuild_set_slots(&mut self) {
        let mut index: Vec<Vec<usize>> = Vec::new();
        for slot in 0..self.hot.mounts.len() {
            if self.hot.mounts[slot].is_none() {
                continue;
            }
            let legs = self.hot.mount_symbols.get(slot).is_some_and(|legs| !legs.is_empty());
            let streams = self.cold.inputs.slot(slot);
            if !legs && !streams.is_some_and(MountInputs::streams) {
                continue;
            }
            for id in self.set_series_of(slot).into_iter().flatten() {
                if index.len() <= id {
                    index.resize_with(id + 1, Vec::new);
                }
                if !index[id].contains(&slot) {
                    index[id].push(slot);
                }
            }
        }
        let (kept, dropped): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cold.held_steps)
            .into_iter()
            .partition(|&(slot, _)| index.iter().any(|slots| slots.contains(&slot)));
        self.cold.held_steps = kept;
        self.cold.set_slots = index;
        for &(slot, _) in &dropped {
            if let Some(p) = self.hot.mount_policy.get_mut(slot) {
                p.awaiting = false;
            }
        }
        if !dropped.is_empty() {
            self.move_plans();
        }
    }

    /// **A history run's refusal of a set it does not step** (`crate::history::CoreStepper::run`, once at its start): a
    /// run's members all have a bar at every step, so a strategy whose set is made of members is complete at each and
    /// the run holds no step; a mount that hears a member and decides on a series the run does not step (a declared leg
    /// on any venue) is refused, as a backtest refuses ragged series at load.
    ///
    /// # Panics
    /// On such a mount, naming it and the series.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse_run_sets(&mut self, members: &[usize]) {
        for &id in members {
            let mut k = 0;
            while let Some(slot) = self.bar_hearer(id, k) {
                k += 1;
                if self.hot.mounts[slot].is_none()
                    || !self.cold.set_slots.iter().any(|s| s.contains(&slot))
                {
                    continue;
                }
                let keys = self.set_keys_of(slot);
                for (place, entry) in self.set_series_of(slot).into_iter().enumerate() {
                    assert!(
                        entry.is_some_and(|s| members.contains(&s)),
                        "a history run steps every series its mounts decide on: mount `{}` decides on `{}`, which \
                         the run does not step",
                        self.hot.mount_ids.slot(slot),
                        series_word(keys.get(place))
                    );
                }
            }
        }
    }

    /// Series `id`'s market calendar ([`CoreCold::series_calendars`]): asked of `CoreConfig::series_calendar` once,
    /// then kept. `None`: a market open every minute, or a core with no hook.
    fn series_calendar(&mut self, id: usize) -> Option<vike_venues::SessionCalendar> {
        if let Some(Some(known)) = self.cold.series_calendars.get(id) {
            return *known;
        }
        let key = *self.hot.bars.get_index(id)?.0;
        let calendar = self.hot.config.series_calendar.as_mut().and_then(|ask| ask(key));
        if self.cold.series_calendars.len() <= id {
            self.cold.series_calendars.resize(id + 1, None);
        }
        self.cold.series_calendars[id] = Some(calendar);
        calendar
    }

    /// **What mount `slot`'s set misses at close `close`** (the module doc's "A strategy's set"), each series of its
    /// row whose grid (`bar_grid::next_bar` of its newest bar, under its market's calendar) owes a bar closing at or
    /// before `close` (a series not filed yet, or with no bar, owes one; one of `members`, a moment's about to fold,
    /// owes none), then each streamed input that owes one (`MountInputs::owed_at`). Empty: the set is complete.
    fn set_misses(&mut self, slot: usize, close: i64, members: &[usize]) -> Vec<SetMiss> {
        let mut misses = Vec::new();
        for (k, entry) in self.set_series_of(slot).into_iter().enumerate() {
            let owes = match entry {
                None => true,
                Some(id) if members.contains(&id) || self.hot.bars[id].bar_ms <= 0 => false,
                Some(id) => match self.hot.bars[id].closed.last().map(|b| b.timestamp) {
                    None => true,
                    Some(last) => {
                        let calendar = self.series_calendar(id);
                        let bar_ms = self.hot.bars[id].bar_ms;
                        super::bar_grid::next_bar(last, bar_ms, calendar.as_ref()).1 <= close
                    }
                },
            };
            if owes {
                misses.push(SetMiss::Series(k));
            }
        }
        if let Some(mi) = self.cold.inputs.slot(slot) {
            misses.extend(mi.owed_at(close).map(SetMiss::Input));
        }
        misses
    }

    /// **Hold the steps a moment leaves without their set** (before its fold, [`Self::fold_moment_held`]): every slot
    /// whose set holds one of `members` ([`CoreCold::set_slots`], each once) and misses a bar at `close`, or every such
    /// slot when `every` (a late bar's: its release steps the complete ones after the fold), held from `since`; a slot
    /// held already moves its hold to `close` when that is later, the older close skipped. A new hold moves the plan
    /// generation: the step rows read it (`plans.rs`'s `StepHearer::stopped`).
    #[cold]
    #[inline(never)]
    fn hold_steps(&mut self, members: &[usize], close: i64, since: i64, every: bool) {
        let mut slots: Vec<usize> = members
            .iter()
            .filter_map(|&id| self.cold.set_slots.get(id))
            .flatten()
            .copied()
            .collect();
        slots.sort_unstable();
        slots.dedup();
        let mut moved = false;
        for slot in slots {
            if self.hot.mounts.get(slot).is_none_or(Option::is_none) {
                continue;
            }
            if let Some((_, held)) = self.cold.held_steps.iter_mut().find(|h| h.0 == slot) {
                // the newest close wins: the step decides on its set's last bars, never on an older close
                if close > held.close {
                    (held.close, held.skipped) = (close, held.skipped + 1);
                }
                continue;
            }
            if every || !self.set_misses(slot, close, members).is_empty() {
                let held = HeldStep { close, since, skipped: 0, said: false, armed: false };
                self.cold.held_steps.push((slot, held));
                if let Some(p) = self.hot.mount_policy.get_mut(slot) {
                    p.awaiting = true;
                }
                moved = true;
            }
        }
        if moved {
            self.move_plans();
        }
    }

    /// **Step every held slot whose set is complete at its close** (after every fold, [`Self::fold_moment_held`], and
    /// after an input bar is filed, `CoreThread::data_bar_closed`): its hold cleared (the plan generation moved), then
    /// its one step ([`Self::step_released`]). Cold: only while a step is held.
    #[cold]
    #[inline(never)]
    pub(crate) fn release_held_steps(&mut self) {
        while let Some(k) = (0..self.cold.held_steps.len()).find(|&k| {
            let (slot, held) = self.cold.held_steps[k];
            self.set_misses(slot, held.close, &[]).is_empty()
        }) {
            let (slot, held) = self.cold.held_steps.remove(k);
            if let Some(p) = self.hot.mount_policy.get_mut(slot) {
                p.awaiting = false;
            }
            self.move_plans();
            self.step_released(slot, held);
        }
    }

    /// **A released step**: mount `slot` steps ONCE at `held`'s close, over its HEARD members whose bar closes then
    /// (its own series, then each leg on its venue, in its place order) and that an engine takes, each on its series'
    /// history with the bar last, on one equity for the release (the moment's cache, `CoreThread::broker_equity`), then
    /// its close fills (P7, `CoreThread::moment_tail`). `STRATEGY RESUMED` first when `STRATEGY WAITING` was said.
    fn step_released(&mut self, slot: usize, held: HeldStep) {
        if self.hot.mounts.get(slot).is_none_or(Option::is_none) {
            return;
        }
        if held.said {
            self.say_step_resumed(slot, held);
        }
        let venue = self.mount_v(slot).venue;
        let mut members = Vec::new();
        for id in self.set_series_of(slot).into_iter().flatten() {
            let series = &self.hot.bars[id];
            let closes = series.closed.last().map(|b| bar_close(b.timestamp, series.bar_ms));
            if series.key.venue == venue
                && closes == Some(held.close)
                && !members.contains(&id)
                && self.series_account(id).is_some()
            {
                members.push(id);
            }
        }
        let Some(open) = members.first().and_then(|&id| self.hot.bars[id].closed.last()) else {
            return;
        };
        // a mount no moment started yet (its own bar came late) starts at its step's open, as a moment's intake starts it
        let open = open.timestamp;
        self.ensure_mount_started(slot, open);
        self.hot.step_equity = None;
        self.hot.moment_equity.clear();
        self.hot.moment_equity_on = true;
        for id in members {
            if self.hot.mounts[slot].is_none() || self.mount_steps_held(slot) {
                break;
            }
            let hearer = self.step_hearer_now(slot);
            let (history, symbol) =
                (self.hot.bars[id].closed.clone(), self.hot.bars[id].key.symbol);
            let Some(bar) = history.last() else { continue };
            let step = super::strategy_drive::SeriesBar { id, symbol, bar, history: &history };
            self.step_mount_heard(&hearer, &step);
        }
        self.moment_tail(&[]);
        self.hot.moment_equity_on = false;
    }

    /// Arm each new hold's line (after a fold, [`Self::fold_moment_held`]): said now when its start plus the moment
    /// timeout has passed already (its moment waited that long), else a [`TimerKind::StepAwaiting`] then, and a wake for
    /// it on a core that sleeps.
    fn arm_held_waits(&mut self) {
        // the clock, as the boundary reads it: a moment released at its deadline folds at the boundary's instant, which
        // no message stamped (a replay core holds no step: it hears no bar)
        let now = if self.hot.config.replay_core {
            self.hot.engine.now_ms
        } else {
            self.hot.config.clock.now_ms()
        };
        let timeout = self.hot.config.moment_timeout_ms;
        let mut due_now = Vec::new();
        for k in 0..self.cold.held_steps.len() {
            let (slot, held) = &mut self.cold.held_steps[k];
            if held.armed {
                continue;
            }
            held.armed = true;
            let due = held.since.saturating_add(timeout);
            if due <= now {
                held.said = true;
                due_now.push((*slot, held.close));
            } else {
                self.cold.timers.with(&mut self.rare, |t| t.insert(due, TimerKind::StepAwaiting));
                self.ask_wake(due - now);
            }
        }
        for (slot, close) in due_now {
            self.say_step_awaiting(slot, close);
        }
    }

    /// [`TimerKind::StepAwaiting`]: say `STRATEGY WAITING` of every held step whose hold outlived the moment timeout at
    /// `now` and was not said, once a stretch. Cold.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_waiting_steps(&mut self, now: i64) {
        let timeout = self.hot.config.moment_timeout_ms;
        for k in 0..self.cold.held_steps.len() {
            let (slot, held) = self.cold.held_steps[k];
            if held.said || held.since.saturating_add(timeout) > now {
                continue;
            }
            self.cold.held_steps[k].1.said = true;
            self.say_step_awaiting(slot, held.close);
        }
    }

    /// The close mount `slot`'s held step waits at (`0` when it holds none): what its drain's refusal names
    /// (`broker_drain.rs`'s `OpeningHold::Awaiting`). Cold: a refused order.
    pub(crate) fn held_step_close(&self, slot: usize) -> i64 {
        self.cold.held_steps.iter().find(|h| h.0 == slot).map_or(0, |h| h.1.close)
    }

    /// Every held step whose `STRATEGY WAITING` was said, its mount id and the clock its wait began, in slot order:
    /// what a publish overlays as `CoreSnapshot::strategies_waiting` (in-process only). Cold: while a step is held.
    #[cold]
    #[inline(never)]
    pub(crate) fn strategies_waiting(&self) -> Vec<(MountId, i64)> {
        let mut waiting: Vec<(usize, i64)> =
            self.cold.held_steps.iter().filter(|h| h.1.said).map(|h| (h.0, h.1.since)).collect();
        waiting.sort_unstable_by_key(|w| w.0);
        waiting.into_iter().map(|(slot, since)| (self.hot.mount_ids.slot(slot), since)).collect()
    }

    /// Say ONCE a stretch that mount `slot`'s step at `close` still waits for its set (a WARN, a ring line), naming
    /// each series and input it misses.
    #[cold]
    fn say_step_awaiting(&mut self, slot: usize, close: i64) {
        let keys = self.set_keys_of(slot);
        let misses = self.set_misses(slot, close, &[]);
        // each a typed item, as the moment timeout's are (`say_moment_timeout`); a series place with no key (a
        // mount with no interval, which holds no step) names nothing
        let missing = NoteCoreItem::list(
            misses
                .iter()
                .filter_map(|miss| match *miss {
                    SetMiss::Series(k) => keys.get(k).map(series_item),
                    SetMiss::Input(k) => {
                        Some(NoteCoreItem::Named { name: self.input_name(slot, k).to_string() })
                    }
                })
                .collect(),
        );
        let mount = self.hot.mount_ids.slot(slot);
        tracing::warn!(
            target: "vike_core::core",
            mount_id = %mount,
            close_ms = close,
            missing = %missing,
            "STRATEGY WAITING: the strategy has not decided: a bar of its series has not come past the moment's \
             timeout; it decides once it comes, its opening orders held (decision 0307)"
        );
        self.say_data(NoteCoreData::StepAwaiting { mount, close, missing });
    }

    /// Say that mount `slot`'s held step went ahead with every bar of its set (an INFO, a ring line).
    #[cold]
    fn say_step_resumed(&mut self, slot: usize, held: HeldStep) {
        let mount = self.hot.mount_ids.slot(slot);
        let (close, skipped) = (held.close, held.skipped);
        let waited_ms = self.hot.engine.now_ms.saturating_sub(held.since);
        tracing::info!(
            target: "vike_core::core",
            mount_id = %mount,
            close_ms = close,
            waited_ms,
            skipped,
            "STRATEGY RESUMED: the strategy decided with every bar of its series (decision 0307)"
        );
        self.say_data(NoteCoreData::StepResumed { mount, close, waited_ms, skipped });
    }
}
