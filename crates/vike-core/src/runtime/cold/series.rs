//! COLD: the bar series' rare code: a series' route resolved (`resolve_route`, `route_now`, `account_now`,
//! `book_now`) and walked by a multi-account bar (`series_route_engine`), a numbered bar past one series and the
//! core's bar lane it keeps (`BarLanes`, `bar_series_by_lane`, `keep_bar_lane`), a series' filing (`file_series`,
//! `resolve_unfiled_mount_series`) and the width it filed, as a held release reads it (`bar_close_width`), the
//! per-mount numbers a mount change resolves (`rebuild_mount_numbers`, `rebuild_mount_series`, a slot's typed
//! interval and symbol, a set's rows) and the publish's bars (`sync_published_bars`). The role's contract and the types both sides read:
//! `crates/vike-core/src/runtime/series.rs`; its backtest path: `crates/vike-core/src/runtime/hot/series.rs`.

use crate::runtime::series::SeriesRoute;
use vike_marketdata::interval::BarInterval;
use vike_model::InstrumentKey;

use super::*;

/// **A core's bar lane** (`CoreCold::bar_lanes`, made on demand).
#[derive(Default)]
pub(crate) struct BarLanes {
    /// The registry (`vike_execution::SeriesLanes`) every `BarSender` of the core's handle (`CoreHandle::bar_sender`)
    /// and the history stepper's door (`crate::history::CoreStepper::series_no`) number their series in.
    pub(crate) registry: Arc<vike_execution::SeriesLanes>,
    /// At a number's index, the key a numbered bar first came with and that key's series id in
    /// [`CoreHot::bars`](super::CoreHot::bars), `None` for a number no bar brought yet. Written only by the cold
    /// `CoreThread::keep_bar_lane`, once per number.
    pub(super) table: Vec<Option<(SeriesKey, usize)>>,
}

/// The bar lane's numbers [`BarLanes::table`] keeps: a lane hands its series dense numbers from 0, so a number past
/// this (a stray one) is folded by its key and grows no table.
const MAX_LANE_SERIES: usize = 1 << 16;

impl<C: ExecutionClient> CoreThread<C> {
    /// `primary` when it takes series `id`'s symbol, as the engine's symbol set stands.
    ///
    /// How often: once per route resolved; a debug build asks it at every read of a series' account.
    pub(in crate::runtime) fn account_now(
        &self,
        id: usize,
        primary: Option<usize>,
    ) -> Option<usize> {
        let symbol = self.hot.bars.get_index(id)?.1.key.symbol;
        primary.filter(|&e| self.engine(e).accepts_symbol_key(symbol))
    }

    /// The position of series `id`'s book in `account`'s client, as the client answers now (`usize::MAX`: none).
    ///
    /// How often: once per route resolved; a debug build asks it at every read of a series' book.
    pub(in crate::runtime) fn book_now(&self, id: usize, account: Option<usize>) -> usize {
        let symbol = self.hot.bars[id].key.symbol;
        account.and_then(|e| self.engine(e).client.book_index(symbol)).unwrap_or(usize::MAX)
    }

    /// Series `id`'s route's `k`-th engine ([`Self::series_route`]'s list) read in place at this plan generation, the
    /// route resolved first when it is not: a multi-account bar walks it by index, with no list copied (a `Vec`
    /// clone allocated per bar). Out of line: only a multi-account core walks it.
    ///
    /// How often: once per engine of the venue, per bar, on a multi-account core (`moment_fill_at_open_multi`); never
    /// on any other core.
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
    ///
    /// How often: once per route resolved; a debug build asks it at every read of a series' route.
    pub(in crate::runtime) fn route_now(&self, key: &SeriesKey) -> (Option<usize>, Vec<usize>) {
        let venue = key.instrument.venue;
        let primary = self.account_of(key.instrument);
        let engines = if self.rare & RARE_MULTI_ACCOUNT != 0 {
            self.engines_of_venue(venue)
        } else {
            Vec::new()
        };
        (primary, engines)
    }

    /// Series `id`'s route (`key` its names) resolved at generation `plan`, and kept.
    ///
    /// How often: once per series at its first closed bar, and at its first after the plan generation moved.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn resolve_route(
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

