//! HOT: [`LiveBrokerState`]'s backtest path: the setters a lane writes before its strategy call, the buffers' one read
//! (`buffers_anything`) and the read rules every verb and read shares (the key a symbol id names, what a declared mount
//! carries, the sizing answer). The types, the buffers' one door, a lane's whole lend (`lend_reads`) and the quote
//! rate's setter: `crates/vike-core/src/runtime/broker/state.rs`; the rest:
//! `crates/vike-core/src/runtime/cold/broker_state.rs`.

use vike_model::SymbolId;

use super::*;

impl LiveBrokerState {
    /// The signed position in the mounted symbol and its average entry price (`0.0` flat), as a lane read them.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    ///
    /// How often: once per lane that writes the position before its strategy call (a fill, a lent hook; a debug build's
    /// step), in a backtest and live.
    #[inline(always)]
    pub fn set_position(&mut self, position: f64, average_price: f64) {
        (self.position, self.average_price) = (position, average_price);
    }

    /// What one unit of the mounted symbol is worth in its quote currency (`Account::base_value_of`).
    ///
    /// How often: once per lane that writes the contract value before its strategy call (a fill, a lent hook; a debug
    /// build's step), in a backtest and live.
    pub fn set_contract_value(&mut self, contract_value: vike_model::ContractValue) {
        self.contract_value = contract_value;
    }

    /// [`Self::set_grid`]'s four as held, `[lot_size, tick_size, min_qty, min_notional]`.
    ///
    /// How often: once per grid read a strategy asks (`LiveBroker::limits_now`), in a backtest and live.
    pub(crate) fn grid(&self) -> [f64; 4] {
        [self.lot_size, self.tick_size, self.min_qty, self.min_notional]
    }

    /// What the mount's leverage ceiling ([`OrderBroker::leverage_ceiling`]) is worked out from: its budget's
    /// `max_leverage` as stated (judged by `vike_risk::mount_leverage_cap` at the read) and its account
    /// engine's initial margin requirement (`vike_model::LeverageCeiling::margined_at` at the read).
    ///
    /// `inline(always)`: a write of the step broker's lend, once a step; F0 2026-12-08, unmarked with `lend_reads`:
    /// folio 10 full +7.4/step, folio 100 full +79.6/step.
    ///
    /// How often: once per broker a lane writes its leverage row into before the call, in a backtest and live.
    #[inline(always)]
    pub fn set_leverage_inputs(
        &mut self,
        max_leverage: Option<f64>,
        initial_margin_requirement: Option<f64>,
    ) {
        (self.max_leverage, self.initial_margin_requirement) =
            (max_leverage, initial_margin_requirement);
    }

    /// Whether a hook buffered any write the drain acts on (an order verb, a forecast): a hook that buffered
    /// none changes nothing a publish shows (`CoreThread::drive_strategy_trading_status`). The [`Self::buffered`]
    /// field, one read: every reader (the drain's quiet answer, a step's, a tick's, a delivery's, a status tell's, a
    /// park's) asks here, and a debug build checks here that no buffer holds a row the field does not say. After the
    /// drain the field may stand over empty buffers (it took their rows); that costs a park's clear, never an order.
    ///
    /// How often: once per strategy call a step, a tick, a delivery or a status tell drains or parks (every bar of a
    /// usual run), in a backtest and live.
    pub(crate) fn buffers_anything(&self) -> bool {
        debug_assert!(
            self.buffered || self.buffers_empty(),
            "a buffer holds a row its broker's field does not say: it was written past `LiveBrokerState::buffer`"
        );
        self.buffered
    }

    /// The core's key for the symbol an order verb names by its id, the key its name always made: [`SymbolId::OWN`] is
    /// `None` (the mount's own); a declared leg its universe handle ([`MountUniverse::keys`], its name
    /// interned once); an id past the universe the key of its words ([`Self::untraded_key`]: an outside name's exact
    /// text, the key that text always made), which no leg of the mount carries, so the drain refuses it in words
    /// naming it (`resolve_intent_key`), never the mount's own.
    ///
    /// How often: once per order a placing verb buffers (every order of a usual run), in a backtest and live.
    #[inline]
    pub(in crate::runtime) fn key_of(&self, symbol: SymbolId) -> Option<vike_marketdata::Symbol> {
        if symbol == SymbolId::OWN {
            return None;
        }
        let key = self.universe.as_deref().and_then(|u| u.keys.get(symbol.index()));
        Some(key.copied().unwrap_or_else(|| self.untraded_key(symbol)))
    }

