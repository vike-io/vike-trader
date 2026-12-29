//! COLD: the live assembly of a moment and everything a waiting moment or a held step does: a bar's assembly
//! (`assemble_bar`, `join_moment`, `open_moment`), what a moment expects, its release (complete, by its timeout, at
//! shutdown) and the one-bit test before it (`release_complete_moments`), the deadline the history stepper asks
//! while one is open (`next_moment_deadline`), a late bar, a bars fill (`fold_fill`), the mounted series' plan, the
//! strategies' sets (`rebuild_set_slots`, `refuse_run_sets`), the held steps (`hold_steps`, `release_held_steps`),
//! every line, and the types the core's state holds (`OpenMoment`, `HeldStep`). The role's contract:
//! `crates/vike-core/src/runtime/moment.rs`; the fold the history stepper's moment door shares with a live moment:
//! `crates/vike-core/src/runtime/hot/moment.rs`.

use std::borrow::Cow;

use vike_journal::MomentTimeoutCause;
use vike_marketdata::interval::{bar_close, bar_open_in};
use vike_model::run_request::gap::MAX_MISSING_BARS_HELD;

use super::*;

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

/// A strategy step HELD for a bar of its set ([`CoreCold::held_steps`], one per slot; the role's contract, "A
/// strategy's set").
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeldStep {
    /// The close it steps at once its set is complete: the newest its set was visited at.
    pub(in crate::runtime) close: i64,
    /// The core clock its wait runs from: its moment's first bar's (the fold's own when no moment waited).
    pub(super) since: i64,
    /// How many older closes it moved past without a step.
    pub(in crate::runtime) skipped: usize,
    /// `STRATEGY WAITING` was said (its stretch's once), so `STRATEGY RESUMED` is said when it steps.
    pub(super) said: bool,
    /// Its [`TimerKind::StepAwaiting`] was armed.
    pub(super) armed: bool,
}

#[cfg(test)]
impl HeldStep {
    /// A hold at `close` from `since`, its timer armed and its line not said yet: one `hold_steps` filed (white-box tests).
    ///
    /// How often: never in a run: a white-box test's hold, built by hand.
    pub(crate) fn unsaid(close: i64, since: i64) -> Self {
        Self { close, since, skipped: 0, said: false, armed: true }
    }
}

/// The name of the thread that wakes a core at a waiting moment's timeout (at most 15 bytes).
const WAKE_THREAD: &str = "th-core-moment";

/// How much later than the timeout the wake lands, so the boundary's clock is past the deadline when it comes.
const WAKE_SLACK_MS: u64 = 5;

/// The series `key` as a note's list item ([`NoteCoreItem::Series`]).
///
/// How often: once per series a timeout's line or a `STRATEGY WAITING` line names.
fn series_item(key: &SeriesKey) -> NoteCoreItem {
    NoteCoreItem::Series {
        venue: key.instrument.venue,
        symbol: key.instrument.symbol,
        interval: key.interval,
    }
}

/// The series `key` as [`CoreThread::refuse_run_sets`]'s panic names it (none: no word). A plain function: the words
/// are built once in this crate, outside the core's generic code.
///
/// How often: only as [`CoreThread::refuse_run_sets`] panics.
#[cold]
#[inline(never)]
fn series_word(key: Option<&SeriesKey>) -> String {
    key.map_or_else(String::new, |key| {
        format!("{}:{}:{}", key.instrument.venue, key.instrument.symbol, key.interval)
    })
}

