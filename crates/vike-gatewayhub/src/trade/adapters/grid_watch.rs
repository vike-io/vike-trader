//! **The grid DETECTOR** (decision 0337, the owner's ruling of 2026-12-20): only this daemon reads a venue's grid
//! (decision 0164), and it hands the datahub only a DIFFERENCE from the datahub's kept row. The datahub records it and
//! every reader reads the datahub. It replaces the 10-minute re-read of every venue's whole list that refreshed the
//! lent cells before.
//!
//! * **The WATCH SET** ([`GridWatchWhy`]) is every symbol traded: each started adapter's mounted symbol and declared
//!   legs (`Mounted`), each symbol a lease committed (`Told`; a given-back one leaves), and each symbol a lease's
//!   reconcile reads show a position or an order in (`Position`, `Order`: replaced at each such read). Per account, so
//!   one account's leaving never drops another's symbol. At most [`super::grid_cells::MAX_CELLS`] symbols.
//! * **The PERIODIC pass** ([`GridCells::plan`], [`GRID_WATCH_EVERY`]: every four hours, the owner's ruling of
//!   2026-12-20) reads each watched symbol once a pass, the reads of a venue spread evenly over the four hours (one
//!   every `GRID_WATCH_EVERY / n`), never a burst. A symbol the venue answers alone is read alone (its ONE-INSTRUMENT
//!   read); the symbols of a venue lane with no such read (binance's USDⓈ-M and COIN-M books, aster's perpetuals,
//!   hyperliquid's dexes, okx's swaps) share ONE whole-lane read a pass, however many are watched. Which read a
//!   public symbol takes is its facts spec's (`super::symbol_facts::SymbolPropertiesCache::grid_lane`), so the detector
//!   and the door read alike. An ACCOUNT-read venue is read through the door's own facts of the account
//!   ([`account_reader`]): oanda its whole list, fxcm its session's Offers table and dukascopy its sidecar's list once a
//!   pass for every watched symbol (fxcm and dukascopy ask the venue nothing), alpaca, ig and ibkr one instrument at a
//!   time ([`account_reads_whole_list`]); ctrader one instrument at a time too, over the account's RUNNING exec session
//!   ([`session_reader`]), never the door's listing, a one-shot session of its own (a dial and two auths). Each read
//!   spends the venue's REST read meter (`crate::budget::reads::spend_read`, class `Bulk`), and a read it refuses is
//!   skipped.
//! * **Only a difference is handed over.** A read is compared with the datahub's row (`vike_catalog::kept_list_now`,
//!   then `kept_row_of`) on its whole grid (tick, lot, min and max qty, min notional, contract value, the tiered tick)
//!   and its status (listed or not, and the venue's own contract word); an equal read sends nothing and drops any
//!   difference of the symbol still waiting (the datahub holds what the venue says).
//! * **The INSTANT path**: a venue's reject of an order on a watched symbol re-reads that one symbol at once
//!   ([`GridCells::rejected`]), single-flight and at most once per [`INSTANT_REREAD_MIN`], so a burst of rejects costs
//!   one read; an ibkr start reads the kept rows it trusts at once, once a process, so a row gets its price bands at
//!   the symbol's first start ([`GridCells::read_at_first_start`]); a venue's own grid event hands its values over
//!   with no read at all ([`GridCells::announced`], which
//!   the bridges reach through the sink the daemon installs, [`grid_event_sink`]: ctrader's symbol-changed event and
//!   fxcm's Offers rows).
//! * **SUPERSEDED** (rule 4: never sign on a grid older than one the venue announced): between a difference and the
//!   datahub's [`GridRecorded`] the symbol signs only an order that lies on the ANNOUNCED grid
//!   ([`GridCells::order_refusal`], asked by the dispatch thread before the adapter): its price on the tick there, its
//!   size on the lot and over the minimums. Anything else is refused in words (`RefusalGatewayhubTrade::GridMoved`),
//!   never truncated. The common path is one atomic load: no symbol superseded, nothing is looked up.
//! * **The datahub's record moves the cells**: [`GridCells::recorded`] reads the datahub's row and stores it into
//!   every following cell of the symbol, and the symbol is no longer superseded. The latest unrecorded difference of
//!   each symbol is kept and sent again on every new `grid_changes` stream (`crate::server::grid_changes`). A row the
//!   datahub wrote with no difference of this daemon's to answer (an operator's refresh, the daily update) reaches the
//!   cells at the first door ask of the symbol ([`GridCells::door_grid`]: the tradehub's follower re-reads it at once
//!   on the datahub's `GridMoved` push), else at the kept list's own re-read ([`GridCells::follow_kept`], every
//!   `vike_catalog::KEPT_LIST_REREAD`).
//! * **The cells LEAD the engine, and a moved cell judges what the engine still rounds on the old grid**: the door
//!   answers a lent symbol on its cell's grid ([`GridCells::door_grid`]), so the tradehub's follower can tell the engine
//!   only a grid the wire already signs on (a FINER grid the engine rounded on is never truncated onto the cell's old
//!   one); and for [`MOVED_CHECK_FOR`] after a cell moves, an order off its new grid (a COARSER grid the engine has not
//!   taken yet) is refused in words at [`GridCells::order_refusal`], never truncated onto it.
//! * **A cell is LENT the datahub's row** ([`GridCells::datahub_grid`]): a symbol the datahub holds no row of is the
//!   AUTO-FETCH (`super::grid_start`'s rule): read from the venue once and handed over as a NEW difference (cause
//!   `Start`), the cell lent the venue's grid and the symbol superseded until the datahub records it.
//! * **A failed read hands nothing over**: the row stands and the next pass asks again; a run of failures is said once
//!   at `warn`, then every tenth. A venue value no order can stand on (a NaN or zero tick or lot) is refused the same
//!   way. Each failure is answered by symbol, typed ([`GridReadFailed`]: the door's refusal, no usable grid, or, to a
//!   start, no such symbol), which a mount's start words its refusal from (`super::grid_start`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{
    GridChange, GridChangeCause, GridRecorded, GridStatus, SymbolPropertiesRefusal,
    SymbolPropertiesRefusalCode, SymbolPropertiesWire,
};
use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_model::{Instrument, OrderRequest, SymbolProperties, Venue, VenueNetwork};
use vike_venues::BudgetClass;

use super::grid_cells::{GridCells, MAX_CELLS, lent_venue};
use super::symbol_facts::{SymbolPropertiesCache, coded};
use crate::budget::ledger::Budget;
use crate::budget::mode::BudgetAdmission;
use crate::budget::reads::spend_read;

/// How often each watched symbol is read (decision 0337's periodic pass): every four hours (the owner's ruling of
/// 2026-12-20; the spec said hourly), so a day costs 6 reads per one-instrument symbol and 6 per whole lane.
pub const GRID_WATCH_EVERY: Duration = Duration::from_secs(4 * 3600);

