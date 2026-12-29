//! COLD: a mount's inputs, read only by a mount that declared one (`RARE_INPUTS`): their types, the open at
//! mount (`open_mount_inputs`), the feed (`feed_inputs`, `feed_perp_metrics`), the reads of the book
//! (`inputs_of_at`, `inputs_at_close`), the stale hold (`input_hold`), every line, and the role's contract, below.
//! The one bit every delivery pays is `crates/vike-core/src/runtime/hot/inputs.rs`'s `inputs_at`.
//!
//! A live mount's INPUTS (decision 0271's live half): the stored series its strategy reads by name
//! (`vike_model::Strategy::inputs`), answered through `vike_model::OrderBroker::input` as the last of its bars
//! that had CLOSED by the decision. The rule is the backtest's, one helper: `vike_marketdata::Bar::closed_at`,
//! which the simulator's view (`vike-simulator`'s `InputView`) steps with too. A bar step decides at its CLOSE (the
//! mount's `bar.ts` plus its interval), every other lane at its event's time.
//!
//! # Where the bars come from
//!
//! The HOST reads them through [`CoreConfig::input_opener`] (`vike-tradehub` reads the DATAHUB, the
//! ruling of 2026-10-20): at mount, the input's stored history up to now; after that the host keeps it fresh
//! on the BAR lane under the input's [`InputRead::key`]. A venue's own candles come as the mount's own bars
//! do, over the strategy lane (`Ingest::BarSeed` / `Ingest::BarClose`); a lane's bars (a user's CSV import),
//! which nothing streams, are re-read by the host on a cold timer and sent as a seed under a key no venue
//! feed names. Every bar of an input key is filed into each mount input that reads it
//! ([`CoreThread::feed_inputs`]). A key no mount HEARS ([`CoreThread::input_only`]) is the inputs' alone: it
//! fills no paper order, moves no mark, fires no conditional and steps no strategy, because a higher
//! timeframe's range spans prices from before the orders resting now. Unless it is SHORTER than a series of its
//! symbol a mount hears: then it is that symbol's MAIN series (the ruling of 2026-12-09, "main is always
//! smaller tf; bigger tf is only as data"), its closes filed and folded as a series's, filling the paper book and
//! judging the arms (`CoreThread::book_bar`), and no mount steps on it. Its forming bars file no series before its
//! first close or seed does (`CoreThread::drain_market`).
//!
//! # Perp metrics
//!
//! A `perp_metrics:VENUE:SYMBOL` input (decision 0328, verdict 4) holds rows, not bars ([`InputRead::perp_metrics`]):
//! the host opens it with its stored rows up to now and re-reads its tail on a cold timer, sent as
//! `Ingest::PerpMetricSeed` ([`CoreThread::feed_perp_metrics`], which replaces what it holds from the seed's first row
//! on). A row is seen once the decision is at or past its `ts` (`InputsAt::perp_metrics`), the simulator's rule. It
//! never holds a decision (nothing streams it), and it is stale, holding its mount's opening orders as a stale bar
//! input does, once its newest row is more than two of its stale units ([`InputRead::interval_ms`]) old.
//!
//! The short form `perp_metrics` reads the mount's own perp at its place, and, on a mount that declares legs, every
//! leg's own perp too (decision 0328's amendment of 2026-12-16): [`open_mount_inputs`] asks the opener for the same
//! name once per leg, on the leg's venue and symbol as if it were the mount's own, and files each series under the
//! leg's `SymbolId` (`InputSet::own`, built once at mount), what `OrderBroker::perp_metrics_of` answers. Each is an
//! input of the set like any other: refused by name at mount when unfed, re-read by the host, and stale by the same
//! rule.
//!
//! # Refused at mount, by name
//!
//! Both doors open every declared input ([`open_mount_inputs`]) once the mount's engine resolved. A name the
//! host cannot resolve or read, an input it holds no bar of, or a core with no opener at all (a replay
//! core, or a test rig's) refuses the mount by name, as a backtest refuses a run; nothing is mounted. A restart
//! opens them again: nothing of an input is journaled or snapshotted.
//!
//! # The stale hold
//!
//! An input whose newest bar CLOSED more than two of its intervals before the decision is stale. **An input
//! whose market keeps a known trading calendar** ([`InputRead::calendar`]: an FX pair, a US share) counts
//! only its market's OPEN time toward those two intervals, so a weekend never makes it stale, and a bar that is
//! only LATE holds nothing; it is stale once the calendar says a bar is MISSING: two of its bars of open market
//! passed since its newest closed, or a later bar arrived while the bar the decision should read did not
//! (`LiveInput::stale_at`, the grid in `runtime/cold/bar_grid.rs`). A crypto input keeps the plain rule.
//! Its mount's OPENING orders are then refused by name ([`CoreThread::input_hold`], at the drain), while a covered
//! reduce, a cancel, a modify and a mass cancel pass: decision 0243's posture for a stale conversion rate. It
//! is said once a stale stretch, at WARN and on the ring, and once when the input is fresh again. A bar that
//! arrives past a period its market traded in leaves a hole in the history, said once too (`INPUT GAP`).
//!
//! # A shared close
//!
//! A decision at a close it shares with an input bar that has not arrived (the input's next bar closes exactly
//! then: `MountInputs::awaited`) waits as its whole live MOMENT, until that bar is filed here or the moment's timeout
//! passes, so live reads what the backtest reads whichever close the feed delivers first: `runtime/moment.rs`. An input
//! a venue STREAMS ([`InputRead::streamed`]) is a member of its mount's SET: a decision whose input still owes a bar
//! (its next bar closes at or before the close, `MountInputs::owed_at`) is held past the moment's timeout until the bar
//! is filed (decision 0271 as amended 2026-12-13, `runtime/moment.rs`'s "A strategy's set"); a lane's input never holds
//! a decision, and its stale hold above stays its rule.
//!
//! # The cost
//!
//! A core whose mounts read no input pays one test of the rare word (`RARE_INPUTS`) per bar message and at most one
//! per strategy dispatch (`inputs_at`, `step_has_extras`), and one `is_empty()` of the book's keys where a moment
//! files a bar (`feed_arrival`, `moment_intake_work`): no per-tick work. A mount with inputs is lent its set by
//! `Arc::clone` per dispatch, and `OrderBroker::input` is a binary search of the input's bars, paid by the
//! strategy that asks. A strategy reads an input by its declared PLACE (`vike_model::InputId`, its place in
//! `Strategy::inputs`), and the mount's table turns that place into its set slot (`InputSet::places`, built once at
//! mount), so no read searches a name.

