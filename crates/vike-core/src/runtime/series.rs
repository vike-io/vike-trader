//! HOT: runs on every bar of a usual run (`bar_series_id`, `series_account`); no split without an F0.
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

use vike_execution::{BarSeries, ExecutionClient};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::{InstrumentKey, SeriesKey};

use super::CoreThread;
use super::{RARE_ASSEMBLE_MOMENTS, RARE_MOUNT_MULTI, RARE_MULTI_ACCOUNT};

/// The bar lane's numbers [`BarLanes::table`] keeps: a lane hands its series dense numbers from 0, so a number past
/// this (a stray one) is folded by its key and grows no table.
const MAX_LANE_SERIES: usize = 1 << 16;

/// **A core's bar lane** (`CoreCold::bar_lanes`, made on demand).
#[derive(Default)]
pub(crate) struct BarLanes {
    /// The registry (`vike_execution::SeriesLanes`) every `BarSender` of the core's handle (`CoreHandle::bar_sender`)
    /// and the history stepper's door (`crate::history::CoreStepper::series_no`) number their series in.
    pub(crate) registry: Arc<vike_execution::SeriesLanes>,
    /// At a number's index, the key a numbered bar first came with and that key's series id in
    /// [`CoreHot::bars`](super::CoreHot::bars), `None` for a number no bar brought yet. Written only by the cold
    /// `CoreThread::keep_bar_lane`, once per number.
    table: Vec<Option<(SeriesKey, usize)>>,
}

/// A series' MOMENT PLAN (`runtime/plans.rs`, decision 0308), its engines as the closed-bar lane routes them
/// ([`CoreSeries::route`]): `primary` is `CoreThread::account_of`'s (the venue's default account's engine, else its
/// first running account's that takes the symbol), `engines` is
/// `engines_of_venue(venue)` on a multi-account core and empty on any other, both as they stood at generation `plan`.
#[derive(Debug, Clone)]
struct SeriesRoute {
    /// The plan generation it was resolved at ([`CoreHot::plan_gen`](super::CoreHot::plan_gen)): an account's start or stop moves it.
    plan: u64,
    primary: Option<usize>,
    /// `primary` when it takes the series' symbol (`Engine::accepts_symbol_key`), else `None`: the engine a moment's
    /// fills at the open (on a single-account core) and its closing price reach.
    account: Option<usize>,
    engines: Vec<usize>,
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

    /// Series `id`'s ACCOUNT: [`Self::series_route`]'s `primary` when it takes the series' symbol, kept with the route (a
    /// debug build asks again and asserts it), so a bar probes no symbol set.
    ///
    /// `inline(always)`: as that one (P1, P3); F0 2026-12-08, the four series marks unmarked together: core-msg
    /// +12/bar.
    #[inline(always)]
    pub(crate) fn series_account(&mut self, id: usize) -> Option<usize> {
        let plan = self.hot.plan_gen;
        let (key, series) = self.hot.bars.get_index(id)?;
        if let Some(route) = series.route.as_ref().filter(|r| r.plan == plan) {
            debug_assert_eq!(
                route.account,
                self.account_now(id, route.primary),
                "series {key:?}'s route moved with no writer moving the plan generation"
            );
            return route.account;
        }
        let key = *key;
        let (primary, _) = self.resolve_route(id, plan, &key);
        self.account_now(id, primary)
    }