/// The least time between two instant re-reads of one symbol: a burst of rejects costs one read.
pub const INSTANT_REREAD_MIN: Duration = Duration::from_secs(60);

/// A run of failed reads is said at the first, then at every this many.
const FAILURES_SAID_EVERY: u64 = 10;

/// **How long after a lent cell MOVED an order on its symbol is still judged on the cell's new grid**
/// ([`GridCells::order_refusal`]): the cell leads the engine (the door states the cell's grid, so the tradehub's
/// follower tells the engine only a grid the wire already signs on), and an order the engine still rounded on the old
/// grid is refused in words, never truncated onto the new one. Past the longest the follower takes to tell the engine
/// (its `GRID_CATCH_UP`, a quarter of an hour). A check only: an order already on the new grid is signed.
pub const MOVED_CHECK_FOR: Duration = Duration::from_secs(15 * 60);

/// Why a symbol is watched (the module doc). Each is held per account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GridWatchWhy {
    /// A started adapter's mounted symbol or declared leg.
    Mounted,
    /// A symbol a lease committed (`TradeUp::SymbolProperties` with `probe: false`), until it gives it back.
    Told,
    /// A position the account's reconcile read shows.
    Position,
    /// An order the account's reconcile read shows.
    Order,
}

/// One read of a symbol's grid: the venue's units (the kept row's), the order's view of it, and the whole row when
/// the read gave one.
#[derive(Debug, Clone)]
pub struct GridRead {
    /// The grid in the venue's units, compared with the datahub's row.
    pub grid: SymbolProperties,
    /// The grid an ORDER is judged on while the symbol is superseded: the door's answer of it (okx's base units, the
    /// facts' view); `None` when the door would not answer it, and then every order on it is refused.
    pub engine: Option<SymbolProperties>,
    /// The venue's whole row, when the read gave one.
    pub row: Option<Instrument>,
}

/// How a venue's symbol is read NOW: `Ok(None)` when the venue lists no such symbol (the public reader's live list, a
/// session's answer), the door's typed refusal when the read failed (`NoInstrument`: the account's own list has no such
/// symbol). `fresh`: ask the venue, not a listing kept for the door.
pub type GridReadOf =
    Arc<dyn Fn(&str, bool) -> Result<Option<GridRead>, SymbolPropertiesRefusal> + Send + Sync>;

/// **Why a read of one symbol handed nothing over** ([`GridCells::read_slot`]'s answer, which a mount's start words its
/// refusal from: `super::grid_start`).
#[derive(Debug, Clone, PartialEq)]
pub enum GridReadFailed {
    /// The door's (or the venue's) refusal of the read, typed.
    Refused(SymbolPropertiesRefusal),
    /// The venue stated no tick or lot an order can stand on (a NaN, zero or negative one).
    NoUsableGrid,
    /// The venue answered that it lists no such symbol (a reader's `Ok(None)`: the public reader's live list, or a
    /// session's) to a mount's start: final, and a start never delists.
    NotListed,
}

/// The whole lane a symbol is read in, or `None` when the venue answers it alone.
pub type GridLaneOf = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The datahub's kept row of a symbol (venue, the engine's spelling, the venue's own name when the read gave one).
pub type KeptRowOf = Arc<dyn Fn(Venue, &str, Option<&str>) -> Option<Instrument> + Send + Sync>;

/// The grid the door answers a lent venue's symbol on, in the venue's units ([`GridCells::door_grid`], through
/// [`door_grids`]).
pub type DoorGridOf = Arc<dyn Fn(Venue, &str) -> Option<SymbolProperties> + Send + Sync>;

/// How one venue's symbols are read.
#[derive(Clone)]
pub struct VenueGridReader {
    /// A symbol's read.
    pub read: GridReadOf,
    /// Its lane.
    pub lane: GridLaneOf,
}

/// What the detector reads with: each venue's reader, the datahub's rows (`None`: the process's kept lists) and the
/// REST read budget (`None`: nothing is spent).
#[derive(Default)]
pub struct GridReaders {
    venues: HashMap<Venue, VenueGridReader>,
    kept: Option<KeptRowOf>,
    budget: Option<Arc<Budget>>,
}

/// The watch set and the differences waiting for the datahub.
#[derive(Default)]
pub struct GridWatchState {
    watched: HashMap<(Venue, String), Watched>,
    pending: HashMap<(Venue, String), Pending>,
    /// The symbols whose lent cells moved within [`MOVED_CHECK_FOR`]: the order grid each order is judged on, and until
    /// when.
    moved: HashMap<(Venue, String), (SymbolProperties, Instant)>,
    /// The last difference's number: a stream sends the ones above what it sent.
    seq: u64,
    /// Reads failed in a row.
    failures: u64,
    /// The symbols a start trusted the datahub's row of without reading the venue ([`GridCells::read_first`]): the NEXT
    /// pass reads each at its start, so a kept grid waits at most one [`GRID_WATCH_EVERY`] for its re-read.
    unread: HashSet<(Venue, String)>,
    /// The symbols a start of this process has read at once, or read for want of a row
    /// ([`GridCells::read_at_first_start`]): each once a process.
    first_read: HashSet<(Venue, String)>,
}

impl GridWatchState {
    /// How many symbols the order path judges: the superseded and the recently moved.
    fn checked(&self) -> usize {
        self.pending.len() + self.moved.len()
    }
}

#[derive(Default)]
struct Watched {
    why: BTreeSet<(GridWatchWhy, String)>,
    /// The last instant re-read, and whether one runs now.
    reread_at: Option<Instant>,
    rereading: bool,
}

struct Pending {
    change: GridChange,
    engine: Option<SymbolProperties>,
    seq: u64,
}

/// One read of the periodic pass: `at` after the pass starts, of `symbols` of `venue` (one symbol, or every watched
/// symbol of `lane`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridSlot {
    /// When, from the pass's start.
    pub at: Duration,
    /// The venue.
    pub venue: Venue,
    /// The whole lane read, `None` for a symbol's own read.
    pub lane: Option<String>,
    /// The symbols the read answers.
    pub symbols: Vec<String>,
}

/// One read of a pass: its lane (`None`: a symbol's own read) and the symbols it answers.
type ReadUnit = (Option<String>, Vec<String>);

/// `symbols` of one venue as its reads, in their order: one per whole lane (`reader.lane`), one per symbol the venue
/// answers alone.
fn read_units(
    reader: &VenueGridReader,
    symbols: impl IntoIterator<Item = String>,
) -> Vec<ReadUnit> {
    let mut units: Vec<ReadUnit> = Vec::new();
    for symbol in symbols {
        match (reader.lane)(&symbol) {
            Some(lane) => match units.iter_mut().find(|(l, _)| l.as_ref() == Some(&lane)) {
                Some((_, of_lane)) => of_lane.push(symbol),
                None => units.push((Some(lane), vec![symbol])),
            },
            None => units.push((None, vec![symbol])),
        }
    }
    units
}

