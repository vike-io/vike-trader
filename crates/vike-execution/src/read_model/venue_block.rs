//! The `impl` blocks of one venue's block of the published snapshot ([`VenueBlock`]); the struct
//! itself stays in the parent so this file adds no codegen unit (`crates/vike-execution/CLAUDE.md`'s "Layout").

use vike_model::TradingState;

use crate::BalanceMode;

#[cfg(doc)]
use super::{CoreSnapshot, QuoteRateView};
use super::{Interned, SymbolList, VenueBlock};

/// A FLAT, unnamed block: every scalar zero, no positions, and the two enums set to the same
/// values [`CoreSnapshot::empty`] publishes before the first real build (`BalanceMode::Delta`,
/// `TradingState::Active`). Exists so a consumer TEST can name only the two or three fields it is
/// about — `VenueBlock { venue: Venue::Bybit, realized_pnl: -450.0, ..Default::default() }` —
/// instead of restating eighteen; `vike-alerting` in particular cannot spell `BalanceMode` at all
/// (it has no `vike-execution` edge), so without this it could not build one.
///
/// ⚠ NOT a valid published block: `venue` is `vike_model::Venue::User`, the book with no venue behind
/// it, which no account's engine is. Never construct a snapshot for a consumer to render from this —
/// `vike_core::snapshot::build` is the only producer.
///
/// ⚠ [`VenueBlock::route_key`] is therefore that venue's default account: the typed key's nearest word
/// to "no account", and no account's engine carries it. [`VenueBlock::account`] is `None`, the
/// absent/default shape a single-account process publishes.
///
/// ⚠ [`VenueBlock::symbol`] is EMPTY and [`VenueBlock::tier`] is `None` for the same reason: a block
/// that names no engine names nothing that engine trades and nothing that stands behind it. A reader
/// treats both as "not said" — [`VenueBlock::trades`] answers `false` for every symbol.
impl Default for VenueBlock {
    fn default() -> Self {
        VenueBlock {
            venue: vike_model::Venue::User,
            account: None,
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(
                vike_model::Venue::User,
            ),
            stand_in: false,
            symbol: String::new(),
            extra_symbols: SymbolList::default(),
            tier: None,
            balance: 0.0,
            realized_pnl: 0.0,
            commissions_paid: 0.0,
            funding_paid: 0.0,
            balance_mode: BalanceMode::Delta,
            equity: 0.0,
            unrealized: 0.0,
            missing_prices: 0,
            margin_used: 0.0,
            free_buying_power: 0.0,
            margin_ratio: 0.0,
            commission_schedule: None,
            trading_state: TradingState::Active,
            trading_status: None,
            contract_values: std::sync::Arc::new(indexmap::IndexMap::new()),
            contract_value_default: vike_model::ContractValue::default(),
            admits_symbols: false,
            quote_rates: Vec::new(),
            quote_rates_in: Interned::default(),
            ledger_currency: Interned::default(),
            currency_assumed: false,
            colliding_fills_refused: 0,
            commissions_unconverted: 0,
            commissions_at_stale_rate: 0,
            account_code: None,
            order_client_id_shape: None,
            positions: Vec::new(),
        }
    }
}

impl VenueBlock {
    /// **The state the node says this account trades at**: its folded status's ([`Self::trading_status`],
    /// decision 0305: the HALT file, a link down, orders held, a reconcile pass owed), or the engine's own
    /// ([`Self::trading_state`]) from a node that publishes none. A client gates and words on it; the
    /// engine's `RiskGate` keeps judging by its own state.
    #[must_use]
    pub fn folded_state(&self) -> TradingState {
        self.trading_status.map_or(self.trading_state, |s| s.state())
    }

    /// Whether any conversion rate behind this block's valuations is stale (see
    /// [`QuoteRateView::stale`]). `false` when the table is empty.
    pub fn quote_rates_stale(&self) -> bool {
        self.quote_rates.iter().any(|r| r.stale)
    }

    /// What one unit of `symbol`'s quantity is worth on this venue — the exact
    /// `Account::contract_value_of` authority, resolvable for ANY symbol (position or not), falling
    /// back to `contract_value_default` for one absent from the grid.
    pub fn contract_value_of(&self, symbol: &str) -> vike_model::ContractValue {
        self.contract_values.get(symbol).copied().unwrap_or(self.contract_value_default)
    }

    /// Whether this block's engine trades `symbol`: the engine's own
    /// `crate::Engine::accepts_symbol_key`, answered from what the block carries.
    ///
    /// ⚠ **`false` does NOT always mean "this account does not trade it".** A block that names no
    /// symbol ([`VenueBlock::symbol`] empty: a node that did not say, or a default block) answers
    /// `false` for EVERY `symbol`, while an empty `VenueBlock::symbol` means "not said" and never
    /// "trades nothing" — this method cannot tell the two apart. So every reader checks
    /// `block.symbol.is_empty()` FIRST and decides what "not said" allows; only a block that did say
    /// a symbol gives `false` its literal meaning. An empty `symbol` argument is `false` too.
    pub fn trades(&self, symbol: &str) -> bool {
        !symbol.is_empty()
            && (self.symbol == symbol || self.extra_symbols.iter().any(|s| s == symbol))
    }
}
