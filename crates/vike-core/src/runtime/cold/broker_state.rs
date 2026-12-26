//! COLD: [`LiveBrokerState`] past the backtest path: the grid's and the universe's writers, the universe's doors and
//! words (an id past it, the outside names), a declared leg's status and delay, the in-bar facts' notes, the debug
//! checks, the refusals said in words, [`MountTradingStatus`]'s routes, [`MountUniverse`]'s builders and the rows a
//! park drops (`drop_rows`). The types and the buffers' one door: `crates/vike-core/src/runtime/broker/state.rs`; the
//! backtest path: `crates/vike-core/src/runtime/hot/broker_state.rs`.

use vike_model::SymbolId;

use super::*;

impl MountTradingStatus {
    /// The status of every route the mount trades on, once each, its own first: what it is told. A leg's is its
    /// route's first, and not the own route. An iterator, not a `Vec`: every mount is asked at every start tell, and a
    /// mount with no leg paid a `malloc` and a `free` for its one route (F0 2026-12-12, `CoreThread::tell_statuses`).
    ///
    /// How often: once per mount at every start tell and status tell; never per bar.
    pub(crate) fn routes(&self) -> impl Iterator<Item = vike_model::TradingStatus> + '_ {
        let legs = self.legs.as_deref().unwrap_or_default();
        let own = self.own;
        std::iter::once(own).chain(legs.iter().enumerate().filter_map(move |(k, &(_, status))| {
            let route = status.route();
            (route != own.route() && legs[..k].iter().all(|(_, s)| s.route() != route))
                .then_some(status)
        }))
    }
}

impl MountUniverse {
    /// The universe of `names`, each with its interned key, and no outside name asked yet; every market the UTC day.
    ///
    /// How often: once per mount slot's universe built (a mount, a change of its names or legs) and per test's
    /// universe.
    pub(crate) fn new(names: Vec<String>, keys: Vec<vike_marketdata::Symbol>) -> MountUniverse {
        MountUniverse { names, keys, outside: std::sync::Mutex::default(), market_days: Vec::new() }
    }

    /// The universe with each symbol's market day, in `names`' order (`market_days`).
    ///
    /// How often: once per mount slot's universe built, as [`Self::new`].
    pub(crate) fn in_markets(self, market_days: Vec<vike_model::MarketDayKind>) -> MountUniverse {
        MountUniverse { market_days, ..self }
    }

    /// Each id's handle, in `SymbolId` order: `[0]` the mount's own symbol, then each declared leg's name.
    ///
    /// How often: once per sandboxed mount's start (its pipe numbers the universe): live only.
    #[inline]
    #[must_use]
    pub fn keys(&self) -> &[vike_marketdata::Symbol] {
        &self.keys
    }

    /// The table of outside names, a poisoned lock's included (a door that panicked left a whole table).
    ///
    /// How often: once per name a strategy asks the door for outside its universe and per such id's words; never on a
    /// per-event path.
    pub(crate) fn outside(&self) -> std::sync::MutexGuard<'_, vike_model::OutsideNames> {
        self.outside.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl LiveBrokerState {
    /// The gate's grid for the mounted symbol, each `0.0` when unset (`RiskLimits`).
    ///
    /// How often: once per slot broker's grid taken again (`CoreThread::refresh_mount_trading`) and per emulated law's
    /// hook; never per bar step.
    pub fn set_grid(&mut self, lot_size: f64, tick_size: f64, min_qty: f64, min_notional: f64) {
        (self.lot_size, self.tick_size, self.min_qty, self.min_notional) =
            (lot_size, tick_size, min_qty, min_notional);
    }

    /// The mount's symbol universe ([`Self::universe()`], the slot's shared one), over whatever a spare held.
    ///
    /// How often: once per broker made for a slot (its universe), never per hook.
    pub(crate) fn set_universe(&mut self, universe: Option<Arc<MountUniverse>>) {
        debug_assert!(universe.as_ref().is_none_or(|u| u.names.len() == u.keys.len()));
        self.universe = universe;
    }

    /// A test's universe: `names` in order (the mount's own first, then its legs), each interned, as
    /// `CoreThread::mount_universe` builds a mount slot's, for a broker read or placed on by a leg's id.
    ///
    /// How often: once per test's broker (a test or `test-support` build only).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_universe_names(&mut self, names: &[&str]) {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let keys = names.iter().map(|n| vike_marketdata::Symbol::new(n)).collect();
        self.set_universe(Some(Arc::new(MountUniverse::new(names, keys))));
    }

