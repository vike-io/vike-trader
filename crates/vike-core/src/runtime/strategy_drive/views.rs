//! HOT: runs on every order and fill of a usual run (`strategy_route`); no split without an F0.
//! The read side of a declared-multi mount: its per-symbol views and the venue a leg resolves to.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// The per-symbol position/mark tables a DECLARED-multi mount's `OrderBroker::position(symbol)` /
    /// `price(symbol)` read from.
    ///
    /// (This doc block used to carry [`Self::drain_broker`]'s own paragraphs as its lead — the two
    /// were one comment with no `fn` between them, so `drain_broker` rendered UNDOCUMENTED while its
    /// text advertised this method. They are separated here; no wording was dropped, it moved onto
    /// `drain_broker`.)
    ///
    /// ## ONE RULE: the table carries every declared instrument EXCEPT the DISPATCHING symbol
    ///
    /// `LiveBrokerState::declared_read` falls back to the `position`/`price` SCALARS when the requested
    /// symbol is absent from these tables, and those scalars describe the **dispatching** series
    /// (`key.instrument.symbol` on the bar lane, the tick's symbol on the tick lane, the FILL's symbol on the fill
    /// lane). So the two halves partition cleanly: the scalar owns the dispatching symbol, the table
    /// owns everything else the mount declared.
    ///
    /// Leaving the mount's OWN symbol out of the table was a silent misread, and it was reachable
    /// from shipped code: the file `strategies/pairs/pairs_zscore.rs`'s `PairsZScore` evaluates from
    /// whichever leg's bar completes the pair, and its `flatten` reads `broker.position(&symbol)` for BOTH legs before
    /// submitting `p.abs()` at `vike_model::closing_side(p)`. Reached from a leg-B dispatch it closed
    /// leg A with leg B's quantity — and, whenever the two legs' signs differ (the normal case for a
    /// beta-weighted spread), with the wrong SIDE. `OrderBrokerSimulator` indexes every read by symbol, so the
    /// same strategy backtested correctly. `crates/vike-simulator/tests/parity/multi_symbol_read_parity.rs`
    /// pins the law in both engines.
    ///
    /// ⚠ **The dispatching symbol must NOT get a row, and that is load-bearing rather than an
    /// optimization.** On the fill lane the scalar is `AppliedFill::position_after` — the position
    /// after THIS fill, which is why a multi-fill batch shows each handler its own state rather than
    /// the batch's. A table row would answer from `position_size_of`, i.e. the account AFTER the
    /// whole batch folded, silently undoing that guarantee. On the bar/tick lanes the scalar is the
    /// fresher number too (this bar's close / this tick's price, versus the resolver's standing
    /// mark). The skip is by SYMBOL, not by (venue, symbol): `OrderBroker::position` takes a symbol and
    /// nothing else, so a table keyed any finer could not be looked up, and a mount that declares
    /// its own symbol again on a foreign venue simply cannot address the two apart.
    ///
    /// ## Which ENGINE each row is read from — the same one the ORDER would be routed to
    ///
    /// A row resolves against `engine_index_for_route_key(<that leg's venue>).unwrap_or(0)`, which is
    /// VERBATIM what `apply_intent` does with `OrderRequest::venue`, so a read and a write can never
    /// disagree about which book a leg lives in. Before this, every leg was read out of the
    /// DISPATCHING venue's engine, so a leg declared `MountLeg::at(symbol, other_venue)` — the shape an
    /// xEMM hedge requires by construction — reported the MAKER venue's position and price for the
    /// hedge instrument. A same-venue leg (`MountLeg::same_venue`, and the mount's own symbol) still
    /// resolves the mount's own venue, which is the engine the old code used on every lane that
    /// built these tables, so that path is byte-identical.
    ///
    /// A leg naming a venue this runtime mounts no engine for falls back to engine 0 — again
    /// `apply_intent`'s rule, so its orders and its reads land in the same (wrong, misconfigured)
    /// place rather than in two different ones.
    ///
    /// Owned values, never a borrow of engine state — the strategy call must not be able to alias
    /// the rest of the core (the same rule the rest of the ctx follows). EMPTY (no allocation, no
    /// engine reads) for every single-symbol mount, which is what keeps the ordinary dispatch
    /// byte-identical; a mount that declared nothing gets `Default` even while a SIBLING mount is
    /// multi-symbol.
    /// ⚠ **RESIDUAL, stated rather than glossed: a declared row is POST-BATCH state, and only the
    /// dispatching symbol is per-fill.**
    ///
    /// Every row here is `position_size_of(symbol)`, read when the views are built — which on the fill
    /// lane is AFTER the whole `applied_fills` batch has folded into the account. The dispatching
    /// symbol is protected (it has no row, so `LiveBroker::position` answers from
    /// `AppliedFill::position_after`), but a NON-dispatching declared leg is not: during
    /// `on_fill(fill_A)` a two-leg mount can read leg B's position reflecting a fill it has not yet
    /// been told about.
    ///
    /// That is look-ahead inside one batch, and a live-vs-backtest divergence — `OrderBrokerSimulator` folds
    /// and fires one fill at a time, so the same strategy sees per-fill state there and post-batch
    /// state here. Multi-fill batches are not hypothetical: a bar-close paper fill of two resting
    /// orders, or a reconcile fold, produces one.
    ///
    /// It is left as a residual rather than fixed because closing it means rebuilding each declared
    /// row from AppliedFill-era account state, which is a change to the fill fold rather than to
    /// this read — and the alternative shipped today (EMPTY tables, so a leg read answers with the
    /// DISPATCH's scalar, i.e. the wrong instrument entirely) is strictly worse than post-batch
    /// state for the right one. Naming it is the point: an earlier draft of this method claimed the
    /// per-fill guarantee was preserved for every leg, and it is not.
    pub(crate) fn declared_views(
        &self,
        mount_index: usize,
        skip_symbol: Option<vike_marketdata::Symbol>,
    ) -> DeclaredViews {
        let mut views = DeclaredViews::default();
        self.declared_views_into(mount_index, skip_symbol, &mut views);
        views
    }

    /// [`Self::declared_views`] written into `out`, its tables emptied first and their capacity kept.
    fn declared_views_into(
        &self,
        mount_index: usize,
        skip_symbol: Option<vike_marketdata::Symbol>,
        out: &mut DeclaredViews,
    ) {
        out.positions.clear();
        out.prices.clear();
        out.bar_views.clear();
        out.leg_values = None;
        if self.rare & RARE_MOUNT_MULTI == 0 || self.hot.mount_symbols[mount_index].is_empty() {
            return;
        }
        // A transiently-taken slot (mid another hook dispatch) leaves the mount's own venue unknown,
        // and guessing it would resolve every `venue: None` leg against the wrong engine. Not
        // reachable from any call site today — every one of them builds the views BEFORE its
        // `take()` — but silently answering from the wrong book is the whole defect this method
        // exists to remove, so it declines instead.
        // `interval` joins venue+symbol because the BAR table is keyed on the full `SeriesKey`
        // (instrument and interval). A declared leg rides the MOUNT's interval by construction — the bar
        // lane only dispatches a leg whose `key.interval` is `m.interval` — so there is no second interval to
        // choose between.
        let Some(own_venue) = self.hot.mounts[mount_index].as_ref().map(|m| m.venue) else {
            return;
        };
        // the slot's rows as the plan generation stands (`ready_view_rows`): the tables written off them, no venue,
        // engine or route resolved per row; a debug build writes them the long way too and compares
        if let Some((at, rows)) = self.cold.mount_view_rows.get(mount_index)
            && *at == self.hot.plan_gen
            && !rows.is_empty()
        {
            self.views_from_rows(mount_index, rows, skip_symbol, true, out);
            #[cfg(debug_assertions)]
            self.debug_check_views_from_rows(mount_index, own_venue, skip_symbol, out, true);
            return;
        }
        self.declared_views_long(mount_index, own_venue, skip_symbol, out);
    }

    /// [`Self::declared_views_into`]'s tables resolved row by row from the mount's declaration (a slot whose rows are not
    /// resolved at this plan generation, and a debug build's compare): `own_venue` the mount's venue.
    fn declared_views_long(
        &self,
        mount_index: usize,
        own_venue: vike_model::Venue,
        skip_symbol: Option<vike_marketdata::Symbol>,
        out: &mut DeclaredViews,
    ) {
        let interval = self.mount_interval(mount_index);
        // The values were resolved cold (`rebuild_leg_values`): one refcount bump, no lookup.
        out.leg_values = self.cold.mount_leg_values.get(mount_index).map(Arc::clone);
        // The mount's OWN symbol goes in FIRST, so that a mount which also declares its own symbol
        // as a leg on a FOREIGN venue still reads its own book under that name: `declared_read`
        // takes the first match, and the mount's own instrument is the less surprising answer for
        // the mount's own symbol.
        // each row's series, resolved cold (`rebuild_mount_series`, a filing); a slot the table holds no row for asks
        // by its key
        let legs = self.hot.mount_symbols[mount_index].len();
        let cached = self.cold.mount_view_series.get(mount_index).filter(|r| r.len() == legs + 1);
        let row_series = |k: usize, venue, symbol: vike_marketdata::Symbol| {
            cached.map_or_else(
                || self.series_of(vike_model::InstrumentKey { venue, symbol }, interval),
                |r| r[k],
            )
        };
        let own = (self.mount_v(mount_index).symbol, self.mount_v(mount_index).symbol);
        let series = row_series(0, own_venue, own.1);
        self.push_view(series, mount_index, own_venue, own, interval, skip_symbol, out);
        for (k, leg) in self.hot.mount_symbols[mount_index].iter().enumerate() {
            // The read half of [`Self::leg_venue`]'s one rule, which the write half (`resolve_intent_key`) asks
            // too: a declared leg trades on its own venue, a `venue: None` one on the mount's, whichever series
            // dispatched (the fallback is a name no leg declares, which this walk never asks).
            let leg_venue = self.leg_venue(mount_index, leg.name_key, own_venue);
            self.push_view(
                row_series(k + 1, leg_venue, leg.symbol_key),
                mount_index,
                leg_venue,
                (leg.name_key, leg.symbol_key),
                interval,
                skip_symbol,
                out,
            );
        }
    }

    /// Mount `slot`'s bar rows and leg values lent into its step broker, in its slot, for a step or a delivery whose
    /// legs' positions and prices are the hook's to ask (`StepLane::DeclaredBar`, `StepLane::DeclaredTick`, a fill's
    /// `LiveBroker::filling`): its rows made ready ([`Self::ready_view_rows`]), then [`Self::keep_bar_views_in_slot`].
    ///
    /// Out of line: in `deliver_to_slot`, which both delivery loops take in line, the tables' value and its writes laid
    /// out the whole loop anew for a mount that declared none (F0 2026-12-12 with the tables keyed by handle:
    /// tick-core 100 +5 instr/order, core-count +7/fill, all spills and jumps).
    #[inline(never)]
    pub(crate) fn lend_bar_views_in_slot(&mut self, slot: usize) {
        self.ready_view_rows(slot);
        self.keep_bar_views_in_slot(slot);
    }

    /// **A declared hook's tables** (a plain step's, `CoreThread::step_heard_plain_declared`, and a rare step's, a
    /// tick step's and an order event's, [`Self::lend_bar_views_in_slot`]; the slot's rows ready): slot `slot`'s step
    /// broker's bar rows and leg values made this hook's, and NOT its positions and prices, which the hook answers when
    /// the strategy asks (`broker/slot.rs`'s `StepQuotes`). The rows the slot's last hook left in the broker are KEPT
    /// while each still names its series' buffer and the leg values are the slot's: each history moved to its series'
    /// length ([`BarHistory::follow`]: what a clone would be, no refcount taken or dropped); else they are written
    /// anew. A plain step leaves them in place, and so does every other hook while a history run of several engines
    /// steps (`CoreCold::keep_bar_views`); else a hook's end lets them go (a quiet delivery empties them, a drain's
    /// park empties them), and so does the run's end ([`Self::release_kept_views`]), so no broker holds a series'
    /// buffer past the run. A debug build writes the tables the long way too, compares the bar rows, and lends its
    /// positions and prices, so every answer at the ask is compared with its row.
    ///
    /// While a history run keeps them and neither the plan generation nor the series filed moved since they were last
    /// kept or written, the rows are the slot's still and each only follows its series by the id kept with it
    /// ([`Self::followed_bar_views`]), no row or name walked; that check is the call's line, the rest out of it
    /// ([`Self::keep_bar_views_long`]: sharing its frame, the check saved and restored six registers a keep).
    #[inline]
    pub(crate) fn keep_bar_views_in_slot(&mut self, slot: usize) {
        if !self.followed_bar_views(slot) {
            self.keep_bar_views_long(slot);
        }
        #[cfg(debug_assertions)]
        self.debug_check_kept_views(slot);
    }

    /// [`Self::keep_bar_views_in_slot`] past its fast path: the rows checked the long way, else written anew, then
    /// stamped while a history run keeps them. Out of line: a slot's first keep in a run, and its first after a writer.
    #[inline(never)]
    fn keep_bar_views_long(&mut self, slot: usize) {
        if !self.kept_bar_views(slot) {
            self.write_bar_views(slot);
        }
        if self.cold.keep_bar_views {
            self.stamp_bar_views(slot);
        }
    }

    /// [`Self::keep_bar_views_in_slot`]'s fast path: `true` when slot `slot`'s broker's bar rows were kept or written
    /// at this plan generation and series count in a history run that keeps them (`MountBroker::views_at`), its leg
    /// values are the slot's, and each row still names its kept series' buffer, now moved to that series' length;
    /// `false`, and the rows may be part moved (the long check or the write takes them whole), otherwise.
    #[inline]
    fn followed_bar_views(&mut self, slot: usize) -> bool {
        let CoreThread { hot: CoreHot { mount_brokers, bars, plan_gen, .. }, cold, .. } = self;
        let Some(Some(mb)) = mount_brokers.get_mut(slot) else { return false };
        if !cold.keep_bar_views
            || mb.views_at != Some((*plan_gen, bars.len()))
            || mb.broker.bar_views.len() != mb.view_series.len()
        {
            return false;
        }
        let same_values = match (&mb.broker.leg_values, cold.mount_leg_values.get(slot)) {
            (Some(kept), Some(values)) => Arc::ptr_eq(kept, values),
            _ => false,
        };
        if !same_values {
            return false;
        }
        // a `for`, not `Iterator::all`: that one stayed a call of its own (52 instructions a keep)
        let series = bars.as_slice();
        for ((_, history), &id) in mb.broker.bar_views.iter_mut().zip(&mb.view_series) {
            if !history.follow(&series[id].closed) {
                return false;
            }
        }
        true
    }

    /// Keep with slot `slot`'s broker the plan generation, the series count and each bar row's series its rows now
    /// stand at ([`Self::followed_bar_views`]'s word), or none when a row has no series. Cold: a slot's first keep in a
    /// run, and its first after a writer moved the plans or a series was filed.
    #[cold]
    #[inline(never)]
    fn stamp_bar_views(&mut self, slot: usize) {
        let at = (self.hot.plan_gen, self.hot.bars.len());
        let CoreThread { hot: CoreHot { mount_brokers, .. }, cold, .. } = self;
        let Some(Some(mb)) = mount_brokers.get_mut(slot) else { return };
        mb.views_at = None;
        mb.view_series.clear();
        let (Some((_, rows)), Some(cached)) =
            (cold.mount_view_rows.get(slot), cold.mount_view_series.get(slot))
        else {
            return;
        };
        if cached.len() != rows.len() {
            return;
        }
        for row in rows.iter().filter(|r| r.first) {
            let Some(id) = cached[row.k] else {
                mb.view_series.clear();
                return;
            };
            mb.view_series.push(id);
        }
        if mb.view_series.len() == mb.broker.bar_views.len() {
            mb.views_at = Some(at);
        }
    }

    /// Whether slot `slot`'s step broker's bar rows and leg values could be kept for this step
    /// ([`Self::keep_bar_views_in_slot`]): each row the first of its name, of its series' buffer, moved to its length.
    /// `true` for a slot with no broker (nothing to write).
    fn kept_bar_views(&mut self, slot: usize) -> bool {
        let CoreThread { hot: CoreHot { mount_brokers, bars, .. }, cold, .. } = self;
        let Some(Some(mb)) = mount_brokers.get_mut(slot) else { return true };
        let b = &mut *mb.broker;
        let (Some((_, rows)), Some(values)) =
            (cold.mount_view_rows.get(slot), cold.mount_leg_values.get(slot))
        else {
            return false;
        };
        if !b.leg_values.as_ref().is_some_and(|kept| Arc::ptr_eq(kept, values)) {
            return false;
        }
        let Some(cached) = cold.mount_view_series.get(slot).filter(|r| r.len() == rows.len())
        else {
            return false;
        };
        let mut kept = b.bar_views.iter_mut();
        for row in rows.iter().filter(|r| r.first) {
            let Some((name, history)) = kept.next() else { return false };
            let follows = match cached[row.k] {
                Some(id) => *name == row.name && history.follow(&bars.as_slice()[id].closed),
                None => false,
            };
            if !follows {
                return false;
            }
        }
        kept.next().is_none()
    }

    /// Slot `slot`'s step broker's bar rows and leg values written anew off its rows ([`Self::views_from_rows`], no
    /// positions or prices), its tables taken out and put back so they keep their capacity.
    fn write_bar_views(&mut self, slot: usize) {
        let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) else { return };
        let mut views = DeclaredViews::take_from(&mut mb.broker);
        views.positions.clear();
        views.prices.clear();
        views.bar_views.clear();
        views.leg_values = None;
        if let Some((_, rows)) = self.cold.mount_view_rows.get(slot)
            && !rows.is_empty()
        {
            self.views_from_rows(slot, rows, None, false, &mut views);
        }
        if let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) {
            views.put_into(&mut mb.broker);
        }
    }

    /// A debug build's check of [`Self::keep_bar_views_in_slot`]: the slot's tables written the long way, the broker's
    /// bar rows and leg values equal to them, and their positions and prices lent, so every answer at the ask is
    /// compared with its row.
    #[cfg(debug_assertions)]
    fn debug_check_kept_views(&mut self, slot: usize) {
        assert_eq!(
            self.cold.mount_view_rows[slot].0, self.hot.plan_gen,
            "slot {slot}'s rows are ready"
        );
        let mut fresh = DeclaredViews::default();
        if let Some(own_venue) = self.hot.mounts[slot].as_ref().map(|m| m.venue) {
            self.declared_views_long(slot, own_venue, None, &mut fresh);
        }
        let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) else { return };
        let b = &mut *mb.broker;
        assert!(
            b.bar_views.len() == fresh.bar_views.len()
                && b.bar_views.iter().zip(&fresh.bar_views).all(|((a, x), (n, y))| {
                    a == n
                        && (BarHistory::ptr_eq(x, y)
                            || (x.as_slice().is_empty() && y.as_slice().is_empty()))
                }),
            "slot {slot}'s kept bar rows are not its tables'"
        );
        assert_eq!(
            b.leg_values.as_ref().map(Arc::as_ptr),
            fresh.leg_values.as_ref().map(Arc::as_ptr),
            "slot {slot}'s kept leg values"
        );
        b.positions = fresh.positions;
        b.prices = fresh.prices;
    }

    /// The bar rows and leg values kept in the declared slots' step brokers ([`Self::keep_bar_views_in_slot`]) let go
    /// at a history run's end, so no broker holds a series' buffer past the run (a held refcount makes a live append
    /// copy, `runtime/series.rs`): every slot's broker's tables emptied, as a park empties them, and the run's word to
    /// keep them past every hook (`CoreCold::keep_bar_views`) dropped. Cold: once a run.
    #[cold]
    #[inline(never)]
    pub(crate) fn release_kept_views(&mut self) {
        self.cold.keep_bar_views = false;
        for mb in self.hot.mount_brokers.iter_mut().flatten() {
            let b = &mut *mb.broker;
            b.positions.clear();
            b.prices.clear();
            b.bar_views.clear();
            b.leg_values = None;
        }
    }

    /// The tables of mount `mount_index` written off its `rows` ([`ViewRow`], [`Self::view_rows_now`]'s), into `out`
    /// (emptied by the caller), as the long way writes them ([`Self::push_view`]): each row's bar row where it is the first
    /// of its name, and its position and price rows where also no `skip_symbol` (the fill lane's), read off its engine,
    /// when `quotes`.
    fn views_from_rows(
        &self,
        mount_index: usize,
        rows: &[ViewRow],
        skip_symbol: Option<vike_marketdata::Symbol>,
        quotes: bool,
        out: &mut DeclaredViews,
    ) {
        out.leg_values = self.cold.mount_leg_values.get(mount_index).map(Arc::clone);
        let cached = self.cold.mount_view_series.get(mount_index).filter(|r| r.len() == rows.len());
        for row in rows {
            if !row.first {
                continue;
            }
            let series = match cached {
                Some(cached) => cached[row.k],
                None => self.series_of(
                    vike_model::InstrumentKey { venue: row.venue, symbol: row.symbol },
                    self.mount_interval(mount_index),
                ),
            };
            let closed = series.map(|id| self.hot.bars[id].closed.clone()).unwrap_or_default();
            out.bar_views.push((row.name, closed));
        }
        if quotes {
            self.leg_quotes_from_rows(rows, skip_symbol, &mut out.positions, &mut out.prices);
        }
    }

    /// The position and price rows of `rows` (each the first of its name, none for `skip_symbol`, the fill lane's),
    /// read off each row's engine, pushed onto `positions` and `prices` ([`Self::push_view`]'s rule: a price the
    /// resolver cannot answer writes no row).
    fn leg_quotes_from_rows(
        &self,
        rows: &[ViewRow],
        skip_symbol: Option<vike_marketdata::Symbol>,
        positions: &mut Vec<(vike_marketdata::Symbol, f64)>,
        prices: &mut Vec<(vike_marketdata::Symbol, f64)>,
    ) {
        for row in rows.iter().filter(|r| r.first && skip_symbol != Some(r.name)) {
            let engine = self.engine(row.engine);
            let pos =
                engine.position_size_of_key(row.symbol, vike_model::events::PositionSide::Both);
            positions.push((row.name, pos));
            let key = vike_model::InstrumentKey { venue: row.venue, symbol: row.symbol };
            if let Some(px) =
                engine.resolved_position_price(key, pos, &self.hot.config.price_config)
            {
                prices.push((row.name, px));
            }
        }
    }

    /// A debug build's positions and prices of slot `slot`'s step broker, written off its rows
    /// ([`Self::leg_quotes_from_rows`], `skip` given no row) before a delivery whose hook answers them at the ask
    /// (`StepLegQuotes`), so every answer is compared with its row; the tables are written the long way too and the two
    /// compared.
    #[cfg(debug_assertions)]
    pub(crate) fn write_leg_quotes(&mut self, slot: usize, skip: Option<vike_marketdata::Symbol>) {
        let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) else { return };
        let mut positions = std::mem::take(&mut mb.broker.positions);
        let mut prices = std::mem::take(&mut mb.broker.prices);
        positions.clear();
        prices.clear();
        if let Some((_, rows)) = self.cold.mount_view_rows.get(slot) {
            self.leg_quotes_from_rows(rows, skip, &mut positions, &mut prices);
        }
        if let Some(own_venue) = self.hot.mounts[slot].as_ref().map(|m| m.venue) {
            let mut long = DeclaredViews::default();
            self.declared_views_long(slot, own_venue, skip, &mut long);
            let bits =
                |t: &[(vike_marketdata::Symbol, f64)]| -> Vec<(vike_marketdata::Symbol, u64)> {
                    t.iter().map(|&(s, v)| (s, v.to_bits())).collect()
                };
            assert_eq!(bits(&positions), bits(&long.positions), "slot {slot}'s positions");
            assert_eq!(bits(&prices), bits(&long.prices), "slot {slot}'s prices");
        }
        if let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) {
            mb.broker.positions = positions;
            mb.broker.prices = prices;
        }
    }

    /// A debug build's compare of the tables [`Self::views_from_rows`] wrote (`out`) with the long way's
    /// ([`Self::declared_views_long`]): the same rows, the same numbers' bits, the same histories (`quotes`: the
    /// positions and prices too).
    #[cfg(debug_assertions)]
    fn debug_check_views_from_rows(
        &self,
        mount_index: usize,
        own_venue: vike_model::Venue,
        skip_symbol: Option<vike_marketdata::Symbol>,
        out: &DeclaredViews,
        quotes: bool,
    ) {
        let mut long = DeclaredViews::default();
        self.declared_views_long(mount_index, own_venue, skip_symbol, &mut long);
        let bits = |t: &[(vike_marketdata::Symbol, f64)]| -> Vec<(vike_marketdata::Symbol, u64)> {
            t.iter().map(|&(s, v)| (s, v.to_bits())).collect()
        };
        assert!(
            out.bar_views.len() == long.bar_views.len()
                && out.bar_views.iter().zip(&long.bar_views).all(|((a, x), (b, y))| {
                    a == b
                        && (BarHistory::ptr_eq(x, y)
                            || (x.as_slice().is_empty() && y.as_slice().is_empty()))
                }),
            "slot {mount_index}'s bar rows off its plan rows are not the long way's"
        );
        if quotes {
            assert_eq!(
                bits(&out.positions),
                bits(&long.positions),
                "slot {mount_index}'s positions"
            );
            assert_eq!(bits(&out.prices), bits(&long.prices), "slot {mount_index}'s prices");
        }
        assert_eq!(
            out.leg_values.as_ref().map(Arc::as_ptr),
            long.leg_values.as_ref().map(Arc::as_ptr),
            "slot {mount_index}'s leg values"
        );
    }

    /// **Mount `slot`'s [`ViewRow`]s as the facts stand**: [`Self::declared_views`]' rows in its order (the mount's own
    /// symbol, then each declared leg at its venue, [`Self::leg_venue`]), each with the engine its position and price are
    /// read from ([`Self::leg_engine`]) and whether it is the first row of its name. Empty for a slot that declared
    /// nothing or holds no mount. A plan row (`runtime/plans.rs`): every input is a planned fact (the slot's mount, its
    /// legs and its engine, the engine set), each moved by a writer of `move_plans`.
    fn view_rows_now(&self, slot: usize) -> Arc<[ViewRow]> {
        if self.rare & RARE_MOUNT_MULTI == 0 || self.hot.mount_symbols[slot].is_empty() {
            return Arc::from([]);
        }
        let Some(own_venue) = self.hot.mounts[slot].as_ref().map(|m| m.venue) else {
            return Arc::from([]);
        };
        let own = self.mount_v(slot).symbol;
        let named =
            std::iter::once((own, own, own_venue)).chain(self.hot.mount_symbols[slot].iter().map(
                |leg| (leg.name_key, leg.symbol_key, self.leg_venue(slot, leg.name_key, own_venue)),
            ));
        let mut rows: Vec<ViewRow> = Vec::with_capacity(self.hot.mount_symbols[slot].len() + 1);
        for (k, (name, symbol, venue)) in named.enumerate() {
            let first = !rows.iter().any(|r| r.name == name);
            let engine = self.leg_engine(slot, name, venue);
            rows.push(ViewRow { name, symbol, venue, engine, k, first });
        }
        rows.into()
    }

    /// Mount `slot`'s [`ViewRow`]s kept at this plan generation (`CoreCold::mount_view_rows`), else resolved now; a debug
    /// build resolves them afresh and asserts the kept ones equal them (`runtime/plans.rs`).
    pub(crate) fn ready_view_rows(&mut self, slot: usize) {
        match self.cold.mount_view_rows.get(slot) {
            Some((at, rows)) if *at == self.hot.plan_gen => {
                debug_assert_eq!(
                    **rows,
                    *self.view_rows_now(slot),
                    "slot {slot}'s view rows moved with no writer moving the plan generation"
                );
            }
            _ => self.resolve_view_rows(slot),
        }
    }

    /// [`Self::ready_view_rows`] at a slot whose rows are missing or older than the generation: resolved and kept. Cold:
    /// a declared slot's first lend after a writer.
    #[cold]
    #[inline(never)]
    fn resolve_view_rows(&mut self, slot: usize) {
        let rows = self.view_rows_now(slot);
        let table = &mut self.cold.mount_view_rows;
        if table.len() <= slot {
            table.resize(slot + 1, (0, Arc::from([])));
        }
        table[slot] = (self.hot.plan_gen, rows);
    }

    /// One leg's row in [`Self::declared_views`]' tables, read out of `venue`'s own engine (the leg's
    /// account's, [`Self::leg_engine`]): `(name, symbol)` is the strategy's name of the leg (its key, interned
    /// where the leg was declared), which keys the row, and the instrument's, which the engine is read by (the two
    /// differ for a leg named by its account, decision 0293).
    ///
    /// `series` is the row's bar series, resolved cold ([`CoreCold::mount_view_series`]) so a hook looks none up by its
    /// names; `interval` only lets a debug build check it against them.
    ///
    /// Writes NOTHING to the position/price tables for the DISPATCHING symbol (the ctx scalars
    /// answer for it — see [`Self::declared_views`]) and nothing for a symbol already in a table, so
    /// `declared_read`'s first-match scan can never see two rows for one symbol.
    ///
    /// A price the resolver cannot answer (`Missing` — no mark, no quote, no trade, no bar for that
    /// cell) writes NO price row while the POSITION row still lands, which leaves `OrderBroker::price` on
    /// its scalar fallback: there is no defensible number to invent, and a fabricated one would be
    /// indistinguishable from a real mark to the strategy reading it. (That fallback lands on the
    /// DISPATCHING series' price, which for a non-dispatching leg is the wrong instrument —
    /// `LiveBroker::price`'s doc carries the residual and why closing it is a separate change.)
    ///
    /// ## ⚠ The BAR row is written UNCONDITIONALLY — before the skip, for every declared symbol
    ///
    /// The two exclusions above are why neither table can answer "does this mount carry `symbol`",
    /// and `LiveBroker` needs exactly that to tell an uncarried symbol (answer EMPTY) from the fill
    /// lane's dispatching one (answer from the scalar). `bar_views` is therefore COMPLETE by
    /// construction and is the oracle `LiveBrokerState::carries` reads:
    ///
    /// - no skip, because there is no per-fill freshness to protect — the `bars` scalar is the
    ///   MOUNT's own history on every lane but bar/tick, so a row for the dispatching symbol is
    ///   strictly better information, not a regression;
    /// - a series this runtime has no bars for yet still gets a row, holding an EMPTY `Arc`. Missing
    ///   history is "no bars", and dropping the row would say "not carried" — which would then feed
    ///   `position`/`price` a `0.0` for a leg the mount genuinely holds.
    ///
    /// Same `(venue, symbol)` pair as the position row, hence the same `Self::leg_venue` rule: a leg's
    /// history comes from the venue its orders route to. A cross-venue mount reading `bars(leg)`
    /// during a bar of the SAME symbol on a different venue therefore gets the declared venue's
    /// series, matching what `position(leg)` already answers.
    fn push_view(
        &self,
        series: Option<usize>,
        mount_index: usize,
        venue: vike_model::Venue,
        (name_key, symbol): (vike_marketdata::Symbol, vike_marketdata::Symbol),
        interval: Option<vike_marketdata::interval::BarInterval>,
        skip_symbol: Option<vike_marketdata::Symbol>,
        out: &mut DeclaredViews,
    ) {
        let name = &name_key;
        // ⚠ `skip_symbol` is `Some` on the FILL lane ONLY, and that asymmetry is the point.
        //
        // On the fill lane the dispatching symbol MUST have no row: `LiveBroker::position` answers
        // it from `AppliedFill::position_after` — the state after THIS fill — which is the per-fill
        // snapshot guarantee `applied_fills` exists for. A table row would answer from
        // `position_size_of`, i.e. the account after the WHOLE batch folded, silently undoing it.
        //
        // On the bar / tick / reference lanes there is no such scalar to protect, and skipping
        // there would be a REGRESSION rather than a nicety: a declared leg read on its OWN bar used
        // to get a row, so `price(leg)` came from `resolved_position_price` — the `price_config`
        // resolver (mark > quote > trade > bar-close, with its staleness policy). Skipping drops it
        // to the raw `bar.close`, so a leg carrying a fresh venue mark would silently report the bar
        // close instead. That path was already wired and working; an earlier draft of this change
        // skipped unconditionally and altered it without saying so.
        if !out.bar_views.iter().any(|(s, _)| s == name) {
            debug_assert_eq!(
                series,
                self.series_of(vike_model::InstrumentKey { venue, symbol }, interval),
                "a stale cold series id"
            );
            let closed = series.map(|id| self.hot.bars[id].closed.clone()).unwrap_or_default();
            out.bar_views.push((name_key, closed));
        }
        if skip_symbol == Some(name_key) || out.positions.iter().any(|(s, _)| s == name) {
            return;
        }
        // ⚠ The MOUNT's engine when this leg is on the mount's own venue, the venue's default
        // account otherwise (a cross-exchange declared leg). Same rule as the WRITE half
        // (`EngineRoute::Mount`), reached through the same function — a leg whose read came from the
        // default account while its order went to a labelled one is the read/write split
        // [`Self::leg_venue`]'s own doc records as having been measured once already.
        let engine_index = self.leg_engine(mount_index, name_key, venue);
        let pos = self
            .engine(engine_index)
            .position_size_of_key(symbol, vike_model::events::PositionSide::Both);
        out.positions.push((name_key, pos));
        if let Some(px) = self.engine(engine_index).resolved_position_price(
            vike_model::InstrumentKey { venue, symbol },
            pos,
            &self.hot.config.price_config,
        ) {
            out.prices.push((name_key, px));
        }
    }

    /// Resolve [`CoreCold::mount_leg_values`]: for every DECLARED mount, its own symbol and each leg
    /// with the value the leg's account books it by (`Account::base_value_of_key`, on the engine
    /// [`Self::push_view`] reads that leg from, so the value, the position and the order name one
    /// book), the grid that engine's gate holds for it (its own `grid_by_symbol` row, which an
    /// admission installs) and its stream's delay label. COLD, and the table's one writer: at assembly,
    /// after a mount is added or removed (`recompute_mount_gates`), after an admission, a refresh or a
    /// release, after an account is added, stopped or detached, and after a stream's label changes on
    /// a core with a declared mount (`note_data_delay`) — every change to a value an account books a
    /// symbol by, to a label, or to the engine a leg resolves to. A dispatch only borrows the row. It
    /// states `RARE_ROW_AFTER_FOLD` too, from the same grids.
    #[cold]
    pub(crate) fn rebuild_leg_values(&mut self) {
        let values = (0..self.hot.mounts.len()).map(|i| self.leg_values_of(i)).collect();
        self.cold.mount_leg_values = values;
        // …and the legs each published mount row names (`MountView::legs`), from the same declaration.
        let rows = (0..self.hot.mounts.len()).map(|i| self.leg_rows_of(i)).collect();
        self.cold.mount_leg_rows = rows;
        // …and the engines each mount's status folds (`trading_status.rs`), by the same resolution.
        self.rebuild_status_legs();
        // …and whether a fill's row has more to do after its fold (`RARE_ROW_AFTER_FOLD`): the file, or a lot by the
        // grids just read.
        let after = self.cold.order_owners.is_some()
            || self.hot.engine.gate.limits.holds_lot()
            || self.hot.extra_engines.iter().any(|(_, e)| e.gate.limits.holds_lot());
        set_rare_flag(&mut self.rare, RARE_ROW_AFTER_FOLD, after);
    }

    /// One mount's `(venue, symbol)` legs for its published row ([`CoreCold::mount_leg_rows`]): `None`
    /// for a mount that declared nothing (or a slot that holds no mount).
    fn leg_rows_of(&self, mount_index: usize) -> crate::runtime::core_thread::MountLegRow {
        let legs = self.hot.mount_symbols.get(mount_index).filter(|l| !l.is_empty())?;
        let m = self.hot.mounts.get(mount_index)?.as_ref()?;
        let rows: Vec<(String, String)> = legs
            .iter()
            .map(|l| {
                (
                    self.leg_venue(mount_index, l.name_key, m.venue).word().to_string(),
                    l.symbol.clone(),
                )
            })
            .collect();
        Some(rows.into())
    }

    /// One mount's row of [`Self::rebuild_leg_values`]; EMPTY for a mount that declared nothing (or
    /// a slot that holds no mount).
    fn leg_values_of(&self, mount_index: usize) -> Arc<[crate::runtime::broker::state::LegFacts]> {
        let legs = self.hot.mount_symbols.get(mount_index).filter(|l| !l.is_empty());
        let (Some(legs), Some(Some(m))) = (legs, self.hot.mounts.get(mount_index)) else {
            return Arc::from([]);
        };
        // `declared_views`' order (the mount's own symbol first, first match wins) and its venue rule.
        let own = self.cold.mount_vs[mount_index].symbol;
        let names =
            std::iter::once((m.venue, own, own)).chain(legs.iter().map(|l| {
                (self.leg_venue(mount_index, l.name_key, m.venue), l.name_key, l.symbol_key)
            }));
        let mut out: Vec<crate::runtime::broker::state::LegFacts> =
            Vec::with_capacity(legs.len() + 1);
        for (venue, name_key, symbol) in names {
            if out.iter().any(|(s, ..)| *s == name_key) {
                continue;
            }
            let engine = self.engine(self.leg_engine(mount_index, name_key, venue));
            // The leg's OWN row only: `grid_for` answers the engine's scalars (another symbol's grid)
            // for a symbol with none.
            let limits = &engine.gate.limits;
            let grid = limits.grid_row(symbol).is_some().then(|| limits.grid_for(symbol));
            // The label the leg's own `(venue, symbol)` stream reported (decision 0140), the table the
            // submit path stamps its orders from.
            let delay = self.delay_of(vike_model::InstrumentKey { venue, symbol });
            out.push((name_key, engine.account.base_value_of_key(symbol), grid, delay));
        }
        out.into()
    }

    /// **THE one rule for "which venue does this declared leg live on".**
    ///
    /// A `MountLeg::at(symbol, venue)` names its venue; a `MountLeg::same_venue(symbol)` does not, and
    /// falls back to `fallback`.
    ///
    /// ⚠ It exists because the READ side and the WRITE side each had their OWN copy of that
    /// fallback and the two copies DISAGREED. [`Self::declared_views`] fell back to the MOUNT's
    /// venue; [`Self::resolve_intent_key`] falls back to whatever `drain_broker` passed it, which
    /// is the DRAIN's venue. On the bar and tick lanes those are the same string, so nothing showed
    /// — but on the order-event and fill lanes the drain venue is the EVENT's venue, which on a
    /// cross-venue mount is routinely foreign.
    ///
    /// The concrete failure that made this one function: a mount on binance/BTCUSDT declaring
    /// `MountLeg::at("ETHUSDT", vike_model::Venue::Bybit)` and `MountLeg::same_venue("SOLUSDT")`. A hedge fill
    /// arrives on bybit/ETHUSDT; inside `on_fill` the strategy reads SOLUSDT's `position` — served
    /// from BINANCE's engine — then submits SOLUSDT, which routes to BYBIT. Read and write land in
    /// different books, silently, with no error anywhere.
    ///
    /// Both callers pass the SAME `fallback`, so they cannot diverge again: there is one rule and
    /// one place it lives.
    ///
    /// ⚠ **But AGREEING is not the same as being RIGHT, and the first version of this rule agreed
    /// on the wrong answer.** It resolved a `venue: None` leg to `fallback` — the DRAIN's venue —
    /// on both sides. Run the scenario above through that: the hedge fill arrives on bybit, so the
    /// `same_venue("SOLUSDT")` leg resolves to BYBIT for the read *and* the write. They match, the
    /// stated rule holds, and both are wrong — `MountLeg::same_venue` is documented as "a leg on
    /// the mount's OWN venue", SOLUSDT's position is on binance, and the submitted order goes to an
    /// exchange the mount never named. Measured, not reasoned: `position(SOLUSDT)` read `0.0`
    /// against a seeded `11.0`, and the order landed on the hedge client.
    ///
    /// So a DECLARED leg with no venue of its own resolves to the MOUNT's venue, which is what the
    /// constructor means. `fallback` still answers for a symbol that is not a declared leg at all —
    /// the mount's own symbol, which the reads read on the mount's venue and for which
    /// [`Self::resolve_intent_key`] passes the mount's venue as `fallback` (step 12 of the one
    /// broker plan: `""` is the mount's own), and an undeclared symbol the order path is about to
    /// refuse.
    ///
    /// Byte-identical on the bar and tick lanes, which is where every shipped mount lives today: a
    /// same-venue leg's bar arrives on the mount's own venue, so `fallback` already WAS that venue
    /// and the two spellings pick the same string. Only a dispatch whose venue is foreign — a
    /// cross-venue fill or order event — changes, and only to the venue the leg was declared on.
    ///
    /// `a_same_venue_leg_reads_and_writes_the_same_book` is the gate, and it asserts BOTH halves
    /// land on the mount's venue rather than merely landing together — agreement alone is what the
    /// previous rule already had.
    ///
    /// `name` is the leg's name as its KEY (`MountLeg::name_key`, interned where the leg was declared; a strategy
    /// order's, interned where its text entered), so the leg is found by handle and no text is read.
    pub(crate) fn leg_venue(
        &self,
        mount_index: usize,
        name: vike_marketdata::Symbol,
        fallback: vike_model::Venue,
    ) -> vike_model::Venue {
        let Some(leg) = self.hot.mount_symbols[mount_index].iter().find(|l| l.name_key == name)
        else {
            // Not a declared leg: the dispatching series is the right default.
            return fallback;
        };
        if let Some(v) = leg.venue {
            return v;
        }
        // A declared `same_venue` leg: the MOUNT's own venue, by definition of the constructor.
        // A transiently-taken slot leaves that unknown, and guessing is what this method exists to
        // stop, so it declines to the caller's default — `declared_views` already returns empty in
        // that state, and no call site can reach it (each restores the mount before draining).
        self.hot.mounts[mount_index].as_ref().map_or(fallback, |m| m.venue)
    }

    /// The leg this mount declared under `name` when the strategy names it by its account
    /// (`SYMBOL@venue/LABEL`, decision 0293); `None` for every other name, one scan of the mount's legs by
    /// handle (`name` the name's key, as for [`Self::leg_venue`]; no text read).
    pub(super) fn leg_named_by_account(
        &self,
        mount_index: usize,
        name: vike_marketdata::Symbol,
    ) -> Option<&MountLeg> {
        self.hot
            .mount_symbols
            .get(mount_index)?
            .iter()
            .find(|l| l.names_an_account() && l.name_key == name)
    }

    /// **The ENGINE a leg the strategy names `name` (its key) books on**, read and written alike: a leg named by
    /// a LABELLED account, that account's engine (the one its orders' `account` routes to); every other
    /// name, the engine `EngineRoute::Mount` resolves for `venue`, as before (decision 0293).
    pub(crate) fn leg_engine(
        &self,
        mount_index: usize,
        name: vike_marketdata::Symbol,
        venue: vike_model::Venue,
    ) -> usize {
        self.leg_named_by_account(mount_index, name)
            .and_then(|leg| leg.account.as_ref())
            .and_then(|label| {
                let key = mount_account(venue, Some(*label));
                // an account that did not start reads its placeholder's empty book (decision 0305's ruling 3)
                self.engine_index_for_route_key(key).or_else(|| self.placeholder_of(key))
            })
            .or_else(|| self.route_of_venue(EngineRoute::Mount(mount_index), venue))
            .unwrap_or(0)
    }

    /// The SYMBOL and ACCOUNT an order on the leg the strategy names `name` (its key) is sent with: a leg named
    /// by its account sends its symbol (`MountLeg::symbol_key`) and carries its account; every other name is its
    /// own symbol and carries none, as before (decision 0293). Handles in, a handle out: no text read or copied.
    pub(crate) fn leg_order_target(
        &self,
        mount_index: usize,
        name: vike_marketdata::Symbol,
    ) -> (vike_marketdata::Symbol, Option<vike_model::accounts::account_keys::AccountLabel>) {
        match self.leg_named_by_account(mount_index, name) {
            Some(leg) => (leg.symbol_key, leg.account),
            None => (name, None),
        }
    }

    /// **The route a strategy intent of mount `mount_index` lowers by**: [`EngineRoute::Mount`], unless the
    /// intent names an ACCOUNT of the mount's own venue other than the mount's (a leg on another account of
    /// its venue, decision 0293). `EngineRoute::Mount` keeps the mount's own book on its own exchange and
    /// never consults the payload's account there, so such an intent lowers onto that account's engine
    /// ([`EngineRoute::Engine`]), or by the payload ([`EngineRoute::Payload`]) when no engine runs that
    /// account, which refuses it in words rather than placing it on the mount's book. A foreign venue's
    /// account is the payload's to resolve, as before. Order cadence: one match and, for an intent naming
    /// an account, one route-key lookup.
    pub(crate) fn strategy_route(&self, mount_index: usize, intent: &OrderIntent) -> EngineRoute {
        // a verb that opens on one book, the core's own table (`OrderIntent::account_address`): a submit, a bracket, an
        // order list, a combo, an arm, an exercise; every other verb keeps the mount's route
        let vike_model::OrderIntentAccount::OneBook { venue, account, .. } =
            intent.account_address()
        else {
            return EngineRoute::Mount(mount_index);
        };
        // an intent naming no account (most) keeps the mount's route with no engine read
        let Some(label) = account else {
            return EngineRoute::Mount(mount_index);
        };
        let mount_engine = self.mount_engine(mount_index);
        let engine_venue = self.engine(mount_engine).venue;
        if engine_venue != venue {
            return EngineRoute::Mount(mount_index);
        }
        let key = mount_account(engine_venue, Some(*label));
        match self.engine_index_for_route_key(key) {
            Some(i) if i == mount_engine => EngineRoute::Mount(mount_index),
            Some(i) => EngineRoute::Engine(i),
            None => EngineRoute::Payload,
        }
    }

    /// The name the strategy gives the instrument `symbol` a fill of engine `engine_index` (on `venue`)
    /// booked, when the mount declared it by an account of that engine: that leg's name (decision 0293),
    /// which is never `symbol` itself (`MountLeg::names_an_account`). `None`: the strategy names it
    /// `symbol`. Order cadence; one scan of the mount's legs by handle (none for a mount that declared none), the
    /// name answered as its key (`MountLeg::name_key`).
    pub(crate) fn leg_name_of_fill(
        &self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        engine_index: usize,
    ) -> Option<vike_marketdata::Symbol> {
        let route_key = self.engine(engine_index).route_key;
        self.hot
            .mount_symbols
            .get(mount_index)
            .and_then(|legs| {
                legs.iter().find(|l| {
                    l.names_an_account()
                        && l.symbol_key == symbol
                        && l.venue.is_some_and(|v| {
                            v == venue
                                && l.account
                                    .is_none_or(|label| mount_account(v, Some(label)) == route_key)
                        })
                })
            })
            .map(|l| l.name_key)
    }
}
