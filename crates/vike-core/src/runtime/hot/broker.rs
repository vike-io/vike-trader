//! HOT: the `LiveBroker` view's backtest path: a step's and a fill's lend (`stepping`, `filling`) and every on-demand
//! read a strategy asks on them (the position, a declared leg's position and price, the equity, the price, the contract
//! value, the grid, the history). The role's contract, its types and the quote rate's read:
//! `crates/vike-core/src/runtime/broker/mod.rs`; a lent hook's view, the book lend, a sandboxed mount's ids and a
//! delivery's price valued at the ask: `crates/vike-core/src/runtime/cold/broker.rs`.

use crate::runtime::broker::Lent;
use crate::runtime::broker::slot::{self, StepLane, StepReads};

use super::*;

impl<'a> LiveBroker<'a> {
    /// `state` lent to a bar step's, a tick step's or an order event's delivery's strategy call, the engine reads
    /// answered by `step` (a debug build has written
    /// them into `state` too, and asserts every answer equals its field).
    ///
    /// How often: once per bar step, tick step and order event delivered to a slot's strategy (every bar of a usual
    /// run), in a backtest and live.
    pub(crate) fn stepping(state: &'a mut LiveBrokerState, step: StepReads<'a>) -> Self {
        LiveBroker { state, step: Lent::Step(step) }
    }

    /// `state` lent to a fill: every read a field the fill wrote, the history of its series `history` where it lies
    /// (`None`: a mount with no series, which reads the state's own empty one), a declared mount's legs' positions
    /// and prices answered by `legs` when the strategy asks (a debug build wrote the tables too and asserts every
    /// answer), and the hook's price by `priced` ([`slot::StepQuotes::price_asked`]) where the state's is `NAN`.
    ///
    /// How often: once per fill delivered to a mount's strategy (every fill of a usual run), in a backtest and live.
    pub(crate) fn filling(
        state: &'a mut LiveBrokerState,
        history: Option<&'a BarHistory>,
        legs: Option<&'a dyn slot::StepQuotes>,
        priced: &'a dyn slot::StepQuotes,
    ) -> Self {
        LiveBroker { state, step: Lent::Fill(history, legs, priced) }
    }