    /// A test's universe whose markets keep `days`, in `names`' order ([`Self::set_universe_names`]'s, as
    /// `CoreThread::mount_universe` types a slot's off its series calendar).
    ///
    /// How often: once per test's broker (a test or `test-support` build only).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_universe_markets(&mut self, names: &[&str], days: &[vike_model::MarketDayKind]) {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let keys = names.iter().map(|n| vike_marketdata::Symbol::new(n)).collect();
        let universe = MountUniverse::new(names, keys).in_markets(days.to_vec());
        self.set_universe(Some(Arc::new(universe)));
    }

    /// The mount's symbol universe (the slot's shared one), `None` without one (a spare's, a test's): what a sandboxed
    /// mount's proxy lends its pipe by refcount, to number the universe by [`MountUniverse::keys`].
    ///
    /// How often: once per sandboxed mount's start (its proxy lends the universe): live only.
    #[inline]
    #[must_use]
    pub fn universe(&self) -> Option<&Arc<MountUniverse>> {
        self.universe.as_ref()
    }

    /// [`Self::universe()`]'s names, none without one.
    ///
    /// How often: once per forecast published, and per `symbols`, `symbol_name` or `symbol` call a strategy makes (at
    /// its start, mostly).
    pub(in crate::runtime) fn universe_names(&self) -> &[String] {
        self.universe.as_deref().map_or(&[], |u| &u.names)
    }

    /// The two inputs [`Self::set_leverage_inputs`] wrote, for the plan's debug compare (`CoreThread::lend_broker`).
    ///
    /// How often: once per lent hook in a debug build's compare (`CoreThread::lend_broker`); never in a release build.
    pub(crate) fn leverage_inputs(&self) -> (Option<f64>, Option<f64>) {
        (self.max_leverage, self.initial_margin_requirement)
    }

    /// The nine buffers, each asked: what [`Self::buffered`] stands for, read where the field is checked (a debug
    /// build) and where a broker is dropped (`CoreThread::drop_mount_brokers`, `park_mount_broker`), so a buffer a door
    /// was skipped for is said, never lost in silence.
    ///
    /// How often: once per debug build's check of a broker's field, and once per slot broker parked or dropped.
    pub(crate) fn buffers_empty(&self) -> bool {
        self.submissions.is_empty()
            && self.modifications.is_empty()
            && self.cancels.is_empty()
            && self.brackets.is_empty()
            && self.order_lists.is_empty()
            && self.combos.is_empty()
            && self.order_emulation_arms.is_empty()
            && !self.mass_cancel
            && self.forecasts.is_empty()
    }

    /// [`OrderBroker::place_exit_leg`]'s note on a broker whose book asked for the in-bar facts ([`Self::in_bar_facts`]):
    /// the leg it just buffered is one of the exit `first` names (`BufferedSubmitTerms::exit`; its mount the drain's to
    /// stamp, a broker knows no slot).
    ///
    /// How often: once per exit leg placed on a broker whose book asked for the in-bar facts; never on a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_exit_leg(&mut self, first: vike_model::OrderStrategyId) {
        if let Some(s) = self.buffer().submissions.last_mut() {
            let exit = vike_model::InBarExit { mount: 0, first };
            s.terms.get_or_insert_with(Box::default).exit = Some(exit);
        }
    }

    /// A fill's note on such a broker, at the end of the fill's hook
    /// (`crates/vike-core/src/runtime/cold/in_bar_facts.rs`'s `StrategyInBarFacts`): every order the hook buffered was
    /// placed answering the fill at `at` (`BufferedSubmitTerms::delivered_at`). The slot's broker is parked empty, so
    /// what it holds is the hook's.
    ///
    /// How often: once per fill hook of a strategy wrapped for the in-bar facts; never on a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_delivered_at(&mut self, at: f64) {
        if self.submissions.is_empty() {
            return;
        }
        for s in self.buffer().submissions.iter_mut() {
            s.terms.get_or_insert_with(Box::default).delivered_at = Some(at);
        }
    }

    /// A debug build's STRICT check right after a strategy call on a slot's step broker (a bar step, a tick step, a
    /// delivery), which was parked with nothing buffered: the field says exactly whether a buffer holds a row (no
    /// drain has run yet to empty one under a set field), or, over empty buffers, that the call spent ids past the
    /// counter it was `lent` ([`LiveBroker::spend_order_ids_through`]).
    ///
    /// How often: once per strategy call on a slot's step broker, in a debug build only.
    #[cfg(debug_assertions)]
    pub(crate) fn debug_check_buffered(&self, lent: vike_model::OrderStrategyIds) {
        let spent = self.ids.last() > lent.last();
        assert!(
            if self.buffered { !self.buffers_empty() || spent } else { self.buffers_empty() },
            "a strategy call's broker field disagrees with its nine buffers"
        );
    }

    /// A forecast on an id past the universe is REFUSED (decision 0318: a strategy forecasts only a symbol of its
    /// universe): nothing is buffered, and it is said at `warn!` once per name, in words naming its text
    /// (`vike_model::OutsideNames::refuse_forecast`, from the slot's table).
    ///
    /// How often: once per forecast a strategy publishes on an id past its universe; never on a usual run.
    #[cold]
    pub(in crate::runtime) fn refuse_forecast(&self, symbol: SymbolId) {
        let said = match self.universe.as_deref() {
            Some(u) => u.outside().refuse_forecast(symbol),
            None => vike_model::OutsideNames::default().refuse_forecast(symbol),
        };
        if let Some(said) = said {
            tracing::warn!(target: "vike_core::broker", "{said}");
        }
    }

    /// The symbol a rebalance leg names by its id: the universe's handle for it (the own id the mount's own symbol,
    /// `""` with no universe), an id past it the key of its words, which the law refuses as undeclared.
    ///
    /// How often: once per leg of a rebalance a strategy asks; never on a usual run.
    pub(in crate::runtime) fn leg_key(&self, symbol: SymbolId) -> vike_marketdata::Symbol {
        match self.universe.as_deref().and_then(|u| u.keys.get(symbol.index())) {
            Some(key) => *key,
            None if symbol == SymbolId::OWN => vike_marketdata::Symbol::default(),
            None => self.untraded_key(symbol),
        }
    }

    /// The key of an id past the universe: its words ([`Self::outside_words`]), interned.
    ///
    /// How often: once per order or rebalance leg naming an id past the universe; never on a usual run.
    #[cold]
    pub(in crate::runtime) fn untraded_key(&self, symbol: SymbolId) -> vike_marketdata::Symbol {
        vike_marketdata::Symbol::new(&self.outside_words(symbol))
    }

    /// The words of an id past the universe (`vike_model::OutsideNames::words`): the exact text of a name the door
    /// gave it to, else words that never show the untraded sentinel's number.
    ///
    /// How often: once per id past the universe an order, a leg or a read names; never on a usual run.
    #[cold]
    pub(in crate::runtime) fn outside_words(&self, symbol: SymbolId) -> String {
        match self.universe.as_deref() {
            Some(u) => u.outside().words(symbol),
            None => vike_model::OutsideNames::default().words(symbol),
        }
    }

    /// The door's answer for `name`, a text the universe does not hold ([`OrderBroker::symbol`]): its own id outside
    /// the universe, from the slot's table ([`MountUniverse::outside`]), said at `warn!` at its first ask; `None` with
    /// no universe (a spare's, a test's), which keeps no table, said too.
    ///
    /// How often: once per name a strategy asks the door for that its universe does not hold (at its start, mostly);
    /// never per bar.
    #[cold]
    pub(in crate::runtime) fn outside_id(&self, name: &str) -> Option<SymbolId> {
        let Some(universe) = self.universe.as_deref() else {
            tracing::warn!(
                target: "vike_core::broker",
                symbol = name,
                "the strategy asked for `{name}`, which a broker with no universe does not trade: it has no id"
            );
            return None;
        };
        let (id, said) = universe.outside().door(name);
        if let Some(said) = said {
            tracing::warn!(target: "vike_core::broker", symbol = name, "{said}");
        }
        Some(id)
    }

    /// [`OrderBroker::trading_status`] of an id other than the own: a declared leg's route's, the own route's for
    /// the own symbol's name and an id past the universe. Out of line, so the own id's read stays a field read
    /// where it is asked; by reference, so every arm of the read hands back a place and the answer is copied once (by
    /// value, each arm's answer went through a temporary: +2 instr a read, 2026-12-12).
    ///
    /// How often: once per trading status read naming a symbol other than the own (a declared leg); never on a
    /// single-symbol mount.
    #[inline(never)]
    pub(in crate::runtime) fn leg_status(&self, symbol: SymbolId) -> &vike_model::TradingStatus {
        let own = &self.trading_status.own;
        let Some(symbol) = self.read_key(symbol) else { return own };
        if self.names_own(symbol) {
            return own;
        }
        self.trading_status
            .legs
            .as_deref()
            .and_then(|legs| legs.iter().find(|(s, _)| *s == symbol).map(|(_, status)| status))
            .unwrap_or(own)
    }

    /// [`OrderBroker::data_delay`] of an id other than the own: a declared leg's stream label, the own stream's for the
    /// own symbol's key (and any id on an undeclared mount), `None` past the universe. Out of line, as
    /// [`Self::leg_status`] is: in line, the walk's registers were saved and restored on the own id's read too (26
    /// instr a read, 2026-12-12).
    ///
    /// How often: once per data delay read naming a symbol other than the own; never on a usual run.
    #[inline(never)]
    pub(in crate::runtime) fn leg_delay(
        &self,
        symbol: SymbolId,
    ) -> Option<vike_model::StreamDelay> {
        let symbol = self.read_key(symbol)?;
        if self.names_own(symbol) {
            return self.data_delay;
        }
        self.leg_values
            .as_deref()?
            .iter()
            .find(|(s, ..)| *s == symbol)
            .and_then(|(.., delay)| *delay)
    }

    /// How often: once per sizing verb on a symbol quoted in a currency with no rate yet (said once per process); never
    /// on a usual run.
    #[cold]
    pub(in crate::runtime) fn refuse_unrated(verb: &str) {
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::error!(
                target: "vike_core::broker",
                verb,
                "REFUSED: the mounted symbol is quoted in a currency this engine holds no rate for \
                 yet, so a value or a percent of equity has no size; size it in units with \
                 order_target (said once per process)"
            );
        }
    }
}

/// Drop every row of a buffer that still holds some ([`BrokerBuffer::clear`]): a hook's rows no drain took.
///
/// How often: once per buffer a park finds holding rows no drain took; never on a usual run.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn drop_rows<T>(rows: &mut Vec<T>) {
    rows.clear();
}