    /// [`Self::bar_series_id`] past one series: a numbered bar whose key is the key its number first came with reads
    /// the id at the number's index of [`BarLanes::table`], with no hash. Any other bar (no number, a number
    /// seen for the first time, or a stale one: another lane's, or one stamped on another series) finds its series by
    /// the key ([`Self::series_id`], filed on first sight), and a number seen for the first time is kept for that key
    /// ([`Self::keep_bar_lane`]): a number decides how fast the series is found, never which. A debug build checks the
    /// table's answer against the map. Out of line, as [`CoreThread::mount_v`]: the bar arm inlined into `dispatch`
    /// asks it, and a fold function must not name a cold field (`crates/vike-core/CLAUDE.md`'s "Layout: read this
    /// before adding a file").
    ///
    /// How often: once per closed bar that comes as a message on a core of more than one series (a live core's bar
    /// lane); never for a core of one series.
    #[inline(never)]
    pub(in crate::runtime) fn bar_series_by_lane(
        &mut self,
        lane: vike_execution::SeriesLaneNo,
        key: SeriesKey,
    ) -> usize {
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
    /// [`MAX_LANE_SERIES`]). A slot held for another key keeps it.
    ///
    /// How often: once per lane number at its first bar, and per bar whose number is stale.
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

    /// [`Self::series_id`] on first sight of `key`: the series filed, its siblings marked, the mounts' series ids
    /// resolved again and the tick rows' plans dropped (their hearers' series). Out of line: a bar of a filed series
    /// never runs it.
    ///
    /// How often: once per series, at the first sight of its key.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn file_series(&mut self, key: SeriesKey) -> usize {
        let instrument = key.instrument;
        let bar_ms = key.interval.step_ms().unwrap_or(0);
        let id = self.hot.bars.insert_full(key, CoreSeries::new(instrument)).0;
        self.hot.bars[id].bar_ms = bar_ms;
        // another interval of the same (venue, symbol) filed before: a moment's paper book then takes the shorter
        // one's bar (`CoreThread::book_bar`)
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
        // a mount may name the series just filed, and so may a strategy's set (`moment.rs`)
        self.resolve_unfiled_mount_series(key, id);
        self.rebuild_set_slots();
        // and a tick row's hearer may hear its pair at its interval (`TickRow::series`): each row resolves again at its
        // next tick
        self.drop_tick_row_plans();
        id
    }