/// The close of the first bar closing at or after `at` on a series' grid under its market's `calendar`, walked by
/// `bar_grid::next_bar` from its newest bar (opened at `last`, `bar_ms` long): a closed stretch of the market holds
/// no bar, and the moments no bar of its venue opened are no miss, so the grid catches up over them. A series with
/// no bar yet (at boot, `None`) walks from the bar of its market's cut two of its lengths before `at`, as every
/// later bar of it would (decision 0307 as amended 2026-12-27): no stamp of its own shows yet whether its venue rolls
/// its day off the cut (decision 0194), so it is read on the cut, as every bar we cut lies.
///
/// How often: once per series with a calendar that a moment opening looks at ([`CoreThread::expected_series`]) or a
/// released moment missed ([`CoreThread::release_moment`]); one step of the grid each, more only past a close no
/// moment opened at, and two or three with no bar yet.
fn calendar_close_from(
    last: Option<i64>,
    bar_ms: i64,
    calendar: &vike_venues::SessionCalendar,
    at: i64,
) -> i64 {
    // two lengths back opens before the bar closing at or after `at`: no bar of a cut lasts two lengths
    let last = last.unwrap_or_else(|| {
        bar_open_in(at.saturating_sub(bar_ms.saturating_mul(2)), bar_ms, calendar)
    });
    let (mut open, mut close) = super::bar_grid::next_bar(last, bar_ms, Some(calendar));
    while close < at {
        (open, close) = super::bar_grid::next_bar(open, bar_ms, Some(calendar));
    }
    close
}

/// What a strategy's set misses at a close ([`CoreThread::set_misses`]): a series, by its place in the set's row
/// (`CoreThread::set_series_of`), or an input, by its index in the mount's inputs.
enum SetMiss {
    Series(usize),
    Input(usize),
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **Assemble series `id`'s closed `bar`** (its quote `sides`) into its venue's moment, the `Ingest::BarClose`
    /// arm's for a bar that may share its close (the role's contract): it joins the moment open at its close, lets a
    /// moment open at an earlier close go first, folds late when its moment went ahead without it, or opens its own.
    /// Then any moment nothing is missing from goes, inside this dispatch.
    ///
    /// How often: once per live closed bar (`Ingest::BarClose`) on a core that assembles moments
    /// (`RARE_ASSEMBLE_MOMENTS`); never on a core whose venues hold one series each and whose mounts read no input.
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
    ///
    /// How often: at most once per assembled bar that joins no open moment ([`Self::assemble_bar`], its one caller).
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
    ///
    /// How often: once per bar that joins or opens a moment ([`Self::join_moment`], [`Self::open_moment`]).
    fn feed_arrival(&mut self, id: usize, bar: &Bar) {
        if self.cold.inputs.keys.is_empty() {
            return;
        }
        let Some((&key, _)) = self.hot.bars.get_index(id) else { return };
        self.feed_inputs(&key, std::slice::from_ref(bar));
    }

    /// Series `id`'s `bar` joins open moment `k`: the newer bar of a window that closes again while it waits.
    ///
    /// How often: once per assembled bar whose venue's moment is open at its close ([`Self::assemble_bar`]).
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