use super::subscriptions::Audience;
use vike_marketdata::PerpMetric;

use super::*;

/// What the host's [`InputOpener`] answers for one input name.
#[derive(Debug, Clone, PartialEq)]
pub struct InputRead {
    /// The `(venue, symbol, interval)` the input's bars arrive under on the bar lane after the mount: a
    /// venue's own candles as the strategy lane streams them, or, for a lane, a key no venue feed names (the
    /// host spells it; `vike-tradehub` leads the symbol with the lane, `user-mine:USDT-USD`: `SeriesKey`'s doc).
    pub key: SeriesKey,
    /// One bar's length in ms: a bar opened at `ts` closes at `ts + interval_ms`.
    pub interval_ms: i64,
    /// Its stored bars up to now, in any order (sorted at mount).
    pub bars: Vec<Bar>,
    /// The trading calendar its market keeps, when its KEPT row states a class with closed time (an FX pair, an
    /// alpaca share: `vike_catalog::trading_calendar`, the backtest's coverage rule); `None` for a market open
    /// every minute and for one whose calendar is not known. With one, only its market's open time counts
    /// toward the two bars that make it STALE, and closed time never does ([`CoreThread::input_hold`]);
    /// without one, the plain rule of two bars stands.
    pub calendar: Option<vike_venues::SessionCalendar>,
    /// Whether a venue's feed STREAMS its bars (a venue's own candles, `true`), or nothing does (a lane, a user's CSV
    /// import, `false`): a streamed input's bar holds its mount's decision until it is filed (`runtime/moment.rs`'s
    /// "A strategy's set", decision 0271 as amended 2026-12-13); a lane's never does, and its stale hold stays its rule.
    pub streamed: bool,
    /// A `perp_metrics:VENUE:SYMBOL` input's rows up to now (decision 0328, verdict 4), one per `ts`, in any order
    /// (sorted at mount); `None` for a bar input. Such an input holds no bar: `bars` is empty, its rows arrive after the
    /// mount as `Ingest::PerpMetricSeed` under `key`'s instrument (the host re-reads them on a timer, as a lane), and
    /// `key`'s interval is read by nothing. `interval_ms` is its stale unit: stale once its newest row is more than
    /// two of them old. Streamed it never is.
    pub perp_metrics: Option<Vec<PerpMetric>>,
}

/// The [`CoreConfig::input_opener`] shape: an input NAME, as the strategy declares it, and the mount's own
/// venue, symbol and interval (a one-part name, `"1d"`, reads that symbol at its bar length, the grammar a
/// backtest reads names by; the interval decides how deep the history is, as a backtest's own bar length
/// does), to the series it reads and its stored history up to now, or why it cannot be read. Called at mount
/// ON THE FOLD THREAD (cold, like a runtime mount's resolve), once per declared name, so the host BOUNDS the
/// read (`vike-tradehub` refuses the mount by name past its bound); the host keeps the series fresh on the
/// bar lane from then on.
pub type InputOpener = Box<dyn FnMut(&str, &str, &str, &str) -> Result<InputRead, String> + Send>;

/// A mount's opened inputs, `names[k]` the name of `inputs[k]`: each declared name ONCE ([`open_mount_inputs`] opens a
/// repeated name once). `places[p]` is the slot of the input declared at place `p` of `Strategy::inputs` (a repeated
/// name's places share one slot): what a read by place ([`InputsAt::closed_bars`]) indexes, built once at mount.
#[derive(Debug, Clone)]
pub(crate) struct InputSet {
    names: Vec<String>,
    inputs: Vec<LiveInput>,
    places: Vec<usize>,
    /// `own[s]` is the slot of the perp-metrics series of the mount's universe symbol `s` (`vike_model::SymbolId`'s
    /// index: the mount's own, then each declared leg), when the strategy declared the short form `perp_metrics`:
    /// what `OrderBroker::perp_metrics_of` reads ([`InputsAt::perp_metrics_of`]). EMPTY otherwise. Built once at mount.
    own: Vec<usize>,
}

/// One input of a mount ([`InputSet`] holds its name): the key its bars arrive under, their length, and every bar of
/// it the core holds, oldest first.
#[derive(Debug, Clone)]
pub(crate) struct LiveInput {
    key: SeriesKey,
    interval_ms: i64,
    bars: Vec<Bar>,
    /// [`InputRead::perp_metrics`]: a perp-metrics input's rows, oldest first; `None` for a bar input.
    perp_metrics: Option<Vec<PerpMetric>>,
    calendar: Option<vike_venues::SessionCalendar>,
    /// [`InputRead::streamed`]: its bar holds its mount's decision until it is filed.
    streamed: bool,
    /// The open and the close of the bar it should get next (`bar_grid::next_bar` of its newest), kept as its
    /// newest moves.
    due_open: i64,
    due: i64,
    /// The instant from which it is stale (`bar_grid::stale_from` of its newest bar's close), kept likewise.
    stale_from: i64,
}