    /// The key the read tables ([`Self::bar_views`], `positions`, `prices`, [`Self::leg_values`], the legs'
    /// statuses) key a read of `symbol` by, a handle compare: [`SymbolId::OWN`] the
    /// mount's own (decision 0277's rule 1: on a DECLARED mount [`Self::bar_views`]' first row, which
    /// `CoreThread::declared_views` writes first, whichever series dispatched; on every other mount the empty symbol,
    /// which the scalars answer), a declared leg its handle ([`MountUniverse::keys`], interned where it was declared,
    /// the key its row was written under); `None` past the universe, a symbol the mount does not trade, which every
    /// read answers as not traded.
    ///
    /// How often: once per read naming a symbol other than a plain mount's own, in a backtest and live.
    #[inline]
    pub(in crate::runtime) fn read_key(&self, symbol: SymbolId) -> Option<vike_marketdata::Symbol> {
        if symbol == SymbolId::OWN {
            return Some(
                self.bar_views
                    .first()
                    .map_or_else(vike_marketdata::Symbol::default, |(own, _)| *own),
            );
        }
        self.universe.as_deref().and_then(|u| u.keys.get(symbol.index())).copied()
    }

    /// Whether a read of `symbol` is the own symbol of a mount that declared no leg: the scalars answer it, the
    /// answer the tables' walk gives it, without the walk (a strategy asks every bar).
    ///
    /// How often: once per position, price, bars, average or contract value read a strategy asks (every bar of a usual
    /// run), in a backtest and live.
    #[inline]
    pub(super) fn own_plain(&self, symbol: SymbolId) -> bool {
        symbol == SymbolId::OWN && self.bar_views.is_empty()
    }

    /// Whether a read keyed `symbol` ([`Self::read_key`]) asks about the mount's OWN stream (its delay label and the
    /// gate's grid, which the ctx carries for the mount's own symbol alone): any symbol on an undeclared mount, the
    /// own symbol's key on a declared one (what [`SymbolId::OWN`] reads there).
    ///
    /// How often: once per status, delay or grid read naming a symbol other than the own, in a backtest and live.
    pub(in crate::runtime) fn names_own(&self, symbol: vike_marketdata::Symbol) -> bool {
        self.bar_views.first().is_none_or(|(own, _)| *own == symbol)
    }

    /// A per-symbol read, or `None` for "this table cannot answer" — which [`OrderBroker::position`] /
    /// [`OrderBroker::price`] then resolve through [`LiveBrokerState::carries`], NOT by falling back blindly.
    /// Empty table (every single-symbol mount) never answers.
    ///
    /// ⚠ A miss is one of exactly THREE things, and they do not get the same answer. (1) The
    /// DISPATCHING symbol on the fill lane, which `CoreThread::declared_views` deliberately leaves
    /// out so the scalar — the mount's row after this fill — stays the answer. (2) A declared leg whose
    /// PRICE the resolver could not produce (the position row still landed; see
    /// `CoreThread::push_view`). (3) A symbol this mount never declared, which gets the EMPTY answer
    /// rather than the dispatching series' number.
    ///
    /// How often: once per leg position or price a declared mount reads off its tables, in a backtest and live.
    pub(super) fn declared_read(
        &self,
        table: &[(vike_marketdata::Symbol, f64)],
        symbol: vike_marketdata::Symbol,
    ) -> Option<f64> {
        table.iter().find(|(s, _)| *s == symbol).map(|(_, v)| *v)
    }

    /// **Is `symbol` an instrument this broker can answer about at all?**
    ///
    /// This is the one predicate that separates "the mount carries it, the tables just did not have
    /// a row this dispatch" from "the mount does not carry it", and it reads [`Self::bar_views`]
    /// because that table alone is COMPLETE for the declared set (`positions` drops the fill lane's
    /// dispatching symbol; `prices` drops anything the resolver could not price).
    ///
    /// Two shapes answer TRUE without a lookup, and both are load-bearing:
    ///
    /// - an EMPTY table ⇒ a single-symbol mount, where [`OrderBroker::bars`]' own contract licenses
    ///   ignoring the argument, `resolve_intent_key` likewise routes every intent to the mount's
    ///   own symbol, and shipped strategies pass the mount's symbol meaning "mine". Answering
    ///   "not carried" there would break every strategy running today to fix a mount shape that does
    ///   not exist yet.
    /// - the OWN id ⇒ "my mount": [`Self::read_key`] gives it the table's first row.
    ///
    /// How often: once per read of a symbol a declared mount's tables did not answer, in a backtest and live.
    pub(super) fn carries(&self, symbol: vike_marketdata::Symbol) -> bool {
        self.bar_views.is_empty() || self.bar_views.iter().any(|(s, _)| *s == symbol)
    }

    /// A sizing answer of the one law (`vike_model::ContractValue::unit_value`, decision 0170 item 9 as
    /// amended 2026-11-08), passed through; `None` (the symbol is quoted in a currency the engine holds
    /// no rate for) is said ONCE per process at `error!`, and the verb then sizes nothing, never at par.
    ///
    /// How often: once per value-, percent- or holdings-sized verb a strategy calls, in a backtest and live.
    pub(super) fn said<T>(answer: Option<T>, verb: &str) -> Option<T> {
        if answer.is_none() {
            Self::refuse_unrated(verb);
        }
        answer
    }
}