    /// The width of `key`'s bars, as [`Self::file_series`] filed it on each of its series: the NARROWEST of them when
    /// it has several (the board's rung does not say which wrote it, and a narrower width never ages a close fresher
    /// than it is), 0 when no series of it is filed or none has a fixed width (a trade-count bar). A typed-key walk
    /// over the filed series, no text read.
    ///
    /// How often: once per read of a held order's price condition on a live core (`release_price`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn bar_close_width(&self, key: InstrumentKey) -> i64 {
        self.hot
            .bars
            .values()
            .filter(|s| s.key == key && s.bar_ms > 0)
            .map(|s| s.bar_ms)
            .min()
            .unwrap_or(0)
    }

    /// [`Self::rebuild_mount_series`] once series `id` (`key`) is filed: only the slots no filed series answered yet
    /// can name it, and each compares its TYPED key ([`CoreCold::mount_vs`] and [`Self::mount_interval`]) with `key`,
    /// with no map lookup and no symbol interned per slot. A slot that holds an id keeps it, as the map never removes
    /// a series and a slot's names change only through [`Self::rebuild_mount_numbers`]; a waiting slot named no series
    /// filed before, so the new one is the only one it can name. A table whose length is not the mounts' is built
    /// whole. A declared slot's row of [`CoreCold::mount_view_series`] that still
    /// waits for a series compares its waiting entries the same way; a row built while its slot held no mount is
    /// asked again whole.
    ///
    /// How often: once per series filed.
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
    /// fill word are planned), and the series the mounts trade for the live moments (`cold/moment.rs`'s
    /// `plan_mounted_series`). Run where the tick table is rebuilt, at the end of `assemble_core` and in
    /// `recompute_mount_gates`: every change of a mount's names, legs or id ends there. Also whether any slot's strategy
    /// hears its orders' updates ([`super::HEARS_ORDER_UPDATES`]) and whether one is deaf to its fills
    /// ([`super::DEAF_TO_FILLS`]), asked of each strategy here, where they change, and the warmup each slot's coins
    /// still wait on ([`CoreCold::mount_warmups`]).
    ///
    /// How often: once at the core's assembly and once per mount change (a runtime mount, an unmount, a mount's fill
    /// word moved).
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
        // and each set's coins are asked whether they closed their strategy's warmup (`CoreCold::mount_warmups`)
        self.rebuild_mount_warmups();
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

    /// Mount `slot`'s interval, typed once where the mounts changed ([`CoreCold::mount_heard`]; `None` for an empty
    /// slot or a word no `BarInterval` reads): no lane reads the mount's interval text. Only a slot that table holds
    /// no row for yet (between its install and the rebuild) is read from its word. Out of line, as
    /// [`CoreThread::mount_v`]: the tick step inlined into `dispatch` asks it, and a fold function must not name the
    /// cold field (`crates/vike-core/CLAUDE.md`'s "Layout: read this before adding a file"); inline, it cost
    /// `core-msg --idle` +1.00 instr/bar (F0 2026-12-12: one more `mov` on `dispatch`'s bar arm, its registers
    /// reassigned).
    ///
    /// How often: per hook of a hook lane, per bar step delivered to a strategy that hears steps, and per bookkeeping
    /// read (a mount change, a series' filing, a tick row's resolve, a declared view's rows, a publish's mount rows, a
    /// restore); behind [`Self::mount_bar_ms`] and [`Self::series_named_by`] only for a slot the tables hold no row
    /// for.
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
    ///
    /// How often: once per mount row a publish builds (`mount_views`) and per refresh of a mount's trading copy.
    pub(crate) fn mount_symbol(&self, slot: usize) -> Option<vike_marketdata::Symbol> {
        match self.cold.mount_heard.get(slot).and_then(Option::as_ref) {
            Some(heard) => Some(heard.symbol()),
            None => Some(self.hot.mounts.get(slot)?.as_ref()?.symbol.as_str().into()),
        }
    }

    /// [`CoreHot::mount_series`](super::CoreHot::mount_series) by the mounts' names, every slot, and [`CoreCold::mount_view_series`] when some
    /// slot declared a leg (`any_mount_multi`): after a mount change (a filed series asks only the slots still
    /// unresolved, [`Self::resolve_unfiled_mount_series`]).
    ///
    /// How often: once per mount change; at a series' filing only when the table's length is not the mounts'.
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
    ///
    /// How often: once per slot at a mount change on a core with a declared mount, and at a filing for a row asked
    /// whole; a debug build asks it per row at every filing.
    fn view_series_of(&self, slot: usize) -> Vec<Option<usize>> {
        let Some((interval, keys)) = self.view_keys_of(slot) else { return Vec::new() };
        keys.into_iter().map(|key| self.series_of(key, interval)).collect()
    }

    /// Mount `slot`'s SET's series ids, `None` for one not filed yet (`moment.rs`'s "A strategy's set"): its row of
    /// [`CoreCold::mount_view_series`] (its own, then each declared leg at its venue) when it declared a leg, else its
    /// own series alone; the inputs are its [`CoreCold::inputs`]'. No name is looked up for a resolved row.
    ///
    /// How often: once per slot where a strategy's set is read: the sets' rebuild (a mount change, a series' filing), a
    /// run's refusal, a moment's check of a set and a held step's release.
    pub(crate) fn set_series_of(&self, slot: usize) -> Vec<Option<usize>> {
        match self.cold.mount_view_series.get(slot) {
            Some(row) if !row.is_empty() => row.clone(),
            _ => vec![self.mount_series_id(slot)],
        }
    }

    /// The keys of [`Self::set_series_of`]'s row, place for place: what a held step's line names (`moment.rs`).
    ///
    /// How often: once per run a set refuses, and per line a held step says.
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
    /// interval: `None` for a slot that declared nothing or holds no mount.
    ///
    /// How often: once per declared slot's row asked ([`Self::view_series_of`], [`Self::set_keys_of`]) and per row a
    /// filing still waits on.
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

    /// The id of the series of `instrument` at `interval` (a mount's typed interval, [`Self::mount_interval`]):
    /// `None` while no series is filed or for a mount whose interval word no `BarInterval` reads. Never on a bar
    /// lane, which carries the key.
    ///
    /// How often: once per series looked up by its typed names: a slot at a mount change, a declared view's row, a hook
    /// lane's history, a hearer at a tick row's resolve, a restore; behind [`Self::series_named_by`] only past its
    /// first test.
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

    /// Bring [`CoreCold::published_bars`] to the series as they stand, for the snapshot a publish builds
    /// (`crate::snapshot::build` clones it): per series a refcount and the forming bar, its typed key copied once,
    /// when the series is listed. The two maps list the series in one order, as neither ever removes one.
    ///
    /// How often: once per publish.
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
