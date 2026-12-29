//! The core's BAR SERIES: [`BarHistory`], the closed bars of one series as the core holds and lends them, and
//! [`CoreSeries`], one entry of `CoreHot::bars` (that history, the forming bar, the symbol its bars are
//! stamped with). The map is keyed by the series' TYPED key (`vike_model::SeriesKey`: an `InstrumentKey` and a
//! `BarInterval`, `Copy`), so a bar's lookup hashes and compares no text, and hashed by
//! `vike_marketdata::WordHash` (seedless). A series' index in the map is its id: filed once
//! (`CoreThread::series_id`), never removed, so the fold of a bar reads its series by position after its one
//! lookup, and names it by that id and its typed instrument (`CoreSeries::key`, 16 bytes), never by its series
//! key: carrying the 24-byte key through a moment's phases cost a one-series bar 42 instructions more than
//! carrying nothing (measured 2026-11-30 on `core_stepper`'s `core` row).
//!
//! The role is three files: this page (its contract, the types the core's state holds, and two reads no backtest path
//! runs per bar, whose `#[inline(always)]` the cold fence refuses: `series_route`, a waiting moment's word to its
//! paper engines, and `series_id`, a seed's, a filing's and a forming bar's),
//! `crates/vike-core/src/runtime/hot/series.rs` (the backtest path: `bar_series_id`, `series_account`, `series_book`,
//! `mount_series_id`, `mount_bar_ms`) and `crates/vike-core/src/runtime/cold/series.rs` (the rare code: a route's
//! resolve, a numbered bar past one series and the core's bar lane, `BarLanes`, a series' filing, the per-mount
//! numbers a mount change resolves, the publish's bars).
//!
//! - **A live closed bar comes with its series' NUMBER** (`vike_execution::SeriesLaneNo`, stamped by its producer from
//!   its core's bar-lane registry, `vike_execution::SeriesLanes`), so a core of several series hashes no key per bar:
//!   `CoreThread::bar_series_id` reads the id at the number's index of `BarLanes::table`, after comparing the
//!   bar's key with the key that number first came with. A bar with no number, a seed and a forming bar find their
//!   series by the key (`CoreThread::series_id`), and so does a numbered bar whose key differs (a stale number:
//!   another lane's, or one stamped on another series; `CoreThread::bar_series_by_lane`): a number decides how fast a
//!   bar's series is found, never which. It is not the series id: the core files a series where it always did, as filing
//!   order decides a moment's member rank.
//! - **A history is the first `len` bars of a shared buffer.** A strategy step's `LiveBroker`, a held shared
//!   close and the published snapshot each take a clone (one `Arc` bump) and read the slice: nothing they hold
//!   moves under them.
//! - **A live series appends in place, and a publish costs it no copy.** The published snapshot holds the
//!   buffer until the next publish, so the bar after a publish finds it shared. It then moves onto the series'
//!   SPARE (the buffer the snapshot before last held, caught up by the bars it missed: one or two in a live
//!   run) and the shared one becomes the next spare. The history is copied only when the spare too is still
//!   held (a reader kept two snapshots), which every bar after a publish paid before this type: the copy made
//!   each bar cost O(history). Two buffers of each series stand after the first publish.
//! - **A stepped series reads its source in place** ([`BarHistory::over`], `crate::history::CoreStepper`'s
//!   `series`): the buffer is the caller's immutable bars, `len` how many of them have closed, and a close is
//!   `len + 1`. No bar is copied and the core holds no second copy of them.
//! - **Filing a series finds the mounts that name it by their typed keys** (`CoreThread::resolve_unfiled_mount_series`):
//!   each slot still waiting for its series compares its instrument, typed once at the mount's door
//!   (`CoreCold::mount_vs`), and its typed interval with the new key; no slot interns its symbol text or asks the
//!   map. Only a mount change asks the map, once per slot (`CoreThread::rebuild_mount_series`).

use std::ops::Deref;
use std::sync::Arc;

use vike_execution::ExecutionClient;
use vike_marketdata::Bar;
use vike_model::SeriesKey;

use super::CoreThread;