/// [`GridCells::start_slots`] of `reader`.
pub(super) fn start_slots_of(
    reader: &VenueGridReader,
    venue: Venue,
    symbols: &[&str],
) -> Vec<GridSlot> {
    read_units(reader, symbols.iter().map(|s| (*s).to_string()))
        .into_iter()
        .map(|(lane, symbols)| GridSlot { at: Duration::ZERO, venue, lane, symbols })
        .collect()
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl GridCells {
    /// `venue`'s symbols read by `reader` from now on.
    pub fn read_with(&self, venue: Venue, reader: VenueGridReader) {
        lock(&self.readers).venues.insert(venue, reader);
    }

    /// Whether this table reads `venue`'s grids ([`Self::read_with`]).
    #[must_use]
    pub fn reads(&self, venue: Venue) -> bool {
        lock(&self.readers).venues.contains_key(&venue)
    }

    /// The reader [`Self::read_with`] installed for `venue`.
    pub(super) fn reader_of(&self, venue: Venue) -> Option<VenueGridReader> {
        lock(&self.readers).venues.get(&venue).cloned()
    }

    /// Every public-list venue ([`lent_venue`]) read through `facts`, on its MAINNET list ([`public_reader`]).
    pub fn read_public(&self, facts: &Arc<SymbolPropertiesCache>) {
        for venue in Venue::BRIDGES.iter().copied().filter(|v| lent_venue(*v)) {
            self.read_with(venue, public_reader(facts, venue));
        }
    }

    /// The datahub's rows read by `kept` (a test's), not the process's kept lists.
    pub fn kept_from(&self, kept: KeptRowOf) {
        lock(&self.readers).kept = Some(kept);
    }

    /// Every read spends `budget`'s REST read meter.
    pub fn spend_on(&self, budget: Arc<Budget>) {
        lock(&self.readers).budget = Some(budget);
    }

    /// **`symbol` of `venue` watched for `why` by `account`** (`on`), or no longer.
    pub fn watch(&self, venue: Venue, symbol: &str, why: GridWatchWhy, account: &str, on: bool) {
        if symbol.is_empty() {
            return;
        }
        let tag = (why, account.to_string());
        let mut w = lock(&self.watch);
        let key = (venue, symbol.to_string());
        if on {
            if !w.watched.contains_key(&key) && w.watched.len() >= MAX_CELLS {
                tracing::warn!(%venue, symbol, "the grid watch set is full: this symbol's grid is not watched");
                return;
            }
            w.watched.entry(key).or_default().why.insert(tag);
        } else if let Some(watched) = w.watched.get_mut(&key) {
            watched.why.remove(&tag);
            if watched.why.is_empty() {
                w.watched.remove(&key);
                w.unread.remove(&key);
            }
        }
    }

    /// **`symbols` of `venue` are read first in the next pass** (`super::grid_start`: a start that trusted the datahub's
    /// row of each and read nothing): the pass after this one reads them at its start, before its spread, so a kept grid
    /// (a facts-grid recorded long ago included) waits at most one [`GRID_WATCH_EVERY`]. A symbol's next read of any
    /// cause takes it off.
    pub fn read_first(&self, venue: Venue, symbols: &[&str]) {
        let mut w = lock(&self.watch);
        for symbol in symbols.iter().filter(|s| !s.is_empty()) {
            if w.unread.len() < MAX_CELLS {
                w.unread.insert((venue, (*symbol).to_string()));
            }
        }
    }

    /// **`account`'s symbols of `venue` held for `why` are exactly `symbols`** (a reconcile read's positions or orders).
    pub fn hold(
        &self,
        venue: Venue,
        account: &str,
        why: GridWatchWhy,
        symbols: impl IntoIterator<Item = String>,
    ) {
        let symbols: HashSet<String> = symbols.into_iter().filter(|s| !s.is_empty()).collect();
        let tag = (why, account.to_string());
        let mut w = lock(&self.watch);
        for ((v, s), watched) in &mut w.watched {
            if *v == venue && !symbols.contains(s) {
                watched.why.remove(&tag);
            }
        }
        w.watched.retain(|_, watched| !watched.why.is_empty());
        drop(w);
        for symbol in symbols {
            self.watch(venue, &symbol, why, account, true);
        }
    }

    /// The watched symbols, by venue word then symbol.
    #[must_use]
    pub fn watched(&self) -> Vec<(Venue, String)> {
        let mut out: Vec<(Venue, String)> = lock(&self.watch).watched.keys().cloned().collect();
        out.sort_by(|a, b| (a.0.word(), &a.1).cmp(&(b.0.word(), &b.1)));
        out
    }

    /// **The periodic pass's reads** over `every` (the module doc): per venue, one read per symbol the venue answers alone
    /// and one per whole lane, spread evenly over `every`, except that a read of a symbol a start trusted unread
    /// ([`Self::read_first`]) comes at the pass's start; a venue with no reader is not read. Sorted by time.
    #[must_use]
    pub fn plan(&self, every: Duration) -> Vec<GridSlot> {
        let unread = lock(&self.watch).unread.clone();
        let readers = lock(&self.readers).venues.clone();
        let mut by_venue: Vec<(Venue, Vec<String>)> = Vec::new();
        for (venue, symbol) in self.watched() {
            if !readers.contains_key(&venue) {
                continue;
            }
            match by_venue.iter_mut().find(|(v, _)| *v == venue) {
                Some((_, symbols)) => symbols.push(symbol),
                None => by_venue.push((venue, vec![symbol])),
            }
        }
        let mut slots = Vec::new();
        for (venue, symbols) in by_venue {
            let of_venue = read_units(&readers[&venue], symbols);
            let n = u32::try_from(of_venue.len()).unwrap_or(u32::MAX);
            for (i, (lane, symbols)) in (0u32..).zip(of_venue) {
                let first = symbols.iter().any(|s| unread.contains(&(venue, s.clone())));
                let at = if first { Duration::ZERO } else { every * i / n };
                slots.push(GridSlot { at, venue, lane, symbols });
            }
        }
        slots.sort_by_key(|slot| slot.at);
        slots
    }

    /// **A start's reads of `symbols` of `venue`, all at once** (`super::grid_start`): [`Self::plan`]'s grouping, one
    /// read per whole lane and one per symbol the venue answers alone, so each read is one slot and spends one token
    /// of the read budget. Empty for a venue with no reader.
    #[must_use]
    pub fn start_slots(&self, venue: Venue, symbols: &[&str]) -> Vec<GridSlot> {
        self.reader_of(venue)
            .map_or_else(Vec::new, |reader| start_slots_of(&reader, venue, symbols))
    }

    /// **One read of the pass, or of the instant path**: the slot's read (fresh: the venue is asked, never a listing
    /// kept for the door), each symbol compared with the datahub's row; a difference is handed over, an equal read
    /// settles the symbol, a failure hands nothing over and is answered, by symbol. A venue that no longer lists a
    /// symbol hands its delisting over, except to a mount's start (cause `Start`), which only refuses. A start's
    /// failure is said by the start's own refusal, never in the pass's words. `None` when the read budget refused the
    /// read: the venue was not asked.
    pub fn read_slot(
        &self,
        slot: &GridSlot,
        cause: GridChangeCause,
    ) -> Option<Vec<(String, GridReadFailed)>> {
        self.read_slot_by(self.reader_of(slot.venue).as_ref(), slot, cause, true)
    }

    /// [`Self::read_slot`] through `reader` (a starting account's own, `super::grid_start`), not the one installed for
    /// the slot's venue. `spend`: the read spends a token of the read budget (a start's re-ask of a read the facts'
    /// lookup budget turned away does not: that read asked the venue nothing, and its token is spent already).
    pub(super) fn read_slot_by(
        &self,
        reader: Option<&VenueGridReader>,
        slot: &GridSlot,
        cause: GridChangeCause,
        spend: bool,
    ) -> Option<Vec<(String, GridReadFailed)>> {
        let budget = lock(&self.readers).budget.clone().filter(|_| spend);
        let (Some(reader), Some(first)) = (reader, slot.symbols.first()) else {
            return Some(Vec::new());
        };
        let start = cause == GridChangeCause::Start;
        // A start's failures are its refusal's words; the pass's ("the next pass asks again") are not said beside them.
        let failed_read = |symbol: &str, why: &str| {
            if !start {
                self.read_failed(slot.venue, symbol, why);
            }
        };
        if let Some(budget) = budget
            && spend_read(&budget, slot.venue.word(), first, BudgetClass::Bulk, 1, Instant::now())
                == BudgetAdmission::Refuse
        {
            failed_read(first, "the venue's REST read budget is over its split");
            return None;
        }
        let mut failed = Vec::new();
        for (i, symbol) in slot.symbols.iter().enumerate() {
            match (reader.read)(symbol, i == 0) {
                Err(refusal)
                    if refusal.code == SymbolPropertiesRefusalCode::NoInstrument && !start =>
                {
                    self.compare(slot.venue, symbol, None, cause);
                }
                Err(refusal) => {
                    failed_read(symbol, &refusal.reason);
                    failed.push((symbol.clone(), GridReadFailed::Refused(refusal)));
                }
                // A start never delists: the venue's "no such symbol" refuses it, and the periodic pass hands it over.
                Ok(None) if start => {
                    lock(&self.watch).failures = 0;
                    failed.push((symbol.clone(), GridReadFailed::NotListed));
                }
                Ok(Some(read)) if !(usable(read.grid.tick_size) && usable(read.grid.step_size)) => {
                    failed_read(symbol, "the venue stated no usable tick or lot");
                    failed.push((symbol.clone(), GridReadFailed::NoUsableGrid));
                }
                Ok(read) => self.compare(slot.venue, symbol, read, cause),
            }
        }
        Some(failed)
    }

    /// **The periodic pass, on a thread of its own** (`gw-grid-watch`) while this table lives (it holds only a weak
    /// reference, and ends when the table is dropped), and the cells' follow of the datahub's file
    /// ([`Self::follow_kept`], `gw-grid-kept`, every `vike_catalog::KEPT_LIST_REREAD`). One per table: a second call is
    /// a no-op.
    pub fn spawn_watcher(self: &Arc<Self>) {
        if self.watching.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak = Arc::downgrade(self);
        let follower = std::thread::Builder::new().name("gw-grid-kept".into()).spawn(move || {
            loop {
                std::thread::sleep(vike_catalog::KEPT_LIST_REREAD);
                let Some(cells) = weak.upgrade() else { return };
                cells.follow_kept();
            }
        });
        if let Err(e) = follower {
            tracing::error!(
                error = %e,
                "the cells' follow of the datahub's file did not start: a row the datahub writes with no difference of \
                 this daemon's to answer reaches the cells at the detector's next read of the symbol"
            );
        }
        let weak = Arc::downgrade(self);
        // The plan is made once a pass, so a symbol watched mid-pass is first read in the next pass's plan. A start that
        // found no kept grid read the venue fresh; one that trusted a kept grid read nothing, so the next pass reads that
        // symbol at its start (`read_first`): the grid waits at most one pass, and a reject re-reads it at once.
        let spawned = std::thread::Builder::new().name("gw-grid-watch".into()).spawn(move || {
            loop {
                let start = Instant::now();
                let Some(plan) = weak.upgrade().map(|cells| cells.plan(GRID_WATCH_EVERY)) else {
                    return;
                };
                for slot in plan {
                    sleep_until(start + slot.at);
                    let Some(cells) = weak.upgrade() else { return };
                    cells.read_slot(&slot, GridChangeCause::Periodic);
                }
                sleep_until(start + GRID_WATCH_EVERY);
            }
        });
        if let Err(e) = spawned {
            tracing::error!(error = %e, "the grid watch did not start: no venue grid change is detected");
        }
    }

    /// **The venue refused an order on `symbol`**: re-read it at once on a thread of its own, unless it is not watched,
    /// is superseded already, or was re-read within [`INSTANT_REREAD_MIN`] (single-flight).
    pub fn rejected(self: &Arc<Self>, venue: Venue, symbol: &str) {
        if !self.reread_due(venue, symbol, Instant::now()) {
            return;
        }
        let cells = Arc::clone(self);
        let slot =
            GridSlot { at: Duration::ZERO, venue, lane: None, symbols: vec![symbol.to_string()] };
        let spawned = std::thread::Builder::new().name("gw-grid-reread".into()).spawn(move || {
            cells.read_slot(&slot, GridChangeCause::Reject);
            cells.reread_done(venue, &slot.symbols[0]);
        });
        if let Err(e) = spawned {
            tracing::warn!(%venue, symbol, error = %e, "the grid re-read after a reject did not start");
            self.reread_done(venue, symbol);
        }
    }

    /// **A start's trusted rows read at once, once a process** (`super::grid_start::reads_kept_at_first_start`'s
    /// venues): each of `symbols` the datahub holds a grid of and no start of this process has read yet, through
    /// `reader` (the starting account's; `None`: the one installed for `venue`), on a thread of its own
    /// (`gw-grid-first`), never holding the start; a symbol with no grid is the start's own read, marked read too. A
    /// difference is handed over as a start's (cause `Start`: never a delisting); a failure is said at `warn` and the
    /// symbol stays the next pass's first read ([`Self::read_first`]). At most [`MAX_CELLS`] symbols a process.
    pub fn read_at_first_start(
        self: &Arc<Self>,
        reader: Option<VenueGridReader>,
        venue: Venue,
        symbols: &[&str],
    ) {
        let Some(reader) = reader.or_else(|| self.reader_of(venue)) else { return };
        let kept: Vec<(&str, bool)> = symbols
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| (*s, self.kept_grid(venue, s).is_some()))
            .collect();
        let trusted: Vec<&str> = {
            let mut w = lock(&self.watch);
            kept.into_iter()
                .filter(|(symbol, _)| {
                    w.first_read.len() < MAX_CELLS
                        && w.first_read.insert((venue, (*symbol).to_string()))
                })
                .filter_map(|(symbol, trusted)| trusted.then_some(symbol))
                .collect()
        };
        if trusted.is_empty() {
            return;
        }
        let (cells, slots) = (Arc::clone(self), start_slots_of(&reader, venue, &trusted));
        let spawned = std::thread::Builder::new().name("gw-grid-first".into()).spawn(move || {
            for slot in slots {
                let Some(failed) =
                    cells.read_slot_by(Some(&reader), &slot, GridChangeCause::Start, true)
                else {
                    tracing::warn!(%venue, symbols = ?slot.symbols, "a start's read of a kept grid was refused by \
                        the REST read budget: the next pass reads it at its start");
                    continue;
                };
                for (symbol, why) in failed {
                    tracing::warn!(%venue, symbol = %symbol, why = ?why, "a start's read of a kept grid failed: the next pass \
                        reads it at its start");
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(%venue, error = %e, "a start's read of its kept grids did not start: the next pass reads \
                them at its start");
        }
    }

    /// Whether an instant re-read of `symbol` may start at `now`; marks it started.
    pub(crate) fn reread_due(&self, venue: Venue, symbol: &str, now: Instant) -> bool {
        let mut w = lock(&self.watch);
        let key = (venue, symbol.to_string());
        if w.pending.contains_key(&key) {
            return false;
        }
        let Some(watched) = w.watched.get_mut(&key) else { return false };
        if watched.rereading
            || watched
                .reread_at
                .is_some_and(|at| now.saturating_duration_since(at) < INSTANT_REREAD_MIN)
        {
            return false;
        }
        watched.rereading = true;
        watched.reread_at = Some(now);
        true
    }

    fn reread_done(&self, venue: Venue, symbol: &str) {
        if let Some(watched) = lock(&self.watch).watched.get_mut(&(venue, symbol.to_string())) {
            watched.rereading = false;
        }
    }

    /// **A venue's own grid event** (polymarket's `tick_size_change`, ctrader's symbol-changed event, an fxcm offer):
    /// `moved` applied over the datahub's row of `symbol` is what the venue states now, handed over with no read. The
    /// order is judged on the same grid (an event venue's units are its orders'). A symbol the datahub holds no row
    /// of has nothing to apply it to.
    pub fn announced(&self, venue: Venue, symbol: &str, moved: impl FnOnce(&mut SymbolProperties)) {
        let Some(row) = self.kept_row(venue, symbol, None) else { return };
        let mut grid = row.properties;
        moved(&mut grid);
        let read = GridRead { grid, engine: Some(grid), row: None };
        self.compare(venue, symbol, Some(read), GridChangeCause::Event);
    }

    /// The differences not yet recorded whose number is above `after`, oldest first: what a `grid_changes` stream
    /// sends (a new stream asks from 0).
    #[must_use]
    pub fn unrecorded(&self, after: u64) -> Vec<(u64, GridChange)> {
        let w = lock(&self.watch);
        let mut out: Vec<(u64, GridChange)> = w
            .pending
            .values()
            .filter(|p| p.seq > after)
            .map(|p| (p.seq, p.change.clone()))
            .collect();
        out.sort_by_key(|(seq, _)| *seq);
        out
    }

    /// **The datahub recorded `recorded`'s symbol**: it is no longer superseded, and its following cells take the
    /// datahub's row (the announced grid when the row cannot be read). A symbol with no difference waiting is left as
    /// it is.
    pub fn recorded(&self, recorded: &GridRecorded) {
        let key = (recorded.venue, recorded.symbol.clone());
        let pending = {
            let mut w = lock(&self.watch);
            let pending = w.pending.remove(&key);
            self.superseded.store(w.checked(), Ordering::Release);
            pending
        };
        let Some(pending) = pending else { return };
        let raw = pending.change.row.as_ref().map(|row| row.raw_symbol.clone());
        let kept = self.kept_row(recorded.venue, &recorded.symbol, raw.as_deref());
        let grid = kept
            .as_ref()
            .map(|row| row.properties)
            .or((pending.change.status == GridStatus::Listed).then_some(pending.change.properties));
        let moved = grid.map_or(0, |grid| self.store(recorded.venue, &recorded.symbol, grid));
        if moved > 0
            && let Some(engine) = kept.as_ref().map(order_grid).or(pending.engine)
        {
            self.moved_now(recorded.venue, &recorded.symbol, engine);
        }
        tracing::info!(
            venue = %recorded.venue,
            symbol = %recorded.symbol,
            stamp = recorded.stamp,
            moved,
            "the datahub recorded the venue's new grid: every order on the symbol is signed again, on it"
        );
    }

    /// **The grid a following cell of `symbol` on `venue` is lent** (decision 0337: the datahub's row is the one
    /// source): [`Self::door_grid`], the grid every other cell of the symbol already holds, else the datahub's kept
    /// row's, in the venue's units (okx's contracts and `ctVal x ctMult`, as the row states them). With no usable row,
    /// the AUTO-FETCH: the venue is read once and the read handed over as a NEW difference (cause `Start`), and the cell
    /// is lent the venue's grid, the symbol superseded until the datahub records it. `None` when neither gives a grid
    /// (the venue did not answer or lists no such symbol, or this table reads no grid of `venue`): the caller's own
    /// read answers, in its words.
    pub fn datahub_grid(&self, venue: Venue, symbol: &str) -> Option<SymbolProperties> {
        if let Some(grid) = self.door_grid(venue, symbol) {
            return Some(grid);
        }
        if !self.reads(venue) {
            return None;
        }
        if self.pending_grid(venue, symbol).is_none() {
            let slot = GridSlot {
                at: Duration::ZERO,
                venue,
                lane: None,
                symbols: vec![symbol.to_string()],
            };
            self.read_slot(&slot, GridChangeCause::Start);
        }
        self.pending_grid(venue, symbol).or_else(|| self.door_grid(venue, symbol))
    }

    /// **The grid the door answers `symbol` of a lent `venue` on** (the facts' `with_datahub_grids`, through
    /// [`door_grids`]): the grid its lent cells hold NOW, else the datahub's kept row's. The engine is told a grid only
    /// through the door, so it never takes one the wire does not sign on yet: a row the datahub wrote reaches the engine
    /// after the cells ([`Self::follow_kept`], [`Self::recorded`]), and an order rounded on the old grid meanwhile is
    /// judged at [`Self::order_refusal`]. A lent symbol's ask first moves its cells onto the file as it reads NOW
    /// ([`Self::follow_kept_of`]: one stat while the file is unmoved), so a row the datahub wrote of itself (the daily
    /// update, pushed to the tradehub's follower as `GridMoved`) reaches the cells and the follower's re-read together,
    /// never at the next [`Self::follow_kept`]; a superseded symbol waits for its record.
    pub fn door_grid(&self, venue: Venue, symbol: &str) -> Option<SymbolProperties> {
        let lent = || {
            self.held()
                .values()
                .find(|lent| lent.venue == venue && lent.symbol.eq_ignore_ascii_case(symbol))
                .map(|lent| (lent.symbol.clone(), lent.cell.grid()))
        };
        let Some((held, _)) = lent() else {
            return self.kept_row(venue, symbol, None).and_then(|row| usable_grid(&row));
        };
        if lent_venue(venue) && !lock(&self.watch).pending.contains_key(&(venue, held.clone())) {
            self.follow_kept_of(venue, &held);
        }
        lent().map(|(_, grid)| grid)
    }

    /// The grid a difference of `symbol` waiting for the datahub announces, when the venue still lists it.
    fn pending_grid(&self, venue: Venue, symbol: &str) -> Option<SymbolProperties> {
        let w = lock(&self.watch);
        let pending = w.pending.get(&(venue, symbol.to_string()))?;
        (pending.change.status == GridStatus::Listed).then_some(pending.change.properties)
    }

    /// **Every cell lent the datahub's row stands on it as the file reads NOW** (the kept list's own re-read, the belt
    /// for a row the datahub wrote with no difference of this daemon's to answer: an operator's refresh, the daily
    /// update). A superseded symbol waits for its record ([`Self::recorded`]); a symbol the list no longer holds keeps
    /// its grid. A moved symbol's orders are judged on its new grid for [`MOVED_CHECK_FOR`], and the checks past it end
    /// here. Returns how many cells moved.
    pub fn follow_kept(&self) -> usize {
        self.expire_moved(Instant::now());
        let lent: HashSet<(Venue, String)> = self
            .held()
            .values()
            .filter(|lent| lent_venue(lent.venue))
            .map(|lent| (lent.venue, lent.symbol.clone()))
            .collect();
        let pending: HashSet<(Venue, String)> = lock(&self.watch).pending.keys().cloned().collect();
        lent.difference(&pending).map(|(venue, symbol)| self.follow_kept_of(*venue, symbol)).sum()
    }

    /// **One lent symbol's cells onto the datahub's row as the file reads NOW** ([`Self::follow_kept`]'s step, and a
    /// door ask's, [`Self::door_grid`]): a moved symbol's orders are judged on its new grid for [`MOVED_CHECK_FOR`].
    /// Returns how many cells moved (none with no usable row).
    fn follow_kept_of(&self, venue: Venue, symbol: &str) -> usize {
        let Some(row) = self.kept_row(venue, symbol, None) else { return 0 };
        let Some(grid) = usable_grid(&row) else { return 0 };
        let cells = self.store(venue, symbol, grid);
        if cells > 0 {
            self.moved_now(venue, symbol, order_grid(&row));
            tracing::info!(
                %venue,
                symbol,
                cells,
                tick = grid.tick_size,
                lot = grid.step_size,
                "the datahub's row of a lent symbol moved: its exec clients sign on it from the next order, and an \
                 order still on the old grid is refused in words until the engine takes the new one"
            );
        }
        cells
    }

    /// A lent cell of `symbol` moved: its orders are judged on `engine` (the new grid as an order counts it) for
    /// [`MOVED_CHECK_FOR`].
    fn moved_now(&self, venue: Venue, symbol: &str, engine: SymbolProperties) {
        let mut w = lock(&self.watch);
        w.moved.insert((venue, symbol.to_string()), (engine, Instant::now() + MOVED_CHECK_FOR));
        self.superseded.store(w.checked(), Ordering::Release);
    }

    /// The moved symbols' checks that end by `now` end; the order path is one atomic load again once none is left.
    pub fn expire_moved(&self, now: Instant) {
        let mut w = lock(&self.watch);
        w.moved.retain(|_, (_, until)| *until > now);
        self.superseded.store(w.checked(), Ordering::Release);
    }

    /// **Rule 4 at the order path** (the dispatch thread, before the adapter): while `order`'s symbol is superseded, the
    /// refusal of an order off the announced grid, and within [`MOVED_CHECK_FOR`] of its cells moving, of one off the
    /// grid they moved to (the engine may still round on the old one: refused in words, never truncated); `None` for
    /// every other order. One atomic load while nothing is superseded or moved.
    #[must_use]
    pub fn order_refusal(&self, order: &OrderRequest) -> Option<RefusalGatewayhubTrade> {
        if self.superseded.load(Ordering::Acquire) == 0 {
            return None;
        }
        let w = lock(&self.watch);
        let symbol = order.symbol.as_str();
        let of = |venue: &Venue, s: &String| *venue == order.venue && s == symbol;
        let grid = match w.pending.iter().find(|((venue, s), _)| of(venue, s)) {
            Some((_, pending)) => pending.engine.as_ref(),
            None => {
                let now = Instant::now();
                let (_, (engine, _)) =
                    w.moved.iter().find(|((venue, s), (_, until))| of(venue, s) && *until > now)?;
                Some(engine)
            }
        };
        let why = off_grid(order, grid)?;
        Some(RefusalGatewayhubTrade::GridMoved {
            venue: order.venue,
            symbol: symbol.to_string(),
            why,
        })
    }

    /// [`Self::order_refusal`] of a MODIFY of `order` to `qty`, `price` and `trigger` (each `None`: kept).
    #[must_use]
    pub fn modify_refusal(
        &self,
        order: &OrderRequest,
        qty: Option<f64>,
        price: Option<f64>,
        trigger: Option<f64>,
    ) -> Option<RefusalGatewayhubTrade> {
        if self.superseded.load(Ordering::Acquire) == 0 {
            return None;
        }
        let mut moved = order.clone();
        moved.qty = qty.unwrap_or(order.qty);
        moved.price = price.or(order.price);
        moved.trigger_price = trigger.or(order.trigger_price);
        self.order_refusal(&moved)
    }

    /// A read of `symbol` compared with the datahub's row: a difference handed over, an equal read settled.
    fn compare(&self, venue: Venue, symbol: &str, read: Option<GridRead>, cause: GridChangeCause) {
        let raw = read.as_ref().and_then(|r| r.row.as_ref()).map(|row| row.raw_symbol.clone());
        let kept = self.kept_row(venue, symbol, raw.as_deref());
        {
            let mut w = lock(&self.watch);
            w.failures = 0;
            w.unread.remove(&(venue, symbol.to_string()));
        }
        let (status, properties, engine, row) = match (read, kept) {
            (None, None) => return,
            (None, Some(kept)) => (GridStatus::Delisted, kept.properties, None, None),
            (Some(read), Some(kept))
                if read.grid == kept.properties
                    && read
                        .row
                        .as_ref()
                        .is_none_or(|row| row.contract_type == kept.contract_type) =>
            {
                return self.settled(venue, symbol, &kept);
            }
            // A grid alone (an account-listed or keyed venue's read) of a symbol the datahub holds no row of: there is
            // no row it could write, so nothing is handed over; the datahub's own list brings the row.
            (Some(read), None) if read.row.is_none() => return,
            (Some(read), _) => {
                if !(usable(read.grid.tick_size) && usable(read.grid.step_size)) {
                    return self.read_failed(
                        venue,
                        symbol,
                        "the venue stated no usable tick or lot",
                    );
                }
                (GridStatus::Listed, read.grid, read.engine, read.row)
            }
        };
        let change = GridChange {
            venue,
            symbol: symbol.to_string(),
            properties,
            status,
            seen_ms: vike_model::now_ms(),
            cause,
            row,
        };
        self.announce(change, engine);
    }

    /// A read equal to the datahub's row `kept`: no difference waits for `symbol` any more, and its cells stand on the
    /// row (a cell that moved to it is judged as [`Self::follow_kept`]'s are).
    fn settled(&self, venue: Venue, symbol: &str, kept: &Instrument) {
        {
            let mut w = lock(&self.watch);
            w.pending.remove(&(venue, symbol.to_string()));
            self.superseded.store(w.checked(), Ordering::Release);
        }
        if self.store(venue, symbol, kept.properties) > 0 {
            self.moved_now(venue, symbol, order_grid(kept));
        }
    }

    /// `change` waits for the datahub, and its symbol is superseded. The same difference again is no new one.
    fn announce(&self, change: GridChange, engine: Option<SymbolProperties>) {
        let mut w = lock(&self.watch);
        let key = (change.venue, change.symbol.clone());
        if w.pending.get(&key).is_some_and(|p| {
            p.change.properties == change.properties && p.change.status == change.status
        }) {
            return;
        }
        if !w.pending.contains_key(&key) && w.pending.len() >= MAX_CELLS {
            tracing::warn!(venue = %change.venue, symbol = %change.symbol, "the grid differences table is full: this one is not handed over");
            return;
        }
        w.seq += 1;
        let seq = w.seq;
        tracing::info!(
            venue = %change.venue,
            symbol = %change.symbol,
            status = ?change.status,
            cause = ?change.cause,
            tick = change.properties.tick_size,
            lot = change.properties.step_size,
            min_qty = change.properties.min_qty,
            min_notional = change.properties.min_notional,
            "the venue's grid of a traded symbol differs from the datahub's row: handed to the datahub; until it records \
             it, only an order on the new grid is signed"
        );
        w.pending.insert(key, Pending { change, engine, seq });
        self.superseded.store(w.checked(), Ordering::Release);
    }

    fn read_failed(&self, venue: Venue, symbol: &str, why: &str) {
        let failures = {
            let mut w = lock(&self.watch);
            w.failures += 1;
            w.failures
        };
        if failures == 1 || failures.is_multiple_of(FAILURES_SAID_EVERY) {
            tracing::warn!(
                %venue,
                symbol,
                failures,
                "a grid read failed, so nothing was handed over and the datahub's row stands; the next pass asks again: \
                 {why}"
            );
        }
    }

    /// **The datahub's grid of `symbol` as an order counts it** ([`order_grid`]), `None` when the datahub holds no row
    /// of it or its row states no tick or lot an order can stand on: what a mount starts on (`super::grid_start`).
    #[must_use]
    pub fn kept_grid(&self, venue: Venue, symbol: &str) -> Option<SymbolProperties> {
        let row = self.kept_row(venue, symbol, None)?;
        usable_grid(&row).map(|_| order_grid(&row))
    }

    /// The datahub's row of `symbol` (`raw`: the venue's own name, when a read gave it).
    pub(crate) fn kept_row(
        &self,
        venue: Venue,
        symbol: &str,
        raw: Option<&str>,
    ) -> Option<Instrument> {
        let kept = lock(&self.readers).kept.clone();
        match kept {
            Some(kept) => kept(venue, symbol, raw),
            None => kept_list_row(venue, symbol, raw),
        }
    }
}

/// **The door's grids over `cells`** ([`GridCells::door_grid`]), what the composition root hands the facts
/// (`SymbolPropertiesCache::with_datahub_grids`). It holds the table weakly: a dropped table answers nothing.
#[must_use]
pub fn door_grids(cells: &Arc<GridCells>) -> DoorGridOf {
    let cells = Arc::downgrade(cells);
    Arc::new(move |venue: Venue, symbol: &str| cells.upgrade()?.door_grid(venue, symbol))
}

/// A kept row's grid in the venue's units, when an order can stand on it.
fn usable_grid(row: &Instrument) -> Option<SymbolProperties> {
    let grid = row.properties;
    (usable(grid.tick_size) && usable(grid.step_size)).then_some(grid)
}

/// **A kept row's grid as an ORDER counts it**: the one view of a row whose sizes count the base coin
/// (`vike_catalog::trading_grid`: okx's contracts restated in base), else the row's own (a contract count: an inverse
/// or COIN-M contract, deribit's lot), which is what those venues' orders count.
fn order_grid(row: &Instrument) -> SymbolProperties {
    vike_catalog::trading_grid(row).unwrap_or(row.properties)
}

/// The process's kept list's row of `symbol` (its user name), else of the venue's own name `raw`, read NOW: the
/// datahub's rows the cells, the detector and the door ([`door_grids`]) read.
fn kept_list_row(venue: Venue, symbol: &str, raw: Option<&str>) -> Option<Instrument> {
    let rows = vike_catalog::kept_list_now(venue.word())?;
    vike_catalog::kept_row_of(venue.word(), symbol).or_else(|| {
        let raw = raw?;
        rows.iter().find(|row| row.venue == venue && row.raw_symbol == raw).cloned()
    })
}

/// **Whether an account-read venue's watched symbols share ONE read a pass** (its whole list, or a table the session
/// holds), rather than one read each: oanda reads the account's whole instrument list in one request, fxcm
/// its session's Offers table and dukascopy its sidecar's instrument list (no venue request at all); alpaca, ig and
/// ibkr read one instrument at a time (`GET /v2/assets/{symbol}`, `GET /markets/{epic}`, `reqContractDetails`), and so
/// does ctrader, over its running session ([`session_reader`]: one `ProtoOASymbolByIdReq`).
#[must_use]
pub fn account_reads_whole_list(venue: Venue) -> bool {
    matches!(venue, Venue::Oanda | Venue::Fxcm | Venue::Dukascopy)
}

/// **How an account-read venue's symbol is read** (the venues the door answers from the asking account's own list or
/// session: oanda, alpaca, ig, ibkr, fxcm, dukascopy; ctrader is [`session_reader`]'s): `facts`, the door's own read of the account (its
/// keep, single flight and bounds; `fresh` is not asked of it, so a read may be up to the door's keep old), the grid
/// alone (no row: such a venue hands over the grid of a row the datahub holds, its listing's or the operator's, which
/// these venues' facts need anyway: they find the instrument by that row's names, decision 0290). The facts are the
/// venue's own published numbers as the door states them, but dukascopy's before its first login, which restate its
/// kept row's tick with its sidecar's lot (`TradeLaneBridge::dukascopy_symbol_facts`); a mount whose row has no usable
/// grid starts on them once the datahub keeps them (`super::grid_start`). `scope` names the account: its symbols share
/// one read where [`account_reads_whole_list`] says so.
pub fn account_reader(
    venue: Venue,
    scope: String,
    facts: impl Fn(&str) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal>
    + Send
    + Sync
    + 'static,
) -> VenueGridReader {
    let whole = account_reads_whole_list(venue);
    VenueGridReader {
        read: Arc::new(move |symbol: &str, _fresh: bool| {
            facts(symbol).map(|wire| {
                Some(GridRead { grid: wire.properties, engine: Some(wire.properties), row: None })
            })
        }),
        lane: Arc::new(move |_: &str| whole.then(|| scope.clone())),
    }
}

/// **How a venue read over the account's RUNNING session is read** (ctrader: its exec socket, never a session of its
/// own: `vike_ctrader::transport::connection::live_grids`): `grid_of` asks the session for ONE symbol's grid
/// (`Ok(None)`: the session lists no such symbol now), so each watched symbol is its own read, spread over the pass. A
/// session that is down or did not answer is the read's failure in its words. The grid alone, as [`account_reader`]'s.
pub fn session_reader(
    grid_of: impl Fn(&str) -> Result<Option<SymbolProperties>, String> + Send + Sync + 'static,
) -> VenueGridReader {
    VenueGridReader {
        read: Arc::new(move |symbol: &str, _fresh: bool| {
            let read = grid_of(symbol)
                .map_err(|why| coded(SymbolPropertiesRefusalCode::ListUnavailable, why))?;
            Ok(read.map(|grid| GridRead { grid, engine: Some(grid), row: None }))
        }),
        lane: Arc::new(|_: &str| None),
    }
}

/// **The sink a bridge's grid event reaches** (`vike_bridge_core::grid_events::install`, at the daemon's wiring): the
/// event's grid fields (tick, lot, minimum and maximum size) over the datahub's row, compared as
/// [`GridCells::announced`] does.
pub fn grid_event_sink(cells: &Arc<GridCells>) -> vike_bridge_core::grid_events::GridEventSink {
    let cells = Arc::clone(cells);
    Box::new(move |venue: Venue, symbol: &str, grid: SymbolProperties| {
        cells.announced(venue, symbol, |row| {
            row.tick_size = grid.tick_size;
            row.step_size = grid.step_size;
            row.min_qty = grid.min_qty;
            row.max_qty = grid.max_qty;
        });
    })
}

/// **How a public-list venue's symbol is read** (the module doc): the facts' own row of its MAINNET list (one kept
/// list per venue, decision 0337's §3.3), fetched afresh when asked so, the order's view the door's answer of THAT row
/// (`SymbolPropertiesCache::facts_on_venue`: the venue's grid, never the datahub's it is compared with).
#[must_use]
pub fn public_reader(facts: &Arc<SymbolPropertiesCache>, venue: Venue) -> VenueGridReader {
    let mainnet = VenueNetwork::Mainnet.word();
    let (reads, lanes) = (Arc::clone(facts), Arc::clone(facts));
    VenueGridReader {
        read: Arc::new(move |symbol: &str, fresh: bool| {
            if fresh {
                reads.refetch(venue.word(), mainnet, symbol);
            }
            match reads.row_on(venue.word(), mainnet, symbol) {
                Ok(row) => {
                    let engine = reads
                        .facts_on_venue(venue.word(), mainnet, symbol)
                        .ok()
                        .map(|wire| wire.properties);
                    Ok(Some(GridRead { grid: row.properties, engine, row: Some(row) }))
                }
                Err(refusal) if refusal.code == SymbolPropertiesRefusalCode::NoInstrument => {
                    Ok(None)
                }
                Err(refusal) => Err(refusal),
            }
        }),
        lane: Arc::new(move |symbol: &str| lanes.grid_lane(venue.word(), mainnet, symbol)),
    }
}

/// **Why `order` is off `grid`**, in words that follow "the order" (`None`: it lies on it): its limit and trigger on
/// the tick at their price, its size on the lot, at least the minimum size and, priced and on a grid that states no
/// contract value, the minimum notional. A symbol the venue no longer lists (`grid` `None`) takes no order.
#[must_use]
pub fn off_grid(order: &OrderRequest, grid: Option<&SymbolProperties>) -> Option<String> {
    let Some(grid) = grid else {
        return Some("is on a symbol the venue no longer lists".to_string());
    };
    for (what, price) in [("priced", order.price), ("triggered", order.trigger_price)] {
        if let Some(price) = price.filter(|p| p.is_finite() && *p > 0.0) {
            let tick = grid.effective_tick(price);
            if !on_step(price, tick) {
                return Some(format!("is {what} at {price}, off the new tick {tick} there"));
            }
        }
    }
    let qty = order.qty.abs();
    if !on_step(qty, grid.step_size) {
        return Some(format!("is sized {qty}, off the new lot {}", grid.step_size));
    }
    // a minimum is a floor that admits the float dust of its judgement and no real lot (decision 0346)
    let lot = grid.step_size.max(0.0);
    if grid.min_qty > 0.0 && grid.min_qty > vike_model::cap_on_step(qty, qty, lot) {
        return Some(format!("is sized {qty}, under the new minimum size {}", grid.min_qty));
    }
    // shortcut: a contract-valued grid's notional is not judged here (its value currency varies); the venue judges it.
    if let Some(price) = order.price
        && grid.min_notional > 0.0
        && grid.contract_size <= 0.0
        && grid.min_notional > vike_model::cap_on_step(qty * price, qty * price, lot * price)
    {
        return Some(format!(
            "is worth {}, under the new minimum notional {}",
            qty * price,
            grid.min_notional
        ));
    }
    None
}

/// Whether `value` lies on a grid of `step` by the one law of what is on a step (`vike_model::on_step`); a step no
/// order can be judged on judges nothing.
fn on_step(value: f64, step: f64) -> bool {
    if !(step.is_finite() && step > 0.0) || !value.is_finite() {
        return true;
    }
    vike_model::on_step(value, step).is_some()
}

/// Whether a tick or lot is one an order can stand on.
fn usable(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn sleep_until(at: Instant) {
    let now = Instant::now();
    if at > now {
        std::thread::sleep(at - now);
    }
}

#[cfg(test)]
#[path = "grid_watch_tests.rs"]
mod grid_watch_tests;