    /// The step's engine reads, `None` on a lane that writes them (`Lent::Step`'s).
    ///
    /// How often: once per engine read a strategy asks (its position, contract value, quote rate or margin), in a
    /// backtest and live.
    #[inline]
    pub(in crate::runtime) fn step(&self) -> Option<&StepReads<'a>> {
        match &self.step {
            Lent::Step(step) => Some(step),
            Lent::Fields | Lent::Fill(..) => None,
        }
    }

    /// The legs' quotes of a declared mount's hook that answers them at the ask: a [`StepLane::DeclaredBar`] or
    /// [`StepLane::DeclaredTick`] step's, or a declared mount's fill's (`Lent::Fill`); `None` on every other lane.
    ///
    /// How often: once per leg position or price a declared mount's strategy reads, in a backtest and live; never on a
    /// single-symbol mount.
    #[inline]
    fn legs(&self) -> Option<&'a dyn slot::StepQuotes> {
        match self.step {
            Lent::Step(StepReads {
                lane: StepLane::DeclaredBar(legs, _) | StepLane::DeclaredTick(legs, _),
                ..
            })
            | Lent::Fill(_, Some(legs), _) => Some(legs),
            _ => None,
        }
    }

    /// The closed history of the series this hook reads: what `OrderBroker::bars` answers for the mount's own symbol,
    /// and what the sandbox's `FoldView::capture` copies. A step's and a fill's is the series' own, lent by borrow
    /// (`StepReads::history`, [`Self::filling`]) and never written into the state; every other lane's is
    /// [`LiveBrokerState::bars`], which the lane wrote. Read the history here, never as the state's field: on a step
    /// or a fill that field is the broker's own empty one.
    ///
    /// How often: once per `bars` read of the mount's own symbol (most strategies, every bar), in a backtest and live.
    #[inline]
    pub fn history(&self) -> &BarHistory {
        match &self.step {
            Lent::Step(StepReads { history: Some(history), .. })
            | Lent::Fill(Some(history), ..) => history,
            _ => &self.state.bars,
        }
    }

    /// The mount's own share of the series this hook dispatched on and its average entry price (`0.0` flat): what a
    /// single-symbol mount's `OrderBroker::position(SymbolId::OWN)` and `average_price(SymbolId::OWN)` answer, and
    /// on a declared mount the dispatching series' row (its fill lane: the row after this fill). Never the account's
    /// position. On a bar step read off the slot's ledger now (`StepReads::position`).
    ///
    /// How often: once per position read of the own symbol and per sizing verb (most strategies, every bar), in a
    /// backtest and live.
    #[inline]
    pub fn position_now(&self) -> (f64, f64) {
        let Some(step) = self.step() else {
            return (self.state.position, self.state.average_price);
        };
        let read = step.position(self.state.slot);
        debug_assert_eq!(
            (read.0.to_bits(), read.1.to_bits()),
            (self.state.position.to_bits(), self.state.average_price.to_bits()),
            "a bar step's position read on demand is not the one written before it"
        );
        read
    }

    /// A declared mount's position row of `symbol` (`LiveBrokerState::positions`, `declared_read`'s answer): where the
    /// hook lends its legs' quotes ([`Self::legs`]) read off the leg's engine now ([`slot::StepQuotes`]; a debug build
    /// lent the table too and asserts the two equal), on every other lane the table's.
    ///
    /// How often: once per leg position a declared mount's strategy reads, in a backtest and live.
    ///
    /// `inline(never)`: `OrderBroker::position` reads the own symbol of a plain mount first and this row only past it;
    /// inlined there (since the registry became generic over its table, decision 0317's amendment of 2026-12-28) it grew
    /// that read from 93 instructions to 163 and the plain read 4 instructions a call (F0 2026-12-28, callgrind:
    /// `folio-core 100000 10`).
    #[inline(never)]
    pub(super) fn declared_position(&self, symbol: vike_marketdata::Symbol) -> Option<f64> {
        let Some(legs) = self.legs() else {
            return self.state.declared_read(&self.state.positions, symbol);
        };
        let read = legs.position(symbol);
        debug_assert_eq!(
            read.map(f64::to_bits),
            self.state.declared_read(&self.state.positions, symbol).map(f64::to_bits),
            "a declared hook's position of a leg read on demand is not its table's row"
        );
        read
    }

    /// [`Self::declared_position`]'s twin for the price row of `symbol` (`LiveBrokerState::prices`).
    ///
    /// How often: once per leg price a declared mount's strategy reads, in a backtest and live.
    pub(super) fn declared_price(&self, symbol: vike_marketdata::Symbol) -> Option<f64> {
        let Some(legs) = self.legs() else {
            return self.state.declared_read(&self.state.prices, symbol);
        };
        let read = legs.price(symbol);
        debug_assert_eq!(
            read.map(f64::to_bits),
            self.state.declared_read(&self.state.prices, symbol).map(f64::to_bits),
            "a declared hook's price of a leg read on demand is not its table's row"
        );
        read
    }

    /// The strategy equity this hook reads: on a bar step or an order event that values it when the strategy asks
    /// ([`slot::StepQuotes::equity`], kept for the call once valued) that valuation, on every other lane the one the lane
    /// wrote. ⚠ There the state's `equity` field is NOT this hook's: no build writes it before the call.
    ///
    /// How often: once per equity read and per percent-sized verb a strategy calls, in a backtest and live.
    #[inline]
    pub(super) fn equity_now(&self) -> f64 {
        let Lent::Step(StepReads {
            lane:
                StepLane::BarAsked(q)
                | StepLane::DeclaredBar(q, _)
                | StepLane::BarWarm(q)
                | StepLane::TickAsked(q)
                | StepLane::DeclaredTick(q, _),
            ..
        }) = &self.step
        else {
            return self.state.equity;
        };
        q.equity()
    }

    /// The price this hook reads for the series it dispatched on (`OrderBroker::price` of the mount's own symbol, of a
    /// carried symbol with no row, and the sizing verbs'): the state's `price` field its lane wrote, or, where that
    /// field is `NAN` (an order event's and a fill's delivery, which value their price at the ask), the lane's
    /// valuation ([`Self::price_asked`]). ⚠ On a delivery the field is NOT this hook's price: read it here.
    ///
    /// How often: once per price the strategy reads and per sizing verb, on every lane.
    #[inline]
    pub(super) fn price_now(&self) -> f64 {
        let price = self.state.price;
        if price.is_nan() { self.price_asked() } else { price }
    }

    /// What one unit of the step's symbol is worth in its quote currency.
    ///
    /// How often: once per sizing verb, in a backtest and live.
    #[inline]
    pub(super) fn value_now(&self) -> vike_model::ContractValue {
        let Some(step) = self.step() else { return self.state.contract_value };
        let read = step.account.base_value_of_key(step.symbol);
        debug_assert_eq!(
            read, self.state.contract_value,
            "a bar step's contract value read on demand is not the one written before it"
        );
        read
    }

    /// What one unit of the step's symbol is worth in the ACCOUNT's currency, the value its account books it by
    /// (decision 0183): [`Self::value_now`] at [`Self::quote_rate_now`] (`vike_model::ContractValue::in_account`), which
    /// a step reads where the account keeps it (`Account::contract_value_of_key`, one lookup). A symbol quoted in the
    /// account's own currency answers its unit bit for bit, and so does one whose rate the engine does not hold (the
    /// account's own row for it; the gate denies its opening `quote-rate-stale`). What `OrderBroker::contract_value`
    /// answers: a strategy that works a size out from money (`vike_model::TradeSize::units`) takes no rate of its own.
    ///
    /// How often: once per contract value a strategy reads of the own symbol (an entry sized from money, a sandboxed
    /// hook's view), in a backtest and live.
    #[inline]
    pub(super) fn value_in_account_now(&self) -> vike_model::ContractValue {
        let Some(step) = self.step() else {
            let unit = self.state.contract_value;
            return unit.in_account(self.quote_rate_now()).unwrap_or(unit);
        };
        step.account.contract_value_of_key(step.symbol)
    }

    /// `[lot_size, tick_size, min_qty, min_notional]` of the mount's own symbol, each `0.0` unset: the grid its own
    /// engine's gate rounds that symbol's orders on (`slot::grid_limits`), as the slot's broker keeps it
    /// (`CoreThread::refresh_mount_trading`) or a hook is lent it, read only when the strategy asks.
    ///
    /// How often: once per `set_holdings` and per grid read of the own symbol, in a backtest and live.
    #[inline]
    pub(in crate::runtime) fn limits_now(&self) -> [f64; 4] {
        self.state.grid()
    }

    /// A debug build's check of a bar step, before its strategy call: every on-demand read equals the field the step
    /// also wrote.
    ///
    /// How often: once per bar step, tick step and order event delivered to a slot's strategy, in a debug build only.
    #[cfg(debug_assertions)]
    pub(crate) fn debug_check_step_reads(&self) {
        self.position_now();
        self.value_now();
        self.quote_rate_now();
        self.limits_now();
    }
}