impl LiveInput {
    /// How often: once per input opened at a mount; never per bar.
    fn new(read: InputRead, bars: Vec<Bar>) -> Self {
        let InputRead { key, interval_ms, calendar, streamed, perp_metrics, .. } = read;
        let mut s = LiveInput {
            key,
            interval_ms,
            bars,
            perp_metrics,
            calendar,
            streamed,
            due_open: 0,
            due: 0,
            stale_from: i64::MAX,
        };
        s.refresh_due();
        s
    }

    /// Recompute the bar it should get next and [`Self::stale_from`] from its newest (`runtime/cold/bar_grid.rs`).
    ///
    /// How often: once per input opened and once per newer bar filed into an input ([`CoreThread::feed_inputs`]);
    /// only on a core whose mounts read inputs.
    fn refresh_due(&mut self) {
        let Some(last) = self.bars.last().map(|b| b.timestamp) else { return };
        let calendar = self.calendar.as_ref();
        (self.due_open, self.due) = super::bar_grid::next_bar(last, self.interval_ms, calendar);
        let close = vike_marketdata::interval::bar_close(last, self.interval_ms);
        self.stale_from = super::bar_grid::stale_from(close, self.interval_ms, calendar);
    }

    /// **Whether the input is STALE at the decision `at`**, as `Some((closed, missing))`: the close of the
    /// newest bar the decision reads and, for an input with a calendar, the close of the bar its calendar says
    /// is MISSING. Without a calendar: its newest bar closed more than two of its bars before. With one, a bar
    /// that is only LATE holds nothing; a bar is missing once its market's OPEN time since the newest bar's
    /// close ran past two of its bars (closed hours do not count), or once a LATER bar arrived while the bar
    /// the decision should read did not (a decision behind its input's feed).
    ///
    /// How often: once per input per drain of a mount lent inputs ([`CoreThread::input_hold`]); never for a mount
    /// that reads none.
    fn stale_at(&self, at: i64) -> Option<(i64, Option<i64>)> {
        // A perp-metrics input: its newest row more than two of its stale units old (a row has no width).
        if let Some(rows) = &self.perp_metrics {
            let newest = rows.last()?.ts;
            return (at.saturating_sub(newest) > self.interval_ms.saturating_mul(2))
                .then_some((newest, None));
        }
        let last = self.bars.last()?;
        let closed = vike_marketdata::interval::bar_close(last.timestamp, self.interval_ms);
        if self.calendar.is_none() || self.interval_ms <= 0 {
            return (at.saturating_sub(closed) > self.interval_ms.saturating_mul(2))
                .then_some((closed, None));
        }
        let read = self.bars.partition_point(|b| b.closed_at(self.interval_ms, at));
        if read == self.bars.len() {
            return (at > self.stale_from).then_some((closed, Some(self.due)));
        }
        let newest = &self.bars[read.checked_sub(1)?];
        let (_, due) =
            super::bar_grid::next_bar(newest.timestamp, self.interval_ms, self.calendar.as_ref());
        let close = vike_marketdata::interval::bar_close(newest.timestamp, self.interval_ms);
        (due <= at).then_some((close, Some(due)))
    }
}

/// A mount's inputs as of ONE decision: what [`LiveBroker`]'s `OrderBroker::input` answers from. The set is the
/// mount's own, lent by `Arc::clone`; `None` on the broker of a mount that reads no input.
#[derive(Debug, Clone)]
pub struct InputsAt {
    /// The decision's instant: a bar step's CLOSE, any other lane's event time.
    at: i64,
    set: Arc<InputSet>,
}

impl InputsAt {
    /// The bars of the input declared at place `input` (its place in `Strategy::inputs`) that had CLOSED at the
    /// decision, oldest first: empty before its first closes, and for a place past the declared inputs. The place
    /// reads its set slot through the mount's table (`InputSet::places`), so no name is searched. Public for a
    /// sandboxed mount's proxy (`vike-tradehub-core`'s `remote_strategy`), which sends what this answers off the fold
    /// thread.
    ///
    /// How often: once per `OrderBroker::input` read a strategy makes, and once per input a sandboxed mount's
    /// proxy sends; only for a mount that reads inputs.
    pub fn closed_bars(&self, input: vike_model::InputId) -> &[Bar] {
        let Some(&k) = self.set.places.get(input.index()) else { return &[] };
        let s = &self.set.inputs[k];
        &s.bars[..s.bars.partition_point(|b| b.closed_at(s.interval_ms, self.at))]
    }

    /// The rows of the perp-metrics input declared at place `input` seen at the decision (`ts <= at`, decision 0328),
    /// oldest first: empty before its first row, for a place past the declared inputs, and for a bar input. Public for
    /// a sandboxed mount's proxy, as [`Self::closed_bars`].
    ///
    /// How often: once per `OrderBroker::perp_metrics` read a strategy makes, and once per input a sandboxed mount's
    /// proxy sends; only for a mount that reads inputs.
    pub fn perp_metrics(&self, input: vike_model::InputId) -> &[PerpMetric] {
        let Some(&k) = self.set.places.get(input.index()) else { return &[] };
        self.seen_rows(k)
    }