    /// **Open the moment of venue `venue` closing at `close`** at series `id`'s `bar`: what it expects (the role's
    /// contract, "What a moment expects"), and either its fold now, when it expects nothing, or its wait, its timeout
    /// running from this dispatch's clock, with a wake asked at its end ([`Self::ask_wake`]).
    ///
    /// How often: once per assembled bar that opens its venue's moment ([`Self::assemble_bar`]).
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
    ///
    /// How often: once per moment that waits ([`Self::open_moment`]) and once per held step whose line is armed ahead
    /// ([`Self::arm_held_waits`]).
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
    ///
    /// How often: once per moment that waits, on a core with a paper engine ([`Self::open_moment`]).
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
    /// that venue's series, a member of the mount's SET: the role's contract).
    ///
    /// How often: once per mount at a mount change ([`Self::plan_mounted_series`]) and at the first moment opened after
    /// it ([`Self::file_mounted_series`]).
    fn traded_series<'a>(
        &'a self,
        slot: usize,
        m: &'a Mount,
    ) -> impl Iterator<Item = (vike_model::Venue, &'a String)> {
        let legs = self.hot.mount_symbols.get(slot).into_iter().flatten();
        let legs = legs.map(move |l| (l.venue.unwrap_or(m.venue), &l.symbol));
        std::iter::once((m.venue, &m.symbol)).chain(legs)
    }

    /// **At every mount change**: when two series the mounts trade share a venue, they may close at one instant before
    /// either's first bar, so live bars assemble moments from then on, and so do they for a mount with a leg on another
    /// venue, whose step waits for that leg's bar (the role's contract, "A strategy's set"); and the next moment that
    /// opens files every series they trade ([`Self::file_mounted_series`]). Compares no text unless two mounts share a
    /// venue or a mount declares a leg on its own venue, and allocates nothing.
    ///
    /// How often: once per mount change (`rebuild_mount_numbers`).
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
    /// (a history run, a replay) never files them.
    ///
    /// How often: once per mount change, at the first moment that opens after it ([`Self::open_moment`]).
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
    /// venue a mount hears, awake, whose next bar on its grid closes then, the grid under its market's calendar
    /// (`CoreConfig::series_calendar`, decision 0329: the FX day from 17:00 New York in both seasons); one with no bar
    /// yet (at boot) from the first close at or after `close` on that grid, on its market's cut, and with no calendar
    /// from the first close on its UTC grid. Each one's next close is kept as its grid caught up.
    ///
    /// How often: once per moment opened ([`Self::open_moment`]).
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
            // a series with no bar yet (at boot) starts on its market's cut (`calendar_close_from`), or with no
            // calendar at the grid's origin, caught up to this close below
            let last = series.closed.last().map(|b| b.timestamp);
            let next = match self.series_calendar(s) {
                // `moment_next` is a close of the same grid (this walk's, or `release_moment`'s), or 0
                Some(c) => calendar_close_from(last, bar_ms, &c, close).max(moment_next),
                None => {
                    let grid =
                        last.map_or(0, |last| super::bar_grid::next_bar(last, bar_ms, None).1);
                    let next = grid.max(moment_next);
                    if next < close {
                        // the moments no bar of its venue opened are no miss: its grid catches up over them
                        next.saturating_add(
                            (close - next).saturating_add(bar_ms - 1) / bar_ms * bar_ms,
                        )
                    } else {
                        next
                    }
                }
            };
            self.moment_series_of(s).0 = next;
            if next == close && self.bar_hearer(s, 0).is_some() {
                expected.push((s, false));
            }
        }
        expected
    }

    /// The mounts the moment closing at `close` waits for an input bar of: each mount that hears series `id` or an
    /// `expected` one and whose input's next bar closes then (`MountInputs::awaited`). None while no mount reads one.
    ///
    /// How often: once per moment opened ([`Self::open_moment`]).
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
    /// filed. Inside the dispatch that brought the last.
    ///
    /// How often: once per assembled bar ([`Self::assemble_bar`]), per input-only bar (`input_bar_closed`), per bar
    /// seed and per boundary release ([`Self::release_due_moments`]); one bit of the rare word while no moment is open.
    #[inline]
    pub(crate) fn release_complete_moments(&mut self) {
        if self.rare & RARE_OPEN_MOMENTS != 0 {
            self.release_complete_moments_now();
        }
    }

    /// [`Self::release_complete_moments`] while a moment is open.
    ///
    /// How often: once per call of [`Self::release_complete_moments`] while a moment is open (`RARE_OPEN_MOMENTS`).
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
    ///
    /// How often: once per open moment per look of [`Self::release_complete_moments_now`].
    fn moment_complete(&self, k: usize) -> bool {
        let m = &self.cold.open_moments[k];
        m.expected.iter().all(|e| e.1)
            && m.input_mounts.iter().all(|&mount| self.input_awaited(mount, m.close).is_none())
    }

    /// **The boundary's release**: every open moment whose timeout passed at `now` goes, its timeout said and journaled
    /// first at `now`. Guarded like a message (`fold_guarded`): a strategy's panic here puts the core in its safe
    /// state, never past the thread.
    ///
    /// How often: once per drain-loop boundary while a moment is open (`hot/run_loop.rs`, behind `RARE_OPEN_MOMENTS`).
    // An inlining HINT, never a force (this folder's fence denies one): the boundary is its one caller, and a loop the
    // boundary is inlined into runs one instruction a pass shorter with this guard in it than with a call to it (F0
    // 2026-12-28: `core-msg` and `tick-core-msg` +0.98 a bar, `folio-core 100000 10` +1.14, when the compiler stopped
    // inlining it after an unrelated function of this crate gained a second caller). `#[cold]` and `#[inline(never)]`
    // measured the rise too.
    #[inline]
    pub(crate) fn release_due_moments(&mut self, now: i64) {
        self.fold_guarded(|core| {
            while let Some(k) = core.cold.open_moments.iter().position(|m| m.deadline <= now) {
                core.release_moment(k, Some((MomentTimeoutCause::Deadline, now)));
            }
            core.release_complete_moments();
        });
    }

    /// Every open moment goes as the core stops (`teardown`): its bars came, so they fold, said as a timeout first.
    ///
    /// How often: once, as the core stops with a moment still open (`teardown`).
    pub(crate) fn release_open_moments_at_shutdown(&mut self) {
        let now = self.hot.engine.now_ms;
        while !self.cold.open_moments.is_empty() {
            self.release_moment(0, Some((MomentTimeoutCause::Shutdown, now)));
        }
    }

    /// The core clock at which the first open moment's timeout passes, `None` while none is open: the history
    /// stepper's wake (`crate::history::CoreStepper::next_deadline`), where a live core's is [`WAKE_THREAD`].
    ///
    /// How often: once per ask of the history stepper's next deadline while a timer is armed or a moment is open
    /// (`crate::history::CoreStepper::next_deadline`'s armed half); never while neither is.
    pub(crate) fn next_moment_deadline(&self) -> Option<i64> {
        self.cold.open_moments.iter().map(|m| m.deadline).min()
    }

    /// **Release open moment `k`**: a `timeout` first said and journaled (its cause and its clock), then each series
    /// it expected and did not get one miss on (its next expected bar the one after, on its grid under its market's
    /// calendar as [`Self::expected_series`] reads it; at the miss past `MAX_MISSING_BARS_HELD` a real account says it,
    /// [`Self::say_bars_missing`], and a paper strategy's share closes, [`Self::close_bars_missing`]), then ONE fold of
    /// the bars that came, ranked by the fold.
    ///
    /// How often: once per open moment, as it goes: complete, past its deadline, superseded by a later bar of its
    /// venue, or at shutdown.
    fn release_moment(&mut self, k: usize, timeout: Option<(MomentTimeoutCause, i64)>) {
        let m = self.cold.open_moments.with(&mut self.rare, |open| open.remove(k));
        if let Some((cause, now)) = timeout {
            self.say_moment_timeout(&m, cause, now);
        }
        for &(s, came) in &m.expected {
            if !came {
                let bar_ms = self.hot.bars[s].bar_ms;
                let last = self.hot.bars[s].closed.last().map(|b| b.timestamp);
                let next = match self.series_calendar(s) {
                    Some(c) => calendar_close_from(last, bar_ms, &c, m.close.saturating_add(1)),
                    None => m.close.saturating_add(bar_ms),
                };
                let state = self.moment_series_of(s);
                (state.0, state.1) = (next, state.1.saturating_add(1));
                // the miss that puts it to sleep: once a stretch, as a bar of it resets the count (`assemble_bar`)
                if state.1 == MAX_MISSING_BARS_HELD + 1 {
                    self.say_bars_missing(s);
                    self.close_bars_missing(s, m.close);
                }
            }
        }
        // a step it holds waits from its first bar's clock
        let since = m.deadline.saturating_sub(self.hot.config.moment_timeout_ms);
        self.fold_held(m.arrived, true, Some(since));
    }

    /// **Say ONCE a stretch that series `id` missed one moment more than `MAX_MISSING_BARS_HELD` in a row, on each real
    /// account that holds its symbol** (decision 0307 item 8: a WARN, `BARS MISSING`): a real venue's account never
    /// closes a position for missing bars, there being no last-bar price to close at, so it says so instead and nothing
    /// is closed. A `paper` account says nothing here: its strategies' shares are closed at the same miss
    /// ([`Self::close_bars_missing`]).
    ///
    /// How often: once per series per stretch of missed moments, at the miss that puts it to sleep
    /// ([`Self::release_moment`]); never on the fold.
    #[cold]
    #[inline(never)]
    fn say_bars_missing(&self, id: usize) {
        let Some((key, series)) = self.hot.bars.get_index(id) else { return };
        let (venue, symbol, interval) = (key.instrument.venue, key.instrument.symbol, key.interval);
        let last_close_ms = series.closed.last().map(|b| bar_close(b.timestamp, series.bar_ms));
        for engine_index in 0..=self.hot.extra_engines.len() {
            let engine = self.engine(engine_index);
            let mut positions = engine.account.positions.iter();
            if self.is_retired(engine_index)
                || engine.venue != venue
                || engine.stated_tier() == Some(vike_model::AccountTier::Paper)
                || !positions.any(|((k, _), p)| k.symbol == symbol && p.size != 0.0)
            {
                continue;
            }
            tracing::warn!(
                target: "vike_core::core",
                series = %format_args!("{venue}:{symbol}:{interval}"),
                account = %engine.route_key,
                last_close_ms,
                missed = MAX_MISSING_BARS_HELD + 1,
                "BARS MISSING: the series missed its moments past the four the core waits for; a real account never \
                 closes its position for missing bars (no last-bar price to close at), so it stays open (decision 0307)"
            );
        }
    }

    /// **Close each running strategy's own PAPER share of series `id`'s symbol at its last bar's close, ONCE a
    /// stretch**, at the miss that puts the series to sleep (decision 0307 item 8; the owner's answer of 2026-12-28:
    /// the core closes each mount's OWN share, so every share still adds up to the account, and the paper book never
    /// mints an ownerless fill). While another TIME series of the symbol is awake at the moment's `close`
    /// (`vike_fills::main_series::awake_at`), that one takes its book and judges its fills (decision 0307 as amended
    /// 2026-12-09), so nothing is closed. Else each non-zero row of a running mount's ledger on the symbol (its own or
    /// a leg's), on an engine whose fills the core makes ([`Self::core_simulates_fills`]), is closed by the operator's
    /// stop-and-close's own sizing and sender ([`Self::unmount_close_quantity`]: the share, bounded by the book, less
    /// the closes in flight; [`Self::send_mount_flatten`]: reduce-only, journaled write-ahead, attributed to the mount,
    /// what would reverse it taken first), its book held for the close (`ExecutionClient::hold_for_close`), then filled
    /// at the close of the last bar the book was shown and stamped at `close`, as [`Self::fill_held_closes`] stamps a
    /// book that took no bar of its moment (`ExecutionClient::fill_at_close_numbered`), the fill folded and delivered:
    /// the mount hears it as its own. Only a RUNNING mount's share closes: a stopped, unmounted or closing mount's and
    /// the operator's own position stay as they are (the owner's «ok» of 2026-12-28, decision 0307's section "Amended
    /// 2026-12-28").
    ///
    /// How often: once per series per stretch of missed moments, at the miss that puts it to sleep
    /// ([`Self::release_moment`]); never on the fold.
    #[cold]
    #[inline(never)]
    fn close_bars_missing(&mut self, id: usize, close: i64) {
        let Some((key, series)) = self.hot.bars.get_index(id) else { return };
        let (instrument, interval) = (key.instrument, key.interval);
        let Some(last_open) = series.closed.last().map(|b| b.timestamp) else { return };
        let fallback = series.siblings
            && self.hot.bars.values().enumerate().any(|(j, s)| {
                j != id
                    && s.key == instrument
                    && s.bar_ms > 0
                    && vike_fills::main_series::awake_at(
                        s.closed.last().map(|b| b.timestamp),
                        s.bar_ms,
                        close,
                        false,
                    )
                    .is_ok()
            });
        if fallback {
            return;
        }
        // stamped at the moment's close: the span from the book's last bar to it
        let width = close.saturating_sub(last_open);
        let now = self.hot.engine.now_ms;
        for i in 0..self.hot.mounts.len() {
            if self.hot.mounts[i].is_none() || self.mount_is_stopped(i) {
                continue;
            }
            for (at, account, size) in self.mount_open_rows(i) {
                let engine_index = self.mount_row_engine(i, at.venue, account.as_ref());
                if at != instrument || !self.core_simulates_fills(engine_index) {
                    continue;
                }
                let side = vike_model::closing_side(size);
                let (qty, _) = self.unmount_close_quantity(
                    i,
                    (at.venue, account.as_ref()),
                    at.symbol.as_str(),
                    side,
                    size.abs(),
                    None,
                );
                if qty <= 1e-12 {
                    continue;
                }
                self.engine_mut(engine_index).client.hold_for_close(true);
                let sent = self.send_mount_flatten(i, now, (at, account.as_ref()), side, qty);
                self.engine_mut(engine_index).client.hold_for_close(false);
                if sent.is_empty() {
                    continue;
                }
                tracing::warn!(
                    target: "vike_core::core",
                    series = %format_args!("{}:{}:{interval}", at.venue, at.symbol),
                    mount = self.hot.mount_ids.slot(i).name(),
                    qty,
                    "BARS MISSING: the series missed its moments past the four the core waits for; a paper strategy's \
                     share is closed at its last bar's close (decision 0307)"
                );
                self.engine_mut(engine_index).client.fill_at_close_numbered(&sent, width);
                self.pump_client_as(vike_model::FillMode::Close);
                self.dispatch_applied_fills();
            }
        }
    }

    /// Series `id`'s moment state ([`CoreCold::moment_series`]), the table grown to hold it.
    ///
    /// How often: once per assembled bar ([`Self::assemble_bar`]), per series looked at as a moment opens
    /// ([`Self::expected_series`]) and per series a released moment missed ([`Self::release_moment`]).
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
    ///
    /// How often: once per live moment folded: a released one ([`Self::release_moment`]), one that expects nothing
    /// ([`Self::open_moment`]), a bar with no length ([`Self::assemble_bar`]) or a late bar ([`Self::fold_late`]).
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

    /// **A LATE bar**: series `id`'s `bar`, whose moment went ahead without it or which closed before the moment its
    /// venue holds open, folds now as a moment of its own WITHOUT the strategies (P0 to P5), and then steps every
    /// strategy whose set holds it and is complete at its close (the role's contract, "A strategy's set"). Said once
    /// when it is new to its series; a re-close or a stale bar is P0's, silent, and steps nothing.
    ///
    /// How often: once per late bar ([`Self::assemble_bar`]).
    fn fold_late(&mut self, id: usize, bar: Bar, sides: Option<Box<vike_marketdata::BarSides>>) {
        let new = self.hot.bars[id].closed.last().is_none_or(|last| bar.timestamp > last.timestamp);
        if new {
            self.say_late_bar(id, &bar);
        }
        let now = self.hot.engine.now_ms;
        self.fold_held(vec![(id, bar, sides)], false, new.then_some(now));
    }

    /// **A BARS FILL** (`Ingest::BarFill`, decision 0344): the closed bars of one series its feed lost to a reconnect,
    /// oldest first. Each folds as a LATE bar ([`Self::fold_late`]'s law: P0 to P5, no decision at its close, and a
    /// held strategy it completes steps once, on the newest close of its set) on a core that assembles moments and on
    /// one that does not alike, so a strategy on one series never steps on a missed close. A bar at or before the
    /// series' last close is skipped: a live close or a seed holds it, and a fill replaces nothing. A bar closing with
    /// the moment its venue holds open joins it, and a later one lets that moment go first ([`Self::assemble_bar`]'s
    /// rule). An input series no mount hears takes the bars through its own door (`input_bar_closed`). The bars carry
    /// no quote sides. Said once, `BARS FILLED`, and no `LATE BAR` per bar.
    ///
    /// How often: once per bars fill, after a reconnect.
    #[cold]
    #[inline(never)]
    pub(crate) fn fold_fill(&mut self, fill: BarSeed) {
        let key = fill.key();
        let BarSeed { venue, symbol, interval, bars } = fill;
        let now = self.hot.engine.now_ms;
        // the first close, the last and the count of the bars folded
        let mut folded = (i64::MAX, i64::MIN, 0_usize);
        if self.rare & RARE_INPUTS != 0 && self.input_only(&key) {
            let bar_ms = interval.step_ms().unwrap_or(0);
            for bar in bars {
                let close = bar_close(bar.timestamp, bar_ms);
                folded = (folded.0.min(close), close, folded.2 + 1);
                let lane = vike_execution::SeriesLaneNo::NONE;
                self.input_bar_closed(BarUpdate {
                    venue,
                    symbol,
                    interval,
                    bar,
                    sides: None,
                    lane,
                });
            }
        } else {
            let id = self.series_id(key);
            // any bar of a series, on time or late, wakes it (`assemble_bar`)
            if let Some(state) = self.cold.moment_series.get_mut(id) {
                (state.0, state.1) = (0, 0);
            }
            let bar_ms = self.hot.bars[id].bar_ms;
            for bar in bars {
                if self.hot.bars[id]
                    .closed
                    .last()
                    .is_some_and(|last| bar.timestamp <= last.timestamp)
                {
                    continue;
                }
                let close = bar_close(bar.timestamp, bar_ms);
                folded = (folded.0.min(close), close, folded.2 + 1);
                let open = self.cold.open_moments.iter().position(|m| m.venue == venue);
                match open.map(|k| (k, self.cold.open_moments[k].close)) {
                    Some((k, at)) if close == at => self.join_moment(k, id, bar, None),
                    open => {
                        if let Some((k, at)) = open
                            && at < close
                        {
                            self.release_moment(k, Some((MomentTimeoutCause::Superseded, now)));
                        }
                        self.fold_held(vec![(id, bar, None)], false, Some(now));
                    }
                }
                self.release_complete_moments();
            }
        }
        if folded.2 > 0 {
            self.say_bars_filled(key, folded);
        }
        self.hot.dirty = true;
    }

    /// Say ONCE that moment `m` goes ahead without what it waited for (a WARN, a ring line), journaled write-ahead of
    /// its fold (`MomentTimeout`, at `now`).
    ///
    /// How often: once per moment released by a timeout (its deadline, a later bar of its venue, shutdown).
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
        // each a typed item in its backticks; past `vike_errors::MAX_LIST_ITEMS` the list says `…` for the rest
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
    ///
    /// How often: once per late bar that is new to its series ([`Self::fold_late`]).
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

    /// Say ONCE that a fill folded bars of series `key` (a WARN, a ring line): `(first, last, count)`, the first and
    /// the last close and how many.
    ///
    /// How often: once per bars fill that folded a bar ([`Self::fold_fill`]).
    #[cold]
    fn say_bars_filled(&mut self, key: SeriesKey, (first, last, count): (i64, i64, usize)) {
        let (venue, symbol, interval) = (key.instrument.venue, key.instrument.symbol, key.interval);
        tracing::warn!(
            target: "vike_core::core",
            series = %format_args!("{venue}:{symbol}:{interval}"),
            first_close_ms = first,
            last_close_ms = last,
            count,
            "BARS FILLED: bars the feed lost to a reconnect came back; each folds as a late bar, and only a strategy \
             still waiting for one decides on it (decision 0307)"
        );
        self.say_data(NoteCoreData::BarsFilled { venue, symbol, interval, first, last, count });
    }

    /// **[`CoreCold::set_slots`] from the mounts as they stand**: per series id, the slots whose set holds it, for each
    /// slot whose set is more than its own series (a declared leg, a streamed input). A held slot no set holds any more
    /// (unmounted, remounted without its legs) drops its hold, so unmounting is the way out of a wait.
    ///
    /// How often: once per mount change (`rebuild_mount_numbers`) and once per series filed (`file_series`).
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

    /// **A history run's refusal of a set it does not step** (`crate::history::CoreStepper::run_sampled`, every run's
    /// loop): a run's members all have a bar at every step, so a strategy whose set is made of members is complete at
    /// each and the run holds no step; a mount that hears a member and decides on a series the run does not step (a
    /// declared leg on any venue) is refused, as a backtest refuses ragged series at load.
    ///
    /// How often: once per history run, at its start, on a core where a slot's set is more than its own series
    /// ([`CoreCold::set_slots`] holds something).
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
    ///
    /// How often: once per series of a set that holds a bar and is no member of the folding moment, per look of
    /// [`Self::set_misses`]; once per series that a moment opening looks at ([`Self::expected_series`]) and per series
    /// a released moment missed ([`Self::release_moment`]). The host is asked once a series.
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

    /// **What mount `slot`'s set misses at close `close`** (the role's contract, "A strategy's set"), each series of
    /// its row whose grid (`bar_grid::next_bar` of its newest bar, under its market's calendar) owes a bar closing at
    /// or before `close` (a series not filed yet, or with no bar, owes one; one of `members`, a moment's about to
    /// fold, owes none), then each streamed input that owes one (`MountInputs::owed_at`). Empty: the set is complete.
    ///
    /// How often: once per slot a moment may hold ([`Self::hold_steps`]), once per held step per look of
    /// [`Self::release_held_steps`], and once per `STRATEGY WAITING` line ([`Self::say_step_awaiting`]).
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
    ///
    /// How often: once per moment folded with its close known, on a core where a slot's set is more than its own series
    /// ([`Self::fold_moment_held`], behind [`CoreCold::set_slots`]).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn hold_steps(
        &mut self,
        members: &[usize],
        close: i64,
        since: i64,
        every: bool,
    ) {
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

    /// **Step every held slot whose set is complete at its close**: its hold cleared (the plan generation moved), then
    /// its one step ([`Self::step_released`]).
    ///
    /// How often: once per moment folded ([`Self::fold_moment_held`]) and once per input bar filed
    /// (`CoreThread::data_bar_closed`), each only while a step is held.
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
    ///
    /// How often: once per held step released ([`Self::release_held_steps`]).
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
        self.moment_equity_open();
        for id in members {
            if self.hot.mounts[slot].is_none() || self.mount_steps_held(slot) {
                break;
            }
            let hearer = self.step_hearer_now(slot);
            let (history, symbol) =
                (self.hot.bars[id].closed.clone(), self.hot.bars[id].key.symbol);
            let Some(bar) = history.last() else { continue };
            let step =
                crate::runtime::strategy_drive::SeriesBar { id, symbol, bar, history: &history };
            self.step_mount_heard::<true>(&hearer, &step);
        }
        self.moment_tail(&[]);
        self.hot.moment_equity_on = false;
    }

    /// Arm each new hold's line: said now when its start plus the moment timeout has passed already (its moment waited
    /// that long), else a [`TimerKind::StepAwaiting`] then, and a wake for it on a core that sleeps.
    ///
    /// How often: once per moment folded while a step is held ([`Self::fold_moment_held`]).
    pub(in crate::runtime) fn arm_held_waits(&mut self) {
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
    /// `now` and was not said, once a stretch.
    ///
    /// How often: once per [`TimerKind::StepAwaiting`] timer due.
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

    /// The close mount `slot`'s held step waits at (`0` when it holds none): what its drain's refusal names.
    ///
    /// How often: once per opening order refused because its mount's step is held (`broker_drain.rs`'s
    /// `OpeningHold::Awaiting`).
    pub(crate) fn held_step_close(&self, slot: usize) -> i64 {
        self.cold.held_steps.iter().find(|h| h.0 == slot).map_or(0, |h| h.1.close)
    }

    /// Every held step whose `STRATEGY WAITING` was said, its mount id and the clock its wait began, in slot order:
    /// what a publish overlays as `CoreSnapshot::strategies_waiting` (in-process only).
    ///
    /// How often: once per publish while a step is held (`publish.rs`).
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
    ///
    /// How often: once per held step a stretch, when its hold outlives the moment timeout ([`Self::arm_held_waits`],
    /// [`Self::say_waiting_steps`]).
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
    ///
    /// How often: once per released step whose `STRATEGY WAITING` was said ([`Self::step_released`]).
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
