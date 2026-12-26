//! **The TICK ROWS**: one row per `(venue, symbol)` a market tick named (a quote, a trade, a book), so the tick lane
//! reads by number what it used to compare as text on every message: which engine takes the pair (the venue's
//! sole-account engine, when it takes the symbol), where that engine's board cell sits (the one store of the tick's
//! price and the account mark's last price, decision 0309 as amended), and which mounts hear the pair. The bar lane's
//! twin is a series' moment plan and its kept cell (`runtime/series.rs`'s `SeriesRoute` and `SeriesMarkSlots`).
//!
//! The role is three files: this page (its contract and the types the core's state holds),
//! `crates/vike-core/src/runtime/hot/tick_rows.rs` (`tick_row` and `write_tick_price`, what every tick pays) and
//! `crates/vike-core/src/runtime/cold/tick_rows.rs` (a row's filing and resolve, the tick lane, the priced pairs'
//! derivation, the book hearing).
//!
//! - **The row is found at the number its tick carries** ([`CoreThread::tick_row`]): a live tick comes stamped with its
//!   pair's number on the core's tick lane (`vike_execution::TickLaneNo`, which its producer asked once of the lane's
//!   registry, `vike_execution::TickLanes`), and a row is filed AT that number, so the tick reads the row there after
//!   comparing its names with the row's: no hash per tick, however its symbols interleave. A history stepper's tick
//!   door, which carries no number, asks the last row hit instead (a one-symbol run asks nothing else). Any other tick
//!   (no number, or a stale one: another lane's) takes the out-of-line path: the last row hit, then a map keyed by the
//!   venue's number and the symbol's handle, hashed by `vike_marketdata::WordHash`; a pair's first tick files its row
//!   (cold, [`CoreThread::file_tick_row`]). Rows are only appended, in the lane registry's order once the core has one
//!   (`CoreCold::tick_lanes`, made with the rows already filed): a number decides how fast a tick finds its row, never
//!   which.
//! - **What only a cold writer moves is a PLAN row** (`runtime/plans.rs`, decision 0308): the account, the audience,
//!   each hearer's bar series and the paper engines a quote is the clock of are resolved at the row's first tick after
//!   [`CoreHot::plan_gen`](super::CoreHot::plan_gen) moved, and a debug build resolves them afresh at every read and asserts they are the kept
//!   ones. The account's inputs are a series route's (an account's start or stop, an engine's symbol set); the audience
//!   is the tick table's row (`CoreThread::tick_audience_of`), and `CoreThread::rebuild_tick_audience`, its one
//!   builder, drops every row's plan ([`CoreThread::drop_tick_row_plans`]): nothing but the tick rows reads that table,
//!   so a rebuild moves no other plan. A hearer's series ([`TickRow::series`]) is the pair's at the hearer's interval,
//!   so a tick step lends its history by number with no map lookup; filing a series drops every row's plan the same
//!   way (`CoreThread::file_series`, once per series).
//! - **The cell is a layout hint**, kept with the stamp it was found at (the board's generation) and dropped with the
//!   account: `PriceBoard::set_quote_slot` writes there with no key compared while the stamp stands, else finds the key
//!   by handle. The same write; only how the cell is found moved.
//! - **A pair whose price moves no published figure leaves the core clean** ([`TickRow::priced`], [`PricedPairs`]): a
//!   price changes only what values a position, and the publish reads it in five places: an engine's position rows
//!   (flat ones too: a closed row's mark source and the sign of its zero move with the price), a coin ledger's coin
//!   (`Engine::coin_rate`), an armed margin lane's live orders (`Engine::live_order_margin`), a mount's ledger rows
//!   (`CoreThread::mount_valuation`) and an armed book's trailing trigger, which the tick lanes ratchet. A pair none of
//!   them names is written as before and marks nothing, so the core publishes nothing for it (the published `marks`,
//!   which no reader asks, are the one list it would have moved); one they name marks the core's prices moved
//!   (`CoreHot::prices_moved`), which the run loop publishes on its cadence, not per idle moment. A conversion rate
//!   never comes from a tick: it rides an admission, a command that marks the core itself (decision 0183, item 5).
//!
//! Nothing here is journaled or published, and a replay core builds its own rows as it folds.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;