    /// The rows of universe symbol `symbol`'s own perp seen at the decision (`ts <= at`), oldest first, when the
    /// strategy declared the short form `perp_metrics` (`InputSet::own`): empty otherwise, for an id past the universe,
    /// and before its first row. Public for a sandboxed mount's proxy, as [`Self::closed_bars`].
    ///
    /// How often: once per `OrderBroker::perp_metrics_of` read a strategy makes, and once per universe symbol a
    /// sandboxed mount's proxy sends; only for a mount that reads inputs.
    pub fn perp_metrics_of(&self, symbol: vike_model::SymbolId) -> &[PerpMetric] {
        let Some(&k) = self.set.own.get(symbol.index()) else { return &[] };
        self.seen_rows(k)
    }

    /// How many universe symbols [`Self::perp_metrics_of`] answers for: the mount's universe when the strategy declared
    /// the short form, else `0`. What a sandboxed mount's proxy walks, so a mount without it walks nothing.
    ///
    /// How often: once per event a sandboxed mount's proxy sends a mount lent inputs; never for an in-process mount.
    pub fn perp_metrics_symbols(&self) -> usize {
        self.set.own.len()
    }

    /// The rows of set slot `k` seen at the decision: empty for a bar input.
    ///
    /// How often: once per perp-metrics read ([`Self::perp_metrics`], [`Self::perp_metrics_of`]).
    fn seen_rows(&self, k: usize) -> &[PerpMetric] {
        let Some(rows) = self.set.inputs[k].perp_metrics.as_deref() else { return &[] };
        &rows[..rows.partition_point(|r| r.ts <= self.at)]
    }

    /// The decision's instant.
    ///
    /// How often: once per drain of a mount lent inputs (the stale hold's instant).
    pub(crate) fn at(&self) -> i64 {
        self.at
    }
}

/// The mounts' inputs (`CoreCold::inputs`, behind one bit of `CoreThread::rare`, `RARE_INPUTS`): the
/// series keys inputs were opened on and each slot's inputs. EMPTY on every core whose mounts read no input.
#[derive(Default)]
pub(crate) struct MountInputBook {
    /// Every series key a mount input was opened on, in this process, never shrunk: the bar lane files a
    /// bar of one into the inputs that read it, and one no mount hears goes nowhere else unless it is its symbol's main
    /// series (`CoreThread::input_only`), even after its mount left, because the host keeps the series open to
    /// the teardown. A perp-metrics input's key joins none.
    pub(crate) keys: Vec<SeriesKey>,
    /// Per-mount INPUTS (decision 0271's live half), parallel to `mounts`: the series its strategy reads by name and
    /// their closed bars, opened at mount. `None` for a mount that reads none and for a tombstone. Each strategy
    /// dispatch lends the set to `LiveBrokerState::inputs` by `Arc::clone`, an index into this vector and nothing
    /// more.
    pub(crate) slots: Vec<Option<MountInputs>>,
}

impl MountInputBook {
    /// Slot `m`'s inputs, `None` for a mount that reads none.
    ///
    /// How often: once per read of a mount's inputs past `RARE_INPUTS` (a delivery's or a step's lend, a moment's
    /// set, a line); never on a core whose mounts read none.
    pub(crate) fn slot(&self, m: usize) -> Option<&MountInputs> {
        self.slots.get(m)?.as_ref()
    }
}

impl super::core_thread::RareContainer for MountInputBook {
    /// Its bit is set while a key was opened or a slot reads inputs (a perp-metrics input opens no key).
    ///
    /// How often: once per write of the book through its rare-bit door (a mount, an unmount); never per bar.
    fn holds_any(&self) -> bool {
        !self.keys.is_empty() || self.slots.iter().any(Option::is_some)
    }
}

/// One mount's inputs (a slot of [`MountInputBook`], parallel to `mounts`).
pub(crate) struct MountInputs {
    set: Arc<InputSet>,
    /// The mount's own bar length in ms (`0` for an interval with none): a bar step decides at its close.
    bar_ms: i64,
    /// The input (its index in `set`) whose staleness was said, until it is fresh again: said once a stretch.
    stale_said: Option<usize>,
    /// The latest decision instant the stale hold judged at (`CoreThread::input_hold`).
    judged_at: i64,
}

impl MountInputs {
    /// The first input whose NEXT bar (the one after the newest it holds, or with a calendar the first its
    /// market trades in: `LiveInput::due`) closes exactly at `close` (a SHARED CLOSE, which the live moment closing
    /// then waits for, `runtime/moment.rs`): the one a decision at `close` waits for. An input whose bar closing then
    /// arrived is past it, and one further behind (stale) or with no bar length is never waited for.
    ///
    /// How often: once per [`CoreThread::input_awaited`]: per mount that reads inputs, per look of a live moment.
    fn awaited(&self, close: i64) -> Option<usize> {
        self.set
            .inputs
            .iter()
            .position(|s| s.interval_ms > 0 && !s.bars.is_empty() && s.due == close)
    }

    /// Whether a venue streams one of its inputs ([`InputRead::streamed`]): only then is it a member of the mount's set
    /// (`runtime/moment.rs`'s "A strategy's set").
    ///
    /// How often: no caller today; never on the fold path.
    pub(crate) fn streams(&self) -> bool {
        self.set.inputs.iter().any(|s| s.streamed)
    }

    /// The STREAMED inputs (each its index) whose next bar closes at or before `close` (`LiveInput::due`, calendar-aware):
    /// what a decision at `close` waits for, as [`Self::awaited`] widened to the mount's set. A lane input never is.
    ///
    /// How often: once per set check of a mount that reads inputs, at a close its step would decide at
    /// (`cold/moment.rs`); never for a mount that reads none.
    pub(crate) fn owed_at(&self, close: i64) -> impl Iterator<Item = usize> + '_ {
        let owed = move |s: &LiveInput| {
            s.streamed && s.interval_ms > 0 && !s.bars.is_empty() && s.due <= close
        };
        self.set.inputs.iter().enumerate().filter(move |(_, s)| owed(s)).map(|(k, _)| k)
    }
}