/// A series' MOMENT PLAN (`runtime/plans.rs`, decision 0308), its engines as the closed-bar lane routes them
/// ([`CoreSeries::route`]): `primary` is `CoreThread::account_of`'s (the venue's default account's engine, else its
/// first running account's that takes the symbol), `engines` is
/// `engines_of_venue(venue)` on a multi-account core and empty on any other, both as they stood at generation `plan`.
#[derive(Debug, Clone)]
pub(super) struct SeriesRoute {
    /// The plan generation it was resolved at ([`CoreHot::plan_gen`](super::CoreHot::plan_gen)): an account's start or stop moves it.
    pub(super) plan: u64,
    pub(super) primary: Option<usize>,
    /// `primary` when it takes the series' symbol (`Engine::accepts_symbol_key`), else `None`: the engine a moment's
    /// fills at the open (on a single-account core) and its closing price reach.
    pub(super) account: Option<usize>,
    pub(super) engines: Vec<usize>,
}

/// [`CoreSeries::mark_slots`]: the engine the closed-bar step wrote for, and the board cell index its write returned,
/// with the layout stamp it was found at (the board's generation).
#[derive(Debug, Clone, Copy)]
pub(crate) struct SeriesMarkSlots {
    pub(crate) engine: usize,
    pub(crate) slots: vike_execution::price_board::BarCloseSlots,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Series `id`'s engines for its closed bar: its account (`account_of`: the venue's default account, else its first
    /// running one) and, on a multi-account core, every engine of the venue (`engines_of_venue`), resolved when the
    /// series first closes a bar and again only after the plan generation moved ([`SeriesRoute::plan`]). The same
    /// answers the two lookups give; a
    /// debug build asks them again and asserts it.
    ///
    /// `inline(always)`: both moment folds read it per bar (P1), and out of line it costs a bar more than its body; F0
    /// 2026-12-08, the four series marks unmarked together: core-msg +12/bar.
    #[inline(always)]
    pub(crate) fn series_route(&mut self, id: usize) -> (Option<usize>, Vec<usize>) {
        let plan = self.hot.plan_gen;
        let Some((key, series)) = self.hot.bars.get_index(id) else { return (None, Vec::new()) };
        if let Some(route) = series.route.as_ref().filter(|r| r.plan == plan) {
            debug_assert_eq!(
                (route.primary, route.engines.clone()),
                self.route_now(key),
                "series {key:?}'s route moved with no writer moving the plan generation"
            );
            return (route.primary, route.engines.clone());
        }
        let key = *key;
        self.resolve_route(id, plan, &key)
    }

    /// The id of the series `key` names: its index in [`CoreHot::bars`](super::CoreHot::bars), filed on first sight with its instrument
    /// typed and its width parsed then (the module doc). One lookup, of `Copy` values; a core of ONE series (every
    /// single-mount node and run) whose key is the very key filed (its venue, its symbol's handle at the same address
    /// and its interval) answers here with no call. Anything else, one text in two tables included, takes the map's lookup:
    /// a function whose hashed half LLVM may inline into it, and a bar message then paid that larger body's entry
    /// for a compare (measured 2026-12-02, F0 `core-msg --idle`: +9 instr/bar from a change that touched no line
    /// of it); a compare by `Symbol`'s `==` here could call `bcmp`, so it paid a frame (+2). `inline(always)`: the
    /// typed interval's compare (a tag, a count and a unit where a handle was one word) tipped LLVM into calling it
    /// out of line, a frame per bar message (F0 2026-12-05, `core-msg`: +11 instr/bar).
    #[inline(always)]
    pub(crate) fn series_id(&mut self, key: SeriesKey) -> usize {
        if self.hot.bars.len() == 1
            && self.hot.bars.get_index(0).is_some_and(|(filed, _)| {
                filed.instrument.venue == key.instrument.venue
                    && std::ptr::eq(
                        filed.instrument.symbol.as_str(),
                        key.instrument.symbol.as_str(),
                    )
                    && filed.interval == key.interval
            })
        {
            return 0;
        }
        if let Some(id) = self.hot.bars.get_index_of(&key) {
            return id;
        }
        self.file_series(key)
    }
}

