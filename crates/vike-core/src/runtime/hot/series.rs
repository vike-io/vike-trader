//! HOT: the bar series a usual run reads by number: a closed bar's series id (`bar_series_id`), the series' account
//! and its book as planned (`series_account`, `series_book`), and a mount slot's own series and bar length
//! (`mount_series_id`, its fallback `series_named_by`, `mount_bar_ms`). The role's contract and its types:
//! `crates/vike-core/src/runtime/series.rs`; its rare code: `crates/vike-core/src/runtime/cold/series.rs`.

use vike_marketdata::interval::BarInterval;

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Series `id`'s ACCOUNT: [`Self::series_route`]'s `primary` when it takes the series' symbol, kept with the route (a
    /// debug build asks again and asserts it), so a bar probes no symbol set.
    ///
    /// `inline(always)`: as that one (P1, P3); F0 2026-12-08, the four series marks unmarked together: core-msg
    /// +12/bar.
    ///
    /// How often: once or twice per bar a moment's fold reads the route for (its fills at the open, its closing price),
    /// and once per series when a history run takes its plan (`run_plan`); the resolve only at a series' first bar
    /// after the plan generation moved.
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
    ///
    /// How often: with [`Self::series_account`], once per bar whose fills at the open are handed to the account's
    /// client (`moment_fill_at_open`), and once per series when a history run takes its plan.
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

    /// **A closed bar's series id** (the `Ingest::BarClose` arm and `count_bar_close`): its key's series as
    /// [`Self::series_id`] answers, found by `lane`, the number its producer stamped (the module doc). A core of one
    /// series whose filed key is the bar's (its venue, its symbol's handle at the same address and its interval)
    /// answers here, as [`Self::series_id`] does, with no call; any other bar asks [`Self::bar_series_by_lane`], out
    /// of line, so the bar arm inlines no map lookup.
    ///
    /// `inline(always)`: the bar arm's per-bar test, one series' compare in line and the rest one call; F0 2026-12-13
    /// against a plain `#[inline]`: `core-msg` +2.0 instr/bar (1M bars, full and idle).
    ///
    /// How often: once per closed bar that comes as a message (the `Ingest::BarClose` arm and a trade-count bar's
    /// `count_bar_close`).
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

    /// Mount `slot`'s bar length in ms (`0`: its interval names none), read by number ([`CoreHot::mount_bar_ms`](super::CoreHot::mount_bar_ms));
    /// only a slot the table holds none for is asked its typed interval ([`Self::mount_interval`]).
    ///
    /// How often: once per fill delivered to a mount (`dispatch_applied_fills_rounds`), and where a step, a broker or a
    /// restore reads the slot's bar length; the typed interval is asked only for a slot the table holds no length for.
    #[inline]
    pub(crate) fn mount_bar_ms(&self, slot: usize) -> i64 {
        match self.hot.mount_bar_ms.get(slot) {
            Some(Some(ms)) => *ms,
            _ => self.mount_interval(slot).and_then(BarInterval::step_ms).unwrap_or(0),
        }
    }

    /// The id of the series mount `slot`'s names (venue, symbol, interval) name: its instrument the typed one the
    /// mount's door interned once ([`CoreCold::mount_vs`], read through [`Self::mount_v`], out of line, as this runs
    /// behind [`Self::mount_series_id`]'s guard on fold paths), its interval the typed one ([`Self::mount_interval`]).
    ///
    /// How often: behind [`Self::mount_series_id`], for a slot the table holds no id for: every fill and heard order
    /// event of a mount whose series is not filed (a tick run files none, and this answers at its first test); also
    /// once per slot at a mount change and, in a debug build, at a filing.
    pub(in crate::runtime) fn series_named_by(&self, slot: usize) -> Option<usize> {
        if self.hot.bars.is_empty() || self.hot.mounts.get(slot).is_none_or(Option::is_none) {
            return None;
        }
        self.series_of(self.mount_v(slot), self.mount_interval(slot))
    }

    /// The id of mount `slot`'s OWN series (its venue, symbol and interval), `None` before that series' first bar
    /// and for an empty slot: read by number ([`CoreHot::mount_series`](super::CoreHot::mount_series)). Only a slot the table holds no id for
    /// (its series not filed yet, or the slot out for a hook when the table was resolved) is asked by its names.
    ///
    /// How often: once per fill and per heard order event delivered to a mount (`dispatch_applied_fills_rounds`,
    /// `deliver_order_event`), and where a count step, a held close or a restore reads the slot's series.
    #[inline]
    pub(crate) fn mount_series_id(&self, slot: usize) -> Option<usize> {
        match self.hot.mount_series.get(slot) {
            Some(Some(id)) => Some(*id),
            _ => self.series_named_by(slot),
        }
    }
}