    /// The position of series `id`'s book in its account's client ([`CoreSeries::book`], `usize::MAX` for none), as
    /// planned with the route: read right AFTER [`Self::series_account`], which leaves the route at this generation, and
    /// handed by the fills at the open to `ExecutionClient::on_bar_sides_at`. Pure, so a one-book client, whose
    /// `on_bar_sides_at` drops it, pays nothing for it. A debug build asks the client again and asserts it (a position
    /// kept as none may since have a book, which the client finds by symbol).
    ///
    /// `inline(always)`: read with the route on every bar; F0 2026-12-08, the four series marks unmarked together:
    /// core-msg +12/bar.
    #[inline(always)]
    pub(crate) fn series_book(&self, id: usize) -> usize {
        let Some((key, series)) = self.hot.bars.get_index(id) else { return usize::MAX };
        let book = if series.book == u32::MAX { usize::MAX } else { series.book as usize };
        debug_assert!(
            series.route.as_ref().is_some_and(|route| route.plan == self.hot.plan_gen
                && (book == usize::MAX || book == self.book_now(id, route.account))),
            "series {key:?}'s book read before its account, or moved in its client with no writer moving the plan \
             generation"
        );
        book
    }

    /// `primary` when it takes series `id`'s symbol, as the engine's symbol set stands.
    fn account_now(&self, id: usize, primary: Option<usize>) -> Option<usize> {
        let symbol = self.hot.bars.get_index(id)?.1.key.symbol;
        primary.filter(|&e| self.engine(e).accepts_symbol_key(symbol))
    }

    /// The position of series `id`'s book in `account`'s client, as the client answers now (`usize::MAX`: none).
    fn book_now(&self, id: usize, account: Option<usize>) -> usize {
        let symbol = self.hot.bars[id].key.symbol;
        account.and_then(|e| self.engine(e).client.book_index(symbol)).unwrap_or(usize::MAX)
    }

    /// Series `id`'s route's `k`-th engine ([`Self::series_route`]'s list) read in place at this plan generation, the
    /// route resolved first when it is not: a multi-account bar walks it by index, with no list copied (a `Vec`
    /// clone allocated per bar). Out of line: only a multi-account core walks it.
    #[inline(never)]
    pub(crate) fn series_route_engine(&mut self, id: usize, k: usize) -> Option<usize> {
        let plan = self.hot.plan_gen;
        let (key, series) = self.hot.bars.get_index(id)?;
        if series.route.as_ref().is_none_or(|r| r.plan != plan) {
            let key = *key;
            self.resolve_route(id, plan, &key);
        }
        self.hot.bars.get_index(id)?.1.route.as_ref()?.engines.get(k).copied()
    }

    /// The route of the series `key` names, as the engines stand: its account ([`Self::account_of`]) and, on a
    /// multi-account core, every engine of the venue.
    fn route_now(&self, key: &SeriesKey) -> (Option<usize>, Vec<usize>) {
        let venue = key.instrument.venue;
        let primary = self.account_of(key.instrument);
        let engines = if self.rare & RARE_MULTI_ACCOUNT != 0 {
            self.engines_of_venue(venue)
        } else {
            Vec::new()
        };
        (primary, engines)
    }

    /// Series `id`'s route (`key` its names) resolved at generation `plan`, and kept. Cold: a series' first closed bar
    /// and the first after the plan generation moved.
    #[cold]
    #[inline(never)]
    fn resolve_route(
        &mut self,
        id: usize,
        plan: u64,
        key: &SeriesKey,
    ) -> (Option<usize>, Vec<usize>) {
        let (primary, engines) = self.route_now(key);
        let account = self.account_now(id, primary);
        let book = u32::try_from(self.book_now(id, account)).unwrap_or(u32::MAX);
        self.hot.bars[id].route =
            Some(SeriesRoute { plan, primary, account, engines: engines.clone() });
        self.hot.bars[id].book = book;
        (primary, engines)
    }

    /// **A closed bar's series id** (the `Ingest::BarClose` arm and `count_bar_close`): its key's series as
    /// [`Self::series_id`] answers, found by `lane`, the number its producer stamped (the module doc). A core of one
    /// series whose filed key is the bar's (its venue, its symbol's handle at the same address and its interval)
    /// answers here, as [`Self::series_id`] does, with no call; any other bar asks [`Self::bar_series_by_lane`], out
    /// of line, so the bar arm inlines no map lookup.
    ///
    /// `inline(always)`: the bar arm's per-bar test, one series' compare in line and the rest one call; F0 2026-12-13
    /// against a plain `#[inline]`: `core-msg` +2.0 instr/bar (1M bars, full and idle).
    #[inline(always)]
    pub(crate) fn bar_series_id(
        &mut self,
        lane: vike_execution::SeriesLaneNo,
        key: SeriesKey,
    ) -> usize {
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
        self.bar_series_by_lane(lane, key)
    }

