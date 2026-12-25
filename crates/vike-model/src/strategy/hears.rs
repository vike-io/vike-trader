//! **What a strategy's hooks hear, stated once** ([`StrategyHears`], `crate::Strategy::hears`): one bit per kind
//! of call an engine makes per market message or per order, so an engine builds no call for a kind a strategy does
//! not hear (decision 0313's order-event declaration, widened to every per-message hook). The default is
//! [`StrategyHears::ALL`]: a strategy that states nothing hears everything, as before. A strategy states less with
//! [`StrategyHears::without`] and is then handed nothing of what it left out.
//!
//! The bits are a `u32` that crosses the strategy-file boundary by value (`ABI_VERSION` 23). A bit no version names
//! yet is SET in [`StrategyHears::ALL`], so a kind a later engine adds is heard by every strategy that did not leave it
//! out by name: an older declaration never silences a newer hook.
//!
//! [`crate::Strategy::hears_bar_steps`] stays its own declaration (its default is "no"), and
//! [`crate::Strategy::hears_order_events`] still decides order events whole: `false` there hears none, whatever
//! [`StrategyHears::ORDER_UPDATES`] and [`StrategyHears::ORDER_ENDS`] say.

/// What a strategy hears (the module doc). A set of bits; [`Self::ALL`] by default.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct StrategyHears(u32);

impl StrategyHears {
    /// `on_tick_quote`: a quote of the mount's symbol or a declared leg's.
    pub const QUOTES: Self = Self(1 << 0);
    /// `on_tick_trade`: a print of the mount's symbol or a declared leg's.
    pub const TRADES: Self = Self(1 << 1);
    /// `on_l2_book`: a book of the mount's symbol or a declared leg's.
    pub const BOOKS: Self = Self(1 << 2);
    /// `on_tick_mark`: the underlying's mark.
    pub const MARKS: Self = Self(1 << 3);
    /// `on_tick_quote_reference`: a quote of a declared leg on another venue.
    pub const REFERENCE_QUOTES: Self = Self(1 << 4);
    /// `on_flow_toxicity`: the order flow's toxicity of the mount's pair.
    pub const FLOW: Self = Self(1 << 5);
    /// `on_fill`: a fill of an order the mount placed. Its ledger and closed trades book it either way.
    pub const FILLS: Self = Self(1 << 6);
    /// `on_order_event` for an order's non-terminal transition (`crate::OrderEventKind::Accepted`, a refused modify).
    pub const ORDER_UPDATES: Self = Self(1 << 7);
    /// `on_order_event` for an order's end (`crate::OrderEventKind::is_terminal`: filled, canceled, refused, expired)
    /// AND for a modify our gate refused (`crate::OrderEventKind::ModifyDenied`, heard under [`Self::ORDER_UPDATES`]
    /// too): a refused modify can mean the order already ended (`NoSuchOrder`), so a strategy keeping a book of its
    /// orders hears that end with the ends (`crate::OrderEventKind::is_heard_with_ends`). The simulator hands a refused
    /// modify under the updates alone, which is harmless: a backtest never restores a book.
    pub const ORDER_ENDS: Self = Self(1 << 8);
    /// The three a market's tick table steps a mount for: quotes, trades and books.
    pub const TICKS: Self = Self(Self::QUOTES.0 | Self::TRADES.0 | Self::BOOKS.0);
    /// Every kind, those a later version adds included: the default.
    pub const ALL: Self = Self(u32::MAX);

    /// This set less every kind in `kinds`.
    #[must_use]
    pub const fn without(self, kinds: Self) -> Self {
        Self(self.0 & !kinds.0)
    }

    /// This set and every kind in `kinds`.
    #[must_use]
    pub const fn with(self, kinds: Self) -> Self {
        Self(self.0 | kinds.0)
    }

    /// Whether it hears ANY kind in `kinds`.
    pub const fn any(self, kinds: Self) -> bool {
        self.0 & kinds.0 != 0
    }

    /// The bits, as they cross the strategy-file boundary.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The set the bits `bits` name (every bit kept, those no kind names yet included).
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }
}

impl Default for StrategyHears {
    fn default() -> Self {
        Self::ALL
    }
}

impl std::fmt::Debug for StrategyHears {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StrategyHears({:#x})", self.0)
    }
}

#[cfg(test)]
#[path = "hears_tests.rs"]
mod tests;