/// The closed bars of one series: the first `len` bars of a shared buffer (the module doc). Reads as the
/// slice; a clone is a refcount.
#[derive(Debug, Clone, Default)]
pub struct BarHistory {
    buf: Arc<Vec<Bar>>,
    len: usize,
}

impl BarHistory {
    /// A history over `source` with no bar closed yet: each [`Self::advance`] closes the next.
    pub(crate) fn over(source: Arc<Vec<Bar>>) -> Self {
        BarHistory { buf: source, len: 0 }
    }

    /// The bars, oldest first. `inline`, as [`Deref::deref`] here.
    #[inline]
    pub fn as_slice(&self) -> &[Bar] {
        &self.buf[..self.len]
    }

    /// Whether `a` and `b` are one series' history at one length (two lends of it), as `Arc::ptr_eq` tells two
    /// handles of one buffer. Two empty histories made apart are not.
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.buf, &b.buf) && a.len == b.len
    }

    /// This history made `series`' own length when both are handles of one buffer (`true`: no refcount moved), what a
    /// clone of `series` would be; `false`, and nothing changes, for another buffer.
    pub(crate) fn follow(&mut self, series: &BarHistory) -> bool {
        let same = Arc::ptr_eq(&self.buf, &series.buf);
        if same {
            self.len = series.len;
        }
        same
    }

    /// The newest bar, `None` while the history holds none: the slice's `last` with ONE bound check, where the
    /// slice's takes [`Self::as_slice`]'s and its own (`len` never passes the buffer's: every writer keeps it there).
    /// No inherent `len` beside it: one, read off the field, moved the registers of the order deliveries that ask it
    /// (`deliver_to_slot`: F0 2026-12-08, +5 instructions an order on the tick rows).
    pub(crate) fn last(&self) -> Option<&Bar> {
        self.buf.get(self.len.wrapping_sub(1))
    }

    /// The index of the newest bar, read off the field: what a bar step writes as its index and tests its warmup by
    /// (`bar_step_call!`), on a history that holds its bar, with no bound check, where the slice's `len` takes
    /// [`Self::as_slice`]'s. Named apart from `len` for [`Self::last`]'s reason.
    ///
    /// How often: once per bar step a strategy is called on (`bar_step_call!`).
    pub(crate) fn last_index(&self) -> usize {
        self.len - 1
    }

    /// The source bar that closes next, `None` past the source's end or once the history left it (a bar
    /// message filed onto the series).
    pub(crate) fn upcoming(&self) -> Option<&Bar> {
        self.buf.get(self.len)
    }

    /// [`Self::upcoming`] read in `source`, this history's whole buffer ([`Self::source`]) as a HISTORY RUN holds it
    /// apart (`crate::runtime::RunMember::source`): the bar borrowed from the run's hold, not from this history, and
    /// found with no read through the buffer's refcount.
    ///
    /// How often: once per member of each step of a run of several series (`run_step`).
    pub(crate) fn upcoming_in<'s>(&self, source: &'s [Bar]) -> Option<&'s Bar> {
        debug_assert!(
            std::ptr::eq(source, self.buf.as_slice()),
            "a run's source is its history's buffer"
        );
        source.get(self.len)
    }

    /// The whole buffer this history is the first bars of: the bars it closed and the source's bars still to close.
    ///
    /// How often: once per member of a run of several series, at its start (`CoreThread::run_members`).
    pub(crate) fn source(&self) -> &[Bar] {
        &self.buf
    }

    /// Close [`Self::upcoming`].
    pub(crate) fn advance(&mut self) {
        assert!(self.len < self.buf.len(), "a series' source has no bar left to close");
        self.len += 1;
    }

    /// How many of the source's bars this history has not closed (`0` once the source is spent or left).
    pub(crate) fn left(&self) -> usize {
        self.buf.len() - self.len
    }

    /// The source's bars this history has not closed, [`Self::upcoming`] first ([`Self::left`] of them).
    ///
    /// How often: once per segment of a converting history run (`CoreThread::run_intake_steps`), and once at each end
    /// of every other run.
    pub(crate) fn ahead(&self) -> &[Bar] {
        &self.buf[self.len..]
    }

    /// A HISTORY RUN's lend (`crate::history::CoreStepper::run`): this history, a refcount of the source of the
    /// series whose own history is `series` that the run holds for the whole run, made `series` with its next bar LAST
    /// (what that bar's fold lends every phase), and that bar's open time; `None` once `series` has no source bar left
    /// (spent, or left for a buffer of its own: then the run has nothing to fold in place). So no refcount moves per bar.
    pub(crate) fn through_next(&mut self, series: &BarHistory) -> Option<i64> {
        let open = series.upcoming()?.timestamp;
        debug_assert!(Arc::ptr_eq(&self.buf, &series.buf), "a run's history is its series' source");
        self.len = series.len + 1;
        Some(open)
    }

    /// A HISTORY RUN's own position moved on: the source's next bar made this history's last with no series read,
    /// where [`Self::through_next`] reads the series'. Right while the run's last step's bar joined the series (the
    /// run's caller says when it may not have); a debug build of the run checks it ([`Self::is_next_of`]).
    pub(crate) fn step_on(&mut self) {
        debug_assert!(self.len < self.buf.len(), "a run's source has no bar left to step on to");
        self.len += 1;
    }

    /// Whether this history is `series` with its next source bar LAST, what [`Self::through_next`] makes it: a run's
    /// debug check of its own position ([`Self::step_on`]).
    pub(crate) fn is_next_of(&self, series: &BarHistory) -> bool {
        Arc::ptr_eq(&self.buf, &series.buf)
            && self.len == series.len + 1
            && self.len <= self.buf.len()
    }

    /// The history as the read model publishes it (`vike_execution::BarSeries::closed`): the buffer itself
    /// when the history is all of it (every live series, a stepped one whose source is spent), else a copy.
    pub(crate) fn published(&self) -> Arc<Vec<Bar>> {
        if self.len == self.buf.len() {
            Arc::clone(&self.buf)
        } else {
            Arc::new(self.as_slice().to_vec())
        }
    }
}