    /// [`Self::bar_series_id`] past one series: a numbered bar whose key is the key its number first came with reads
    /// the id at the number's index of [`BarLanes::table`], with no hash. Any other bar (no number, a number
    /// seen for the first time, or a stale one: another lane's, or one stamped on another series) finds its series by
    /// the key ([`Self::series_id`], filed on first sight), and a number seen for the first time is kept for that key
    /// ([`Self::keep_bar_lane`]): a number decides how fast the series is found, never which. A debug build checks the
    /// table's answer against the map. Out of line, as [`CoreThread::mount_v`]: the bar arm inlined into `dispatch`
    /// asks it, and a fold function must not name a cold field (`crates/vike-core/CLAUDE.md`'s "Layout: read this
    /// before adding a file").
    #[inline(never)]
    fn bar_series_by_lane(&mut self, lane: vike_execution::SeriesLaneNo, key: SeriesKey) -> usize {
        if let Some(lanes) = self.cold.bar_lanes.as_deref()
            && let Some(&Some((filed, id))) = lanes.table.get(lane.index())
            && filed.instrument.venue == key.instrument.venue
            && std::ptr::eq(filed.instrument.symbol.as_str(), key.instrument.symbol.as_str())
            && filed.interval == key.interval
        {
            debug_assert!(
                self.hot.bars.get_index(id).is_some_and(|(series, _)| *series == key),
                "bar lane {lane:?} answered series {id}, which is not {key:?}"
            );
            return id;
        }
        let id = self.series_id(key);
        if lane != vike_execution::SeriesLaneNo::NONE {
            self.keep_bar_lane(lane, key, id);
        }
        id
    }

