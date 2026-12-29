//! The `impl` blocks of the published snapshot ([`CoreSnapshot`]) and its health counters ([`CoreCounters`]); the
//! structs stay in the parent so this file adds no codegen unit (`crates/vike-execution/CLAUDE.md`'s "Layout").

use vike_model::TradingState;
use vike_model::events::PositionSide;

use crate::BalanceMode;

use super::{
    COUNTER_NAMES, CoreCounters, CoreSnapshot, OrderView, Portfolio, PositionView, ReconcileBlock,
};

impl CoreCounters {
    /// `(name, value)` per counter, in [`COUNTER_NAMES`] order.
    #[must_use]
    pub fn named(&self) -> [(&'static str, u64); 9] {
        let CoreCounters {
            market_updates_dropped_conflated,
            commands_rejected_queue_full,
            events_dropped_order_already_closed,
            closing_events_dropped_order_still_live,
            events_dropped_order_unknown,
            events_dropped_number_not_finite,
            restored_orders_adopted,
            restored_orders_gone,
            restored_orders_filled_while_down,
        } = *self;
        let values = [
            market_updates_dropped_conflated,
            commands_rejected_queue_full,
            events_dropped_order_already_closed,
            closing_events_dropped_order_still_live,
            events_dropped_order_unknown,
            events_dropped_number_not_finite,
            restored_orders_adopted,
            restored_orders_gone,
            restored_orders_filled_while_down,
        ];
        std::array::from_fn(|i| (COUNTER_NAMES[i], values[i]))
    }
}

impl CoreSnapshot {
    /// Placeholder published before the first real build (GUI renders "connecting"). Its venue and symbol are named
    /// as text and read once here (a word that is no venue, a placeholder's `"observing"`, says none), and it carries
    /// `order_sessions`, the table its keyed rows are of (the publisher's; a test's `table()`).
    pub fn empty(
        venue: &str,
        symbol: &str,
        order_sessions: std::sync::Arc<dyn vike_model::orders::client_id::OrderSessionsRender>,
    ) -> Self {
        CoreSnapshot {
            sequence: 0,
            venue: vike_model::Venue::from_word(venue),
            symbol: symbol.into(),
            order_sessions,
            trading_state: TradingState::Active,
            balance: 0.0,
            balance_mode: BalanceMode::Delta,
            portfolio: Portfolio::default(),
            positions: Vec::new(),
            marks: Vec::new(),
            orders: Vec::new(),
            held_exits: Vec::new(),
            core_held_stops: Vec::new(),
            emulated_orders: Vec::new(),
            bars: indexmap::IndexMap::new(),
            mounts: std::sync::Arc::new([]),
            recent_events: std::sync::Arc::new([]),
            denied_orders: None,
            group_notes: None,
            recent_notes: None,
            fault: None,
            error: None,
            journal_fence_halt: false,
            journal_fence_lifted: None,
            strategies_waiting: Vec::new(),
            orders_reduced: 0,
            counters: CoreCounters::default(),
            reconcile: ReconcileBlock::default(),
            reconcile_coin_deltas: indexmap::IndexMap::new(),
            // ⚠ `0` = NO FOLD YET, and it must stay distinguishable from every real answer:
            // `CoreSnapshot::empty` is the window before a node's first fold, which
            // `docs/decisions/0041-an-unmountable-venue-is-refused-at-the-preview.md` measured as
            // a hole in its own gate ("the mounted set is empty, so the check answers 'no
            // evidence'"). A consumer must read this as "the node has not said yet", never as an
            // account set that happens to hash to zero — see
            // `vike_core::snapshot::accounts_epoch_of`, which never returns it.
            accounts_epoch: 0,
            not_running: Vec::new(),
        }
    }
}

/// Query surface — pure O(n) accessors over the published `Vec`s (no indexed Cache). This is the
/// READ half of the control boundary (`vike_core::control`); a CLI/MCP translates into these.
impl CoreSnapshot {
    /// What one unit of `(venue, symbol)`'s quantity is worth — the GUI-side twin of
    /// `crate::Account::contract_value_of`, which lives inside the core's per-venue engines and
    /// is otherwise unreachable from a lossy snapshot reader.
    ///
    /// Resolves for a symbol the account holds NO position in (that is the point — the deribit
    /// options confirm-ticket must price a contract it has never traded), because the whole
    /// per-venue grid is published, not just the held rows.
    ///
    /// **An UNKNOWN venue reads the default (`Linear`, 1.0)**, matching the unit-free arithmetic every
    /// caller used before the value existed. That is the permissive answer, so a caller gating on
    /// notional (e.g. the order-entry `max_notional_per_order` policy cap) must not treat it as proof
    /// the instrument is plain — it means "this snapshot knows of no value for that venue". A word that is no
    /// venue (the exact `vike_model::Venue::from_word`) is such a venue.
    pub fn contract_value_of(&self, venue: &str, symbol: &str) -> vike_model::ContractValue {
        vike_model::Venue::from_word(venue)
            .and_then(|venue| self.portfolio.venue(venue))
            .map_or(vike_model::ContractValue::default(), |v| v.contract_value_of(symbol))
    }