impl Deref for BarHistory {
    type Target = [Bar];

    /// `inline`: a caller in another codegen unit otherwise calls it through the GOT, an order delivery's `len()` among
    /// them (`dispatch_order_events`; F0 2026-12-23, `folio-core 10000 100`: 20 instructions a step fewer with the mark).
    #[inline]
    fn deref(&self) -> &[Bar] {
        self.as_slice()
    }
}

impl From<Vec<Bar>> for BarHistory {
    /// The whole of `bars`, moved in.
    fn from(bars: Vec<Bar>) -> Self {
        let len = bars.len();
        BarHistory { buf: Arc::new(bars), len }
    }
}

/// One series the core holds (`CoreHot::bars`): the module doc.
#[derive(Debug)]
pub(crate) struct CoreSeries {
    pub(crate) closed: BarHistory,
    pub(crate) forming: Option<Bar>,
    /// The series' instrument, typed once when it was filed: the closed-bar step's account mark, board cell,
    /// conditional book and position read name it by this key and read no text, and a closed bar that names no
    /// symbol is stamped with its symbol.
    pub(crate) key: vike_model::InstrumentKey,
    /// The engines a closed bar of this series reaches, resolved by the venue's TEXT once and then kept until the
    /// plan generation moves ([`CoreThread::series_route`]): the closed-bar lane compares no venue text per bar.
    pub(super) route: Option<SeriesRoute>,
    /// Where the closed-bar step last wrote this series' mark to close, for the engine it wrote: the price-board
    /// cell's index (the one store of a bar's close and the account mark's last price), with the layout stamp it was
    /// found at. The next close writes there with no key compared while the stamp stands, by handle-checked hint when
    /// it moved, else finds it again (`PriceBoard::set_bar_close_slot`): the lane hashes nothing per bar.
    pub(crate) mark_slots: Option<SeriesMarkSlots>,
    /// The series' bar length in ms, its interval's width read once when it was filed (`0`: the interval has none):
    /// when a bar of it closes (`bar.timestamp + bar_ms`) and which interval a moment's paper book takes.
    pub(crate) bar_ms: i64,
    /// Whether another interval of the same `(venue, symbol)` is filed beside this series: only then does a moment
    /// ask which bar the symbol's paper book takes (`CoreThread::book_bar`).
    pub(crate) siblings: bool,
    /// The moment plan's third fact beside [`Self::route`], written with it: the position of the series' book in the
    /// account's client (`ExecutionClient::book_index`; `u32::MAX` where it answered none, or past `u32`), which the
    /// fills at the open hand to `ExecutionClient::on_bar_sides_at`, so a multi-book paper client finds the book with
    /// no hash. The client checks it, so a book its maker opened since (no generation moves for it) is found by the
    /// bar's symbol. A `u32` beside `siblings` on purpose: it sits in the entry's padding, and an 8-byte field that grew
    /// the entry cost a one-symbol core +2 and +5 instr/bar idle (2026-11-28, measured on main with the field unused).
    pub(super) book: u32,
    /// The buffer the history left when a clone held it, whose first `spare_valid` bars are still the history's.
    spare: Option<Arc<Vec<Bar>>>,
    spare_valid: usize,
}