    /// `lane` kept for `key` and its series `id` in [`BarLanes::table`] when its slot holds none yet (below
    /// [`MAX_LANE_SERIES`]). A slot held for another key keeps it. Cold: once per number, and on a stale one.
    #[cold]
    #[inline(never)]
    fn keep_bar_lane(&mut self, lane: vike_execution::SeriesLaneNo, key: SeriesKey, id: usize) {
        let no = lane.index();
        if no >= MAX_LANE_SERIES {
            return;
        }
        let table = &mut self.cold.bar_lanes.get_or_insert_with(Box::default).table;
        if table.len() <= no {
            table.resize(no + 1, None);
        }
        if table[no].is_none() {
            table[no] = Some((key, id));
        }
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

    /// [`Self::series_id`] on first sight of `key`: the series filed, its siblings marked, the mounts' series ids
    /// resolved again and the tick rows' plans dropped (their hearers' series). Out of line: a bar of a filed series
    /// never runs it.
    #[cold]
    #[inline(never)]
    fn file_series(&mut self, key: SeriesKey) -> usize {
        let instrument = key.instrument;
        let bar_ms = key.interval.step_ms().unwrap_or(0);
        let id = self.hot.bars.insert_full(key, CoreSeries::new(instrument)).0;
        self.hot.bars[id].bar_ms = bar_ms;
        // another interval of the same (venue, symbol) filed before: a moment's paper book then takes the shorter
        // one's bar (`CoreThread::book_bar`); cold, once per series
        for other in 0..id {
            if self.hot.bars[other].key.venue == instrument.venue {
                // a live bar of either may now share its close with the other's: live bars assemble moments
                // (`moment.rs`), from now on
                self.rare |= RARE_ASSEMBLE_MOMENTS;
                if self.hot.bars[other].key == instrument {
                    self.hot.bars[other].siblings = true;
                    self.hot.bars[id].siblings = true;
                }
            }
        }
        // a mount may name the series just filed (cold: once per series), and so may a strategy's set (`moment.rs`)
        self.resolve_unfiled_mount_series(key, id);
        self.rebuild_set_slots();
        // and a tick row's hearer may hear its pair at its interval (`TickRow::series`): each row resolves again at its
        // next tick
        self.drop_tick_row_plans();
        id
    }

    /// [`Self::rebuild_mount_series`] once series `id` (`key`) is filed: only the slots no filed series answered yet
    /// can name it, and each compares its TYPED key ([`CoreCold::mount_vs`] and [`Self::mount_interval`]) with `key`,
    /// with no map lookup and no symbol interned per slot. A slot that holds an id keeps it, as the map never removes
    /// a series and a slot's names change only through [`Self::rebuild_mount_numbers`]; a waiting slot named no series
    /// filed before, so the new one is the only one it can name. (A run filing N series for N mounts asked the map
    /// about N²/2 times here, 5 450 on `folio-core 10000 100`, each interning the mount's symbol text.) A table whose
    /// length is not the mounts' is built whole. A declared slot's row of [`CoreCold::mount_view_series`] that still
    /// waits for a series compares its waiting entries the same way; a row built while its slot held no mount is
    /// asked again whole.
    fn resolve_unfiled_mount_series(&mut self, key: SeriesKey, id: usize) {
        if self.hot.mount_series.len() != self.hot.mounts.len() {
            self.rebuild_mount_series();
            return;
        }
        for slot in 0..self.hot.mounts.len() {
            if self.hot.mount_series[slot].is_none()
                && self.hot.mounts[slot].is_some()
                && self.cold.mount_vs.get(slot) == Some(&key.instrument)
                && self.mount_interval(slot) == Some(key.interval)
            {
                self.hot.mount_series[slot] = Some(id);
            }
        }
        // a declared slot's row that still waits for a series (the table is empty unless some slot declared a leg)
        for slot in 0..self.cold.mount_view_series.len() {
            let legs = self.hot.mount_symbols.get(slot).map_or(0, Vec::len);
            let row = &self.cold.mount_view_series[slot];
            if legs == 0 || (row.len() == legs + 1 && !row.contains(&None)) {
                continue;
            }
            let keys = self.view_keys_of(slot);
            match keys {
                Some((interval, keys)) if row.len() == keys.len() => {
                    if interval == Some(key.interval) {
                        let row = &mut self.cold.mount_view_series[slot];
                        for (entry, named) in row.iter_mut().zip(keys) {
                            if entry.is_none() && named == key.instrument {
                                *entry = Some(id);
                            }
                        }
                    }
                }
                // a row built while its slot held no mount, or a slot that holds none now: asked whole, by names
                _ => self.cold.mount_view_series[slot] = self.view_series_of(slot),
            }
        }
        debug_assert!(
            (0..self.hot.mounts.len())
                .all(|slot| self.hot.mount_series[slot] == self.series_named_by(slot)),
            "a filed series moved no resolved slot's id"
        );
        debug_assert!(
            (0..self.cold.mount_view_series.len())
                .all(|slot| self.cold.mount_view_series[slot] == self.view_series_of(slot)),
            "a filed series moved no declared row's id"
        );
    }

    /// **Resolve, by name and cold, the per-mount numbers a step reads in place of names**: each slot's own series id
    /// ([`CoreHot::mount_series`](super::CoreHot::mount_series)) and a declared slot's rows' ([`CoreCold::mount_view_series`]), its bar length
    /// ([`CoreHot::mount_bar_ms`](super::CoreHot::mount_bar_ms)) and its fill-at-close word
    /// ([`CoreCold::mount_closes_at_close`]), and clear the bar lane's table ([`CoreHot::bar_audience`](super::CoreHot::bar_audience)), which
    /// each series' next bar resolves; and move the plan generation (`runtime/plans.rs`: a mount's engine, legs and
    /// fill word are planned), and the series the mounts trade for the live moments (`moment.rs`'s
    /// `plan_mounted_series`). Run where the tick table is rebuilt, at the end of `assemble_core` and in
    /// `recompute_mount_gates`: every change of a mount's names, legs or id ends there. Also whether any slot's strategy
    /// hears its orders' updates ([`super::HEARS_ORDER_UPDATES`]) and whether one is deaf to its fills
    /// ([`super::DEAF_TO_FILLS`]), asked of each strategy here, where they change.
    #[cold]
    pub(crate) fn rebuild_mount_numbers(&mut self) {
        self.rebuild_mount_heard();
        let (mut updates, mut deaf_fills) = (false, false);
        for m in self.hot.mounts.iter().flatten() {
            let (hears_updates, _, hears_fills) =
                super::plans::order_and_fill_hearing(&*m.strategy);
            updates |= hears_updates;
            deaf_fills |= !hears_fills;
        }
        let gates = super::HEARS_ORDER_UPDATES | super::DEAF_TO_FILLS;
        self.rare = (self.rare & !gates)
            | if updates { super::HEARS_ORDER_UPDATES } else { 0 }
            | if deaf_fills { super::DEAF_TO_FILLS } else { 0 };
        self.move_plans();
        self.hot.bar_audience.clear();
        self.cold.bar_rank.clear();
        // each slot's bar-step broker was filled for the mount the slot held: the next step makes it anew
        self.drop_mount_brokers();
        self.rebuild_mount_series();
        // the strategies' sets read the rows just resolved (`moment.rs`'s "A strategy's set")
        self.rebuild_set_slots();
        let kept = std::mem::take(&mut self.hot.mount_bar_ms);
        let bar_ms = (0..self.hot.mounts.len()).map(|slot| {
            self.hot.mounts[slot].as_ref()?;
            Some(self.mount_interval(slot).and_then(BarInterval::step_ms).unwrap_or(0))
        });
        self.hot.mount_bar_ms = bar_ms.collect();
        // a live trade-count slot keeps the width its count arm last wrote (`count_bar_close`), which no interval names
        // (a slot is never reused, so the one at its index is its own)
        for (ms, kept) in self.hot.mount_bar_ms.iter_mut().zip(kept) {
            if *ms == Some(0) && kept.is_some() {
                *ms = kept;
            }
        }
        let closes = self
            .hot
            .mount_ids
            .slots()
            .iter()
            .map(|id| self.hot.config.mount_fills_at_close.contains(id))
            .collect();
        self.cold.mount_closes_at_close = closes;
        let mut held = std::mem::take(&mut self.cold.mount_universes).into_iter();
        let mut universes = Vec::with_capacity(self.hot.mounts.len());
        for slot in 0..self.hot.mounts.len() {
            universes.push(self.mount_universe(slot, held.next().flatten()));
        }
        self.cold.mount_universes = universes;
        self.plan_mounted_series();
    }

    /// Mount `slot`'s bar length in ms (`0`: its interval names none), read by number ([`CoreHot::mount_bar_ms`](super::CoreHot::mount_bar_ms));
    /// only a slot the table holds none for is asked its typed interval ([`Self::mount_interval`]).
    #[inline]
    pub(crate) fn mount_bar_ms(&self, slot: usize) -> i64 {
        match self.hot.mount_bar_ms.get(slot) {
            Some(Some(ms)) => *ms,
            _ => self.mount_interval(slot).and_then(BarInterval::step_ms).unwrap_or(0),
        }
    }

    /// Mount `slot`'s interval, typed once where the mounts changed ([`CoreCold::mount_heard`]; `None` for an empty
    /// slot or a word no `BarInterval` reads): no lane reads the mount's interval text. Only a slot that table holds
    /// no row for yet (between its install and the rebuild) is read from its word. Out of line, as
    /// [`CoreThread::mount_v`]: the tick step inlined into `dispatch` asks it, and a fold function must not name the
    /// cold field (`crates/vike-core/CLAUDE.md`'s "Layout: read this before adding a file"); inline, it cost
    /// `core-msg --idle` +1.00 instr/bar (F0 2026-12-12: one more `mov` on `dispatch`'s bar arm, its registers
    /// reassigned).
    #[inline(never)]
    pub(crate) fn mount_interval(&self, slot: usize) -> Option<BarInterval> {
        match self.cold.mount_heard.get(slot) {
            Some(heard) => heard.as_ref().and_then(|h| h.interval()),
            None => BarInterval::from_word(&self.hot.mounts.get(slot)?.as_ref()?.interval),
        }
    }

    /// Mount `slot`'s symbol, typed once where the mounts changed ([`CoreCold::mount_heard`]); only a live slot that
    /// table holds no row for yet is read from its word. `None` for an empty slot. The published mount row's
    /// (`CoreThread::mount_views`), so a rebuilt row interns nothing.
    pub(crate) fn mount_symbol(&self, slot: usize) -> Option<vike_marketdata::Symbol> {
        match self.cold.mount_heard.get(slot).and_then(Option::as_ref) {
            Some(heard) => Some(heard.symbol()),
            None => Some(self.hot.mounts.get(slot)?.as_ref()?.symbol.as_str().into()),
        }
    }

    /// [`CoreHot::mount_series`](super::CoreHot::mount_series) by the mounts' names, every slot, and [`CoreCold::mount_view_series`] when some
    /// slot declared a leg (`any_mount_multi`): after a mount change (a filed series asks only the slots still
    /// unresolved, [`Self::resolve_unfiled_mount_series`]).
    fn rebuild_mount_series(&mut self) {
        let ids = (0..self.hot.mounts.len()).map(|slot| self.series_named_by(slot)).collect();
        self.hot.mount_series = ids;
        // no slot declared a leg: no row, so a filing asks nothing (`resolve_unfiled_mount_series`)
        self.cold.mount_view_series.clear();
        if self.rare & RARE_MOUNT_MULTI != 0 {
            let rows = (0..self.hot.mounts.len()).map(|slot| self.view_series_of(slot)).collect();
            self.cold.mount_view_series = rows;
        }
    }

    /// Mount `slot`'s row of [`CoreCold::mount_view_series`]: the series of each row `CoreThread::declared_views`
    /// reads, by the names and venue rule it reads them by ([`Self::view_keys_of`]); empty for a slot that declared
    /// nothing or holds no mount.
    fn view_series_of(&self, slot: usize) -> Vec<Option<usize>> {
        let Some((interval, keys)) = self.view_keys_of(slot) else { return Vec::new() };
        keys.into_iter().map(|key| self.series_of(key, interval)).collect()
    }

    /// Mount `slot`'s SET's series ids, `None` for one not filed yet (`moment.rs`'s "A strategy's set"): its row of
    /// [`CoreCold::mount_view_series`] (its own, then each declared leg at its venue) when it declared a leg, else its
    /// own series alone; the inputs are its [`CoreCold::inputs`]'. No name is looked up for a resolved row.
    pub(crate) fn set_series_of(&self, slot: usize) -> Vec<Option<usize>> {
        match self.cold.mount_view_series.get(slot) {
            Some(row) if !row.is_empty() => row.clone(),
            _ => vec![self.mount_series_id(slot)],
        }
    }

    /// The keys of [`Self::set_series_of`]'s row, place for place: what a held step's line names (`moment.rs`).
    /// Cold.
    pub(crate) fn set_keys_of(&self, slot: usize) -> Vec<SeriesKey> {
        let Some(interval) = self.mount_interval(slot) else { return Vec::new() };
        let instruments = match self.view_keys_of(slot) {
            Some((_, keys)) => keys,
            None if self.hot.mounts.get(slot).is_some_and(Option::is_some) => {
                vec![self.mount_v(slot)]
            }
            None => Vec::new(),
        };
        instruments.into_iter().map(|instrument| SeriesKey { instrument, interval }).collect()
    }

    /// The typed instruments of mount `slot`'s rows of [`CoreCold::mount_view_series`], its own first, then each
    /// declared leg's at the venue rule `CoreThread::declared_views` reads it by (`leg_venue`), and the mount's typed
    /// interval: `None` for a slot that declared nothing or holds no mount. Cold.
    fn view_keys_of(&self, slot: usize) -> Option<(Option<BarInterval>, Vec<InstrumentKey>)> {
        let legs = self.hot.mount_symbols.get(slot).map_or(&[][..], Vec::as_slice);
        let m = self.hot.mounts.get(slot).and_then(Option::as_ref).filter(|_| !legs.is_empty())?;
        let own = self.cold.mount_vs.get(slot)?;
        let own = InstrumentKey { venue: m.venue, symbol: own.symbol };
        let rows = legs.iter().map(|leg| InstrumentKey {
            venue: self.leg_venue(slot, leg.name_key, m.venue),
            symbol: leg.symbol_key,
        });
        Some((self.mount_interval(slot), std::iter::once(own).chain(rows).collect()))
    }

    /// The id of the series mount `slot`'s names (venue, symbol, interval) name: its instrument the typed one the
    /// mount's door interned once ([`CoreCold::mount_vs`], read through [`Self::mount_v`], out of line, as this runs
    /// behind [`Self::mount_series_id`]'s guard on fold paths), its interval the typed one ([`Self::mount_interval`]).
    fn series_named_by(&self, slot: usize) -> Option<usize> {
        if self.hot.bars.is_empty() || self.hot.mounts.get(slot).is_none_or(Option::is_none) {
            return None;
        }
        self.series_of(self.mount_v(slot), self.mount_interval(slot))
    }

    /// The id of the series of `instrument` at `interval` (a mount's typed interval, [`Self::mount_interval`]):
    /// `None` while no series is filed or for a mount whose interval word no `BarInterval` reads. Never on a bar
    /// lane, which carries the key.
    #[inline]
    pub(crate) fn series_of(
        &self,
        instrument: InstrumentKey,
        interval: Option<BarInterval>,
    ) -> Option<usize> {
        if self.hot.bars.is_empty() {
            return None;
        }
        self.hot.bars.get_index_of(&SeriesKey { instrument, interval: interval? })
    }

    /// The id of mount `slot`'s OWN series (its venue, symbol and interval), `None` before that series' first bar
    /// and for an empty slot: read by number ([`CoreHot::mount_series`](super::CoreHot::mount_series)). Only a slot the table holds no id for
    /// (its series not filed yet, or the slot out for a hook when the table was resolved) is asked by its names.
    #[inline]
    pub(crate) fn mount_series_id(&self, slot: usize) -> Option<usize> {
        match self.hot.mount_series.get(slot) {
            Some(Some(id)) => Some(*id),
            _ => self.series_named_by(slot),
        }
    }

    /// Bring [`CoreCold::published_bars`] to the series as they stand, for the snapshot a publish builds
    /// (`crate::snapshot::build` clones it): per series a refcount and the forming bar, its typed key copied once,
    /// when the series is listed. The two maps list the series in one order, as neither ever removes one.
    pub(crate) fn sync_published_bars(&mut self) {
        for (id, (key, series)) in self.hot.bars.iter().enumerate() {
            let closed = series.closed.published();
            let forming = series.forming.clone();
            match self.cold.published_bars.get_index_mut(id) {
                Some((_, published)) => *published = BarSeries { closed, forming },
                None => {
                    self.cold.published_bars.insert(*key, BarSeries { closed, forming });
                }
            }
        }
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

    /// The source bar that closes next, `None` past the source's end or once the history left it (a bar
    /// message filed onto the series).
    pub(crate) fn upcoming(&self) -> Option<&Bar> {
        self.buf.get(self.len)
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
    route: Option<SeriesRoute>,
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
    book: u32,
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