    /// All orders for a symbol, registry insertion order (any status).
    pub fn orders_for<'a>(&'a self, symbol: &'a str) -> impl Iterator<Item = &'a OrderView> + 'a {
        self.orders.iter().map(|o| &**o).filter(move |o| o.symbol == symbol)
    }

    /// One order by order-client-id (any status), found by its text as [`Self::order_sessions`] renders it: the
    /// text is never parsed, so the read adds nothing to the table. What a test or a smoke reads an order it
    /// named by; it renders every order it passes, so a hot path keys its order instead.
    pub fn order(&self, order_client_id: &str) -> Option<&OrderView> {
        self.orders.iter().map(|o| &**o).find(|o| self.is_named(o, order_client_id))
    }

    /// One order by order-client-id, only while NON-TERMINAL (found as [`Self::order`] finds it).
    pub fn open_order(&self, order_client_id: &str) -> Option<&OrderView> {
        self.orders
            .iter()
            .map(|o| &**o)
            .find(|o| !o.status.is_terminal() && self.is_named(o, order_client_id))
    }

    /// Whether `order`'s id renders as `order_client_id` in [`Self::order_sessions`].
    fn is_named(&self, order: &OrderView, order_client_id: &str) -> bool {
        self.order_sessions.render(order.order_client_id).as_str() == order_client_id
    }

    /// Net position for (venue, symbol) — the `BOTH` leg (hedge-mode legs via `positions`).
    pub fn position(&self, venue: &str, symbol: &str) -> Option<&PositionView> {
        self.positions.iter().find(|p| {
            p.venue == venue && p.symbol == symbol && p.position_side == PositionSide::Both
        })
    }

    /// Latest mark for (venue, symbol).
    pub fn last_mark(&self, venue: &str, symbol: &str) -> Option<f64> {
        self.marks.iter().find(|(v, s, _)| v == venue && s == symbol).map(|(_, _, px)| *px)
    }

    /// The latest venue-REPORTED coin delta for `(venue, symbol)` from the reconcile path (Wave
    /// 5d) — `Some` only for a venue that surfaces one (Deribit `get_positions.delta`), `None`
    /// otherwise. The greeks tool passes this straight into
    /// `OptionChainPositionGreeksInput::coin_delta` so a Deribit perp/future hedge leg folds into
    /// net portfolio greeks; see `reconcile_coin_deltas`.
    pub fn coin_delta(&self, key: vike_model::InstrumentKey) -> Option<f64> {
        self.reconcile_coin_deltas.get(&key).copied()
    }

    /// Mode-aware total account equity — the cross-venue `equity_total` (compensated_sum law). FOOTGUN:
    /// this is the cross-venue TOTAL, so in multi-venue mode it can differ from the raw `equity`
    /// field (primary venue only); equal single-venue. Adapters use this accessor.
    #[expect(clippy::misnamed_getters)] // deliberately the cross-venue TOTAL, not the `equity` field
    pub fn equity(&self) -> f64 {
        self.portfolio.equity_total
    }

    /// Which OPEN positions have NO priceable mark (core-ergonomics) — `(venue, symbol)` pairs,
    /// delegating to [`Portfolio::missing_price_instruments`] (see it for the exact definition).
    /// The named counterpart to `portfolio.missing_prices_total`: the count says how many, this
    /// says which. Read-only, off the fold path, like every accessor here.
    pub fn missing_price_instruments(&self) -> Vec<(String, String)> {
        self.portfolio.missing_price_instruments()
    }

    /// Primary-engine trading state (per-venue states via `venues`).
    pub fn trading_state(&self) -> vike_model::TradingState {
        self.trading_state
    }
}