impl CoreSeries {
    /// An empty series of instrument `key`, with no bar length and no sibling until `CoreThread::series_id` files it.
    pub(crate) fn new(key: vike_model::InstrumentKey) -> Self {
        CoreSeries {
            closed: BarHistory::default(),
            forming: None,
            key,
            route: None,
            mark_slots: None,
            bar_ms: 0,
            siblings: false,
            book: u32::MAX,
            spare: None,
            spare_valid: 0,
        }
    }

    /// Append `bar` to the history.
    pub(crate) fn push(&mut self, bar: Bar) {
        self.write(|bars| bars.push(bar));
        self.closed.len += 1;
    }

    /// Replace the history's last bar (a window that closed again), when it has one.
    pub(crate) fn replace_last(&mut self, bar: Bar) {
        let Some(at) = self.closed.len.checked_sub(1) else { return };
        self.write(|bars| bars[at] = bar);
        self.spare_valid = self.spare_valid.min(at);
    }

    /// Replace the whole history with `bars` (a REST warmup backfill).
    pub(crate) fn seed(&mut self, bars: Vec<Bar>) {
        self.closed = BarHistory::from(bars);
        self.spare_valid = 0;
    }

    /// `op` on the history as a vector the core may write, of exactly its bars: its own buffer while no clone holds
    /// it, else the spare caught up (the module doc), else a copy ([`Self::own_buffer`], out of this line: every
    /// closed bar asks this, and the copy's loops in it moved what its plain path kept in registers). One `get_mut`
    /// on the plain path: `make_mut` inlined its copy of the bars (never taken here), which moved how this line's
    /// registers fell (F0 2026-12-10). `op` rather than a returned vector, which the borrow checker refuses here.
    fn write<R>(&mut self, op: impl FnOnce(&mut Vec<Bar>) -> R) -> R {
        let len = self.closed.len;
        let bars = match Arc::get_mut(&mut self.closed.buf) {
            Some(bars) => bars,
            None => self.own_buffer(),
        };
        // A stepped series that leaves its source: the source's later bars are never read again.
        bars.truncate(len);
        op(bars)
    }

    /// [`Self::write`]'s rare half, when a clone holds the buffer: the spare caught up, else a copy, in its place, and
    /// that buffer (its own: `make_mut` copies nothing).
    #[cold]
    #[inline(never)]
    fn own_buffer(&mut self) -> &mut Vec<Bar> {
        let len = self.closed.len;
        let caught_up = self.spare.take().and_then(|mut spare| {
            let bars = Arc::get_mut(&mut spare)?;
            bars.truncate(self.spare_valid);
            bars.extend_from_slice(&self.closed.buf[self.spare_valid..len]);
            Some(spare)
        });
        let fresh = caught_up.unwrap_or_else(|| Arc::new(self.closed.buf[..len].to_vec()));
        let held = std::mem::replace(&mut self.closed.buf, fresh);
        // The buffer a clone holds is the next spare when it is this series' own; a source is its caller's.
        if held.len() == len {
            self.spare = Some(held);
            self.spare_valid = len;
        }
        Arc::make_mut(&mut self.closed.buf)
    }
}