/// A stale input holding a mount's opening orders: its index in the mount's set, its newest bar's close,
/// the instant it was judged at, and, for an input judged by its calendar, the close of the bar its market
/// traded in that is missing. `Copy`, so the drain carries it with no allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StaleInput {
    k: usize,
    closed: i64,
    at: i64,
    missing: Option<i64>,
}

/// **Open a mount's inputs, or refuse the mount by name**: the rule both doors apply
/// (`resolve_mount_engines` at spawn, `install_mount` at run time), after the engine resolved.
/// `Ok(None)` for a strategy that reads none.
///
/// Every key the host answered joins `input_keys` whether or not the mount then stands, because the host
/// may already be keeping it fresh. The strategy's own call is guarded like every other strategy-code call
/// site: a panic in it refuses the mount.
///
/// `legs` are the mount's declared legs, its universe after its own symbol: the short form `perp_metrics` opens each
/// one's own perp too (the module doc's "Perp metrics").
///
/// How often: once per mount at each door (the spawn's resolve, a runtime mount's install); never per bar.
pub(crate) fn open_mount_inputs(
    opener: Option<&mut InputOpener>,
    strategy: &(dyn for<'a> Strategy<LiveBroker<'a>> + Send),
    (venue, symbol, interval): (&str, &str, &str),
    legs: &[MountLeg],
    input_keys: &mut Vec<SeriesKey>,
) -> Result<Option<MountInputs>, RefusalCoreMount> {
    let declared = match catch_unwind(AssertUnwindSafe(|| strategy.inputs())) {
        Ok(d) => d,
        Err(payload) => {
            return Err(RefusalCoreMount::InputsPanicked {
                panic: payload_text(&*payload).to_string(),
            });
        }
    };
    if declared.is_empty() {
        return Ok(None);
    }
    // A trade-count bar (decision 0315) closes at no instant an input's bar closes at: the backtest refuses `[inputs]`
    // on count bars, and both mount doors refuse alike, here.
    if vike_marketdata::interval::count_of(interval).is_some() {
        let refusal = super::RefusalCoreCountBarMount::Inputs {
            names: NoteCoreItem::named(&declared),
            interval: interval.to_string(),
        };
        return Err(RefusalCoreMount::CountBars { refusal });
    }
    let Some(open) = opener else {
        return Err(RefusalCoreMount::NoInputOpener { names: NoteCoreItem::named(&declared) });
    };
    let mut set =
        InputSet { names: Vec::new(), inputs: Vec::new(), places: Vec::new(), own: Vec::new() };
    let mut missing: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let short = vike_model::StoreKindId::PerpMetrics.word();
    for name in &declared {
        if seen.contains(&name.as_str()) {
            continue;
        }
        seen.push(name);
        match open(name, venue, symbol, interval) {
            // A perp-metrics input's rows come as `Ingest::PerpMetricSeed`, never on the bar lane: its key joins no
            // `input_keys`.
            Ok(read) if read.perp_metrics.is_some() => {
                let own = name == short;
                if let Some(k) = file_perp_metrics(&mut set, name.clone(), read, &mut missing)
                    && own
                {
                    set.own.push(k);
                }
                // the short form: every leg's own perp too, asked as the leg's own (the module doc's "Perp metrics")
                for leg in legs.iter().filter(|_| own) {
                    let leg_venue = leg.venue.map_or(venue, |v| v.word());
                    let spelled = format!("{short}:{leg_venue}:{}", leg.symbol);
                    match open(name, leg_venue, &leg.symbol, interval) {
                        Ok(read) if read.perp_metrics.is_some() => {
                            if let Some(k) =
                                file_perp_metrics(&mut set, spelled, read, &mut missing)
                            {
                                set.own.push(k);
                            }
                        }
                        Ok(_) => missing.push(format!("`{spelled}`: it reads no perp metrics")),
                        Err(why) => missing.push(format!("`{spelled}`: {why}")),
                    }
                }
            }
            Ok(mut read) => {
                if !input_keys.contains(&read.key) {
                    input_keys.push(read.key);
                }
                if read.bars.is_empty() {
                    missing.push(format!("`{name}`: the datahub holds no bar of it up to now"));
                    continue;
                }
                let mut bars = std::mem::take(&mut read.bars);
                bars.sort_by_key(|b| b.timestamp);
                bars.dedup_by_key(|b| b.timestamp);
                set.names.push(name.clone());
                set.inputs.push(LiveInput::new(read, bars));
            }
            Err(why) => missing.push(format!("`{name}`: {why}")),
        }
    }
    if !missing.is_empty() {
        return Err(RefusalCoreMount::InputsMissing { missing: missing.join("; ") });
    }
    // Each declared place to its slot, once, here at mount (cold): a read names a place, never a name. Every declared
    // name opened (none is missing), so every place has its slot (a leg's own perp is filed under its full spelling,
    // so a place declaring that spelling may find it: the same series).
    set.places = declared.iter().filter_map(|n| set.names.iter().position(|m| m == n)).collect();
    Ok(Some(MountInputs {
        set: Arc::new(set),
        bar_ms: vike_marketdata::interval::interval_ms(interval).unwrap_or(0),
        stale_said: None,
        judged_at: i64::MIN,
    }))
}