use vike_execution::{Engine, ExecutionClient};
use vike_marketdata::{Symbol, WordHash};
use vike_model::{InstrumentKey, Venue};

/// One `(venue, symbol)`'s tick row (the module doc).
#[derive(Debug)]
pub(crate) struct TickRow {
    pub(crate) venue: Venue,
    pub(crate) symbol: Symbol,
    /// The plan generation `account` and `audience` were resolved at (`0`: never).
    pub(crate) plan: u64,
    /// The venue's sole-account engine when it takes the symbol: the engine whose board a tick writes and whose account
    /// mark it moves (the `Ingest::Quote` arm's `engine_index_for_route_key` and `Engine::accepts_symbol_key`).
    /// The default account only, never `CoreThread::account_of`'s fallback: decision 0208 verdict 1.
    pub(crate) account: Option<usize>,
    /// The account's board cell, with the board generation it was found at (`PriceBoard::set_quote_slot`).
    pub(crate) cell: Option<(u64, usize)>,
    /// The mount slots that hear the pair's ticks, in mount order: the tick table's row as it was at `plan`.
    pub(crate) audience: Box<[usize]>,
    /// Beside [`Self::audience`], one entry a hearer: the id of the pair's bar series at that hearer's interval
    /// (`CoreThread::series_of`, `u32::MAX` for none), what its tick step lends as the history `on_bar` would see. As
    /// of `plan` and of the series filed then: filing a series drops every row's plan (`CoreThread::file_series`).
    pub(crate) series: Box<[u32]>,
    /// The engines whose paper book a quote of the pair is the clock of (`CoreThread::quote_paper_books`), in engine
    /// order: every running engine of the venue STATED paper that takes the symbol, as they were at `plan`.
    pub(crate) paper: Box<[usize]>,
    /// Whether the pair's price moves a published figure ([`PricedPairs`]): a tick marks the core's prices moved only
    /// then. `true` while the pairs are not derived (a fresh core, a fault), never stale towards `false` while the core
    /// is clean (each input that can set it moves [`PricedPairs`]' stamp and marks the core dirty, and the publish
    /// derives the pairs again first).
    pub(crate) priced: bool,
}

/// [`CoreCold::tick_row_index`]: a row's number by the venue's number and the symbol's handle.
pub(crate) type TickRowIndex = HashMap<(usize, Symbol), usize, BuildHasherDefault<WordHash>>;

/// **The pairs whose price moves a published figure** (the module doc's last item), derived at a publish when what it
/// read moved since ([`CoreThread::refresh_priced`]), and what it read. Every input it reads is written only by
/// something that marks the core dirty (a fill, an order event with the margin lane armed, a restore, a mount or an
/// arm), so while the core is clean the pairs are current: a tick of a pair outside them has nothing to publish.
#[derive(Debug, Default)]
pub(crate) struct PricedPairs {
    /// Whether `keys` and every row's bit were derived from the inputs below; `false` prices every pair.
    pub(super) valid: bool,
    pub(super) keys: HashSet<InstrumentKey, BuildHasherDefault<WordHash>>,
    /// Per engine, primary first, what the derivation read of it.
    pub(super) engines: Vec<PricedEngine>,
    /// The armed books, each its key and whether it held an arm.
    pub(super) arms: Vec<(InstrumentKey, bool)>,
    /// `CoreCold::mount_epoch` at the derivation (a mount or an unmount moves the ledgers' list).
    pub(super) mount_epoch: u64,
}

/// What [`PricedPairs`] read of one engine: its position rows (only ever appended, but by a restore, which counts a
/// valuation write), its valuation writes (every fill, funding, balance, restore and coin book:
/// `Account::valuation_writes`), and its registry's writes while its margin lane is armed (a live order's price is
/// in its published free buying power only then).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PricedEngine {
    positions: usize,
    writes: u64,
    orders: Option<(u64, u64)>,
}

impl PricedEngine {
    pub(super) fn of<C: ExecutionClient>(e: &Engine<C>) -> Self {
        PricedEngine {
            positions: e.account.positions.len(),
            writes: e.account.valuation_writes(),
            orders: crate::snapshot::margin_on(e).then(|| e.registry.writes()),
        }
    }
}