/// File one opened perp-metrics `read` (its rows sorted, one per `ts`) into `set` under `name`, answering its slot; a read
/// holding no row is `missing` by `name`, and filed nowhere.
///
/// How often: once per perp-metrics series opened at a mount; never per bar.
fn file_perp_metrics(
    set: &mut InputSet,
    name: String,
    mut read: InputRead,
    missing: &mut Vec<String>,
) -> Option<usize> {
    let mut rows = read.perp_metrics.take().unwrap_or_default();
    if rows.is_empty() {
        missing.push(format!("`{name}`: the datahub holds no row of it up to now"));
        return None;
    }
    rows.sort_by_key(|r| r.ts);
    rows.dedup_by_key(|r| r.ts);
    read.perp_metrics = Some(rows);
    set.names.push(name);
    set.inputs.push(LiveInput::new(read, Vec::new()));
    Some(set.inputs.len() - 1)
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Whether the series `key` is an input series whose bars are the inputs' and nothing else's: one no mount HEARS
    /// (`mount_hears`' one rule with `Audience::Bar`, asked by keys) that is not its symbol's MAIN series
    /// ([`Self::input_is_main`]). Out of line, as it reads the cold book.
    ///
    /// How often: once per bar message (a close, a seed) on a core whose mounts opened an input (`RARE_INPUTS`);
    /// never on a core whose mounts read none.
    #[inline(never)]
    pub(crate) fn input_only(&self, key: &SeriesKey) -> bool {
        self.is_input_key(key)
            && !(0..self.hot.mounts.len()).any(|i| {
                self.mount_hears(i, key.instrument, Audience::Bar { interval: key.interval })
            })
            && !self.input_is_main(key)
    }

    /// Whether an input was opened on the series `key` (`MountInputBook::keys`), past the caller's `RARE_INPUTS` bit:
    /// the cold book read out of line.
    ///
    /// How often: once per [`Self::input_only`], and once per forming bar of a market drain, both past
    /// `RARE_INPUTS`; never on a core whose mounts read none.
    #[inline(never)]
    pub(crate) fn is_input_key(&self, key: &SeriesKey) -> bool {
        self.cold.inputs.keys.contains(key)
    }

    /// A data-only input `bar` of `key` closed ([`Self::input_only`], a bigger timeframe's), filed into the inputs: a
    /// strategy whose step waits for it steps (`cold/moment.rs`'s `release_held_steps`), and when every time series of its
    /// symbol filed is silent, no series takes their place, said once a silence (`cold/dispatch.rs`'s `say_book_silent`).
    ///
    /// How often: once per closed bar of an input series no mount hears; never on a core whose mounts read none.
    #[cold]
    #[inline(never)]
    pub(crate) fn data_bar_closed(&mut self, key: &SeriesKey, bar: &Bar) {
        if !self.cold.held_steps.is_empty() {
            self.release_held_steps();
        }
        let close = vike_marketdata::interval::bar_close(
            bar.timestamp,
            key.interval.step_ms().unwrap_or(0),
        );
        let cold = &mut *self.cold;
        let mut rings = crate::runtime::dispatch::BookRings {
            ring: &mut self.hot.recent,
            twins: &mut cold.recent_notes,
            cap: self.hot.config.recent_events_cap,
        };
        super::dispatch::say_book_silent(
            self.hot.bars.as_slice(),
            &mut cold.moment_series,
            &mut rings,
            key.instrument,
            close,
        );
    }

    /// Whether the input series `key`, which no mount hears, is SHORTER than a series of its symbol a mount hears
    /// (`vike_fills::main_series::book_rank`: a time series before a trade-count one): then it is that symbol's MAIN
    /// series (the owner's ruling of 2026-12-09, "main is always smaller tf; bigger tf is only as data"), filed and
    /// folded as a series, its bars filling the paper book and judging the arms (`CoreThread::book_bar`) while the traded series'
    /// bars are data and its mount's step clock. A bigger input is data only (decision 0271: its range spans prices from
    /// before the orders resting now).
    ///
    /// How often: once per [`Self::input_only`] of an input key no mount hears.
    #[cold]
    #[inline(never)]
    fn input_is_main(&self, key: &SeriesKey) -> bool {
        let rank = |interval: vike_marketdata::interval::BarInterval| {
            vike_fills::main_series::book_rank(interval, interval.step_ms().unwrap_or(0))
        };
        let Some(own) = rank(key.interval) else { return false };
        (0..self.hot.mounts.len()).any(|i| {
            let heard =
                self.cold.mount_heard.get(i).and_then(Option::as_ref).and_then(|h| h.interval());
            heard.is_some_and(|interval| {
                rank(interval).is_some_and(|r| r > own)
                    && self.mount_hears(i, key.instrument, Audience::Bar { interval })
            })
        })
    }

    /// File `bars` (ts-ascending) into every mount input whose series is `key`: a newer bar appends, one
    /// opened at the last bar's instant replaces it (a re-close), an older one is already covered and is
    /// dropped. A mount's set is held by no broker between dispatches, so `Arc::make_mut` copies nothing.
    ///
    /// How often: once per bar message on a core whose mounts opened an input (an input-only close, a seed, a
    /// moment's intake or arriving bar), past `RARE_INPUTS` or the book's keys; never on a core whose mounts read
    /// none.
    pub(crate) fn feed_inputs(&mut self, key: &SeriesKey, bars: &[Bar]) {
        // A bar its market traded in and no bar came for (an input with a calendar only): said once a hole,
        // `(mount, input, from, to)`, after the borrow below.
        let mut holes: Vec<(usize, usize, i64, i64)> = Vec::new();
        for (m, mi) in self.cold.inputs.slots_mut() {
            // a perp-metrics input hears no bar, whatever its key
            let hears = |s: &LiveInput| &s.key == key && s.perp_metrics.is_none();
            if !mi.set.inputs.iter().any(hears) {
                continue;
            }
            for (k, s) in Arc::make_mut(&mut mi.set).inputs.iter_mut().enumerate() {
                if !hears(&*s) {
                    continue;
                }
                for b in bars {
                    match s.bars.last_mut() {
                        Some(last) if b.timestamp < last.timestamp => {}
                        Some(last) if b.timestamp == last.timestamp => *last = b.clone(),
                        _ => {
                            if s.calendar.is_some() && s.interval_ms > 0 && b.timestamp > s.due_open
                            {
                                holes.push((m, k, s.due_open, b.timestamp));
                            }
                            s.bars.push(b.clone());
                            s.refresh_due();
                        }
                    }
                }
            }
        }
        if !holes.is_empty() {
            self.say_input_holes(&holes);
        }
    }

    /// **File a perp's re-read rows** ([`vike_execution::PerpMetricSeed`], decision 0328) into every mount input that
    /// reads its perp metrics: the seed is the merged tail of the series from its first row on, so what an input holds
    /// from that `ts` on is replaced by it (a producer that writes an older hour late, as `data.vike.io`'s daily panel
    /// does, lands in place).
    ///
    /// How often: once per `Ingest::PerpMetricSeed` (a host timer's re-read); never per bar.
    #[cold]
    #[inline(never)]
    pub(crate) fn feed_perp_metrics(&mut self, seed: vike_execution::PerpMetricSeed) {
        let key = seed.key();
        let Some(first) = seed.rows.first().map(|r| r.ts) else { return };
        let reads = |s: &LiveInput| s.perp_metrics.is_some() && s.key.instrument == key;
        for (_, mi) in self.cold.inputs.slots_mut() {
            if !mi.set.inputs.iter().any(reads) {
                continue;
            }
            for s in Arc::make_mut(&mut mi.set).inputs.iter_mut() {
                if s.key.instrument != key {
                    continue;
                }
                let Some(held) = s.perp_metrics.as_mut() else { continue };
                held.truncate(held.partition_point(|r| r.ts < first));
                held.extend_from_slice(&seed.rows);
            }
        }
    }

    /// Say each hole of `holes` (`(mount, input, from, to)`): the input's history has no bar from `from` to `to`
    /// while its calendar says its market traded then. Once a hole, at WARN and on the ring; the decisions while
    /// it was missing held their opening orders by name (`input_hold`).
    ///
    /// How often: once per [`Self::feed_inputs`] that found a hole in a calendar input's history.
    #[cold]
    #[inline(never)]
    fn say_input_holes(&mut self, holes: &[(usize, usize, i64, i64)]) {
        for &(m, k, from, to) in holes {
            let Some(mount) = self.hot.mount_ids.get(m) else { continue };
            let name = self.input_name(m, k).to_string();
            tracing::warn!(
                target: "vike_core::core",
                mount_id = %mount,
                input = %name,
                from_ms = from,
                to_ms = to,
                "INPUT GAP: the input has no bar for a span its market traded in; its history holds a hole there"
            );
            self.say_data(NoteCoreData::InputGap { mount, input: name, from, to });
        }
    }

    /// The input mount `index`'s decision at `close` still waits for (its index), `None` once each arrived: what a
    /// live moment closing then waits for (`runtime/moment.rs`).
    ///
    /// How often: per mount that reads inputs, per look of a live moment (its assembly, its completeness test, its
    /// timeout line); never for a mount that reads none.
    pub(crate) fn input_awaited(&self, index: usize, close: i64) -> Option<usize> {
        self.cold.inputs.slot(index)?.awaited(close)
    }

    /// [`Self::inputs_at`]'s read of the book.
    ///
    /// How often: once per [`Self::inputs_at`] on a core whose mounts read inputs (`RARE_INPUTS`); never on a core
    /// whose mounts read none.
    #[inline(never)]
    pub(in crate::runtime) fn inputs_of_at(&self, index: usize, at: i64) -> Option<InputsAt> {
        let mi = self.cold.inputs.slot(index)?;
        Some(InputsAt { at, set: Arc::clone(&mi.set) })
    }

    /// Mount `index`'s inputs as of the CLOSE of its own bar opened at `bar_timestamp`, where a bar step decides: one
    /// bit on a core whose mounts read none, as [`Self::inputs_at`].
    ///
    /// How often: once per bar step of a mount that has step extras (`lend_step_extras`) and once per bar step
    /// handed to a mount as one call (`deliver_bar_step`); a plain mount's step asks none.
    #[inline]
    pub(crate) fn inputs_at_close(&self, index: usize, bar_timestamp: i64) -> Option<InputsAt> {
        if self.rare & RARE_INPUTS == 0 {
            return None;
        }
        self.inputs_of_at_close(index, bar_timestamp)
    }

    /// [`Self::inputs_at_close`]'s read of the book.
    ///
    /// How often: once per [`Self::inputs_at_close`] on a core whose mounts read inputs (`RARE_INPUTS`).
    #[inline(never)]
    fn inputs_of_at_close(&self, index: usize, bar_timestamp: i64) -> Option<InputsAt> {
        let mi = self.cold.inputs.slot(index)?;
        let at = vike_marketdata::interval::bar_close(bar_timestamp, mi.bar_ms);
        Some(InputsAt { at, set: Arc::clone(&mi.set) })
    }

    /// **The STALE HOLD of mount `mount_index` at the decision `at`**: which input holds its opening orders
    /// (its newest bar closed more than two of its intervals before the instant judged), `None` while every
    /// input is fresh and for a mount that reads no input. The instant judged is the LATEST this mount
    /// decided at: time moves forward, so a lane stamping an earlier instant (a fill's own ts) cannot make a
    /// stale input look fresh. Allocates nothing; the stretch is said ONCE, at WARN and on the ring, when it
    /// starts, and once when the input is fresh again. Out of line: asked only of a mount lent inputs.
    ///
    /// How often: once per drain of a mount lent inputs; never for a mount that reads none.
    #[inline(never)]
    pub(crate) fn input_hold(&mut self, mount_index: usize, at: i64) -> Option<StaleInput> {
        let mi = self.cold.inputs.slot_mut(mount_index)?;
        mi.judged_at = mi.judged_at.max(at);
        let at = mi.judged_at;
        let stale = mi.set.inputs.iter().enumerate().find_map(|(k, s)| {
            let (closed, missing) = s.stale_at(at)?;
            Some(StaleInput { k, closed, at, missing })
        });
        let was = std::mem::replace(&mut mi.stale_said, stale.map(|s| s.k));
        if stale.map(|s| s.k) != was {
            self.say_input_staleness(mount_index, stale, was);
        }
        stale
    }

    /// The refusal of an opening order `stale` holds, built only for an order it refuses.
    ///
    /// How often: once per opening order a stale input refuses.
    #[cold]
    pub(crate) fn input_stale_refusal(
        &self,
        mount_index: usize,
        stale: StaleInput,
    ) -> super::refusals::RefusalCoreDrain {
        use super::refusals::RefusalCoreDrain as R;
        let StaleInput { k, closed, at, missing } = stale;
        // the input's name is the mount's own word for it (`Strategy::inputs`)
        let input = self.input_name(mount_index, k).to_string();
        match missing {
            None => R::InputStale { input, closed, at },
            Some(due) => R::InputMissing { input, due, closed, at },
        }
    }

    /// How often: once per line or refusal that names an input (a hole, a stale stretch, a refused order, a
    /// waiting moment); never per bar.
    pub(crate) fn input_name(&self, mount_index: usize, k: usize) -> &str {
        self.cold.inputs.slot(mount_index).map_or("", |mi| mi.set.names[k].as_str())
    }

    /// Say a stale stretch starting (or moving to another input), or ending.
    ///
    /// How often: once per change of the input that holds a mount (a stale stretch starting, moving or ending).
    #[cold]
    fn say_input_staleness(
        &mut self,
        mount_index: usize,
        now: Option<StaleInput>,
        was: Option<usize>,
    ) {
        let Some(mount) = self.hot.mount_ids.get(mount_index) else { return };
        let note = match (now, was) {
            (Some(StaleInput { k, closed, at, missing: None }), _) => {
                let name = self.input_name(mount_index, k).to_string();
                tracing::warn!(
                    target: "vike_core::core",
                    mount_id = %mount,
                    input = %name,
                    closed_ms = closed,
                    at_ms = at,
                    "INPUT STALE: the input's newest bar closed more than two of its intervals ago; the \
                     mount's OPENING orders are held until a fresh bar arrives, a reduce is not (said once)"
                );
                NoteCoreData::InputStale { mount, input: name, closed, at }
            }
            (Some(StaleInput { k, closed, at, missing: Some(due) }), _) => {
                let name = self.input_name(mount_index, k).to_string();
                tracing::warn!(
                    target: "vike_core::core",
                    mount_id = %mount,
                    input = %name,
                    closed_ms = closed,
                    due_ms = due,
                    at_ms = at,
                    "INPUT STALE: the input's bar for a span its market traded in is missing (a later bar came, or \
                     two of its bars of open market passed); the mount's OPENING orders are held until a fresh \
                     bar arrives, a reduce is not (said once)"
                );
                NoteCoreData::InputMissing { mount, input: name, due, at, closed }
            }
            (None, Some(k)) => {
                let name = self.input_name(mount_index, k).to_string();
                tracing::info!(
                    target: "vike_core::core",
                    mount_id = %mount,
                    input = %name,
                    "INPUT FRESH AGAIN: the mount's opening orders are no longer held"
                );
                NoteCoreData::InputFresh { mount, input: name }
            }
            (None, None) => return,
        };
        self.say_data(note);
    }

    /// Whether an order of `side`/`qty` on `symbol` OPENS on mount `mount_index`'s own book: anything but a
    /// covered reduce of the mount's OWN SHARE there (its ledger row, [`Self::mount_row_held`], the row the order's fill
    /// books into; never the account's position, which a hand trade moves: a stopped strategy may close what it holds
    /// while the operator holds the other side), by `vike_model::is_covered_reduce`, the risk gate's one predicate, the
    /// share and the size read on the engine's lot as the gate reads a reduce (`vike_model::reduce_on_lot`).
    ///
    /// How often: once per order judged under an opening hold (a stale input, a stopped or waiting mount) or on a coin
    /// still warming (`warming_hold`), and once per conditional arm a policy cancel judges; a mount under no hold asks
    /// none.
    pub(crate) fn opens_on_mount(
        &self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        side: i32,
        qty: f64,
    ) -> bool {
        // `symbol` is the strategy's name of the leg, its key: a leg named by its account is read on that account
        // by its symbol (decision 0293), every other name as before.
        let engine_index = self.leg_engine(mount_index, symbol, venue);
        let (symbol, _) = self.leg_order_target(mount_index, symbol);
        let position = self.mount_row_held(
            mount_index,
            engine_index,
            vike_model::InstrumentKey { venue, symbol },
        );
        // an order that does not oppose the share opens, and reads no lot
        if !vike_model::is_reducing_direction(side, position) {
            return true;
        }
        let lot = self.engine(engine_index).gate.limits.lot_for(symbol);
        let (position, qty) = vike_model::reduce_on_lot(side, position, qty, lot);
        !vike_model::is_covered_reduce(side, position, qty)
    }
}
