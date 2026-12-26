//! **The one price grid of a symbol, lent** (G4, owner 2026-12-18): a [`GridCell`] holds the grid the venue's row
//! states for ONE symbol, and every exec copy of that grid in the gatewayhub BORROWS the cell instead of reading the
//! venue for its own. Before, the door's copy was re-read every ten minutes and an exec client's lived until a restart,
//! so a venue that made a grid finer had the gate round on the new grid and the wire truncate on the old one.
//!
//! * **One copy.** The lender is the gatewayhub's table (`vike-gatewayhub`'s `trade::adapters::grid_cells`), filling a
//!   cell from the datahub's kept row of the symbol (decision 0337), the row the door answers the symbol's grid from, so
//!   the gate and the wire round on the same grid. A bridge is handed the lender at its start ([`crate::venue_adapter::AdapterRequest::grids`]).
//! * **A recorded change reaches every borrower.** The lender's grid detector reads the venue again and, once the
//!   datahub has recorded a change (decision 0337), [`GridCell::store`]s the new grid: its generation moves, and the
//!   next order of each borrower signs on it. Nothing in this crate fetches a grid for a cell.
//! * **The exec thread never waits for a store.** A borrower reads [`GridCell::generation`] (one atomic load) and
//!   takes the grid only when it moved; the cell's lock is held for a copy, never across a read of the venue.
//! * **What stays each venue's** is where its grid comes from (the lender's source) and its VIEW of the grid (a
//!   [`GridBorrower`] sets its client's fields from it: binance's COIN-M lot, okx's contracts). A venue's identity
//!   (its contract type, settle coin, asset ids) is not grid and is not in a cell.
//! * **A bridge that keeps no grid of its own** (alpaca, ig, fxcm, dukascopy, ibkr) holds a [`GridBookLent`]: an order
//!   signs on its symbol's lent grid ([`GridBookLent::put_on_grid`], the gate's own law) and a modify's new size,
//!   price and trigger too ([`GridBookLent::modified_on_grid`]); an order with none is refused with nothing sent.
//!
//! The tiered tick (deribit's `tick_size_steps`) and IBKR's price bands (a market rule, the banded scheme) ride in the
//! grid's own `tick_scheme`, so [`GridCell::tick_at`] answers every shape.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use vike_marketdata::Symbol;
use vike_model::{OrderRequest, SymbolProperties};
use vike_utility::mutex::lock;

use crate::refusals::RefusalBridgeCoreOrder;

/// See the module doc. Cloning lends the SAME cell.
#[derive(Clone, Debug)]
pub struct GridCell(Arc<Lent>);

#[derive(Debug)]
struct Lent {
    /// Moves on every [`GridCell::store`] that changed the grid.
    generation: AtomicU64,
    grid: Mutex<SymbolProperties>,
}

impl GridCell {
    /// A cell holding `grid`, at generation 0.
    #[must_use]
    pub fn new(grid: SymbolProperties) -> Self {
        Self(Arc::new(Lent { generation: AtomicU64::new(0), grid: Mutex::new(grid) }))
    }

    /// How many times the grid changed since the cell was lent: a borrower that last saw another number takes
    /// [`Self::grid`] again.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::Acquire)
    }

    /// The grid as of now.
    #[must_use]
    pub fn grid(&self) -> SymbolProperties {
        *lock(&self.0.grid)
    }

    /// The tick at `price`: the grid's own tier there (deribit's tiered options), else its one tick.
    #[must_use]
    pub fn tick_at(&self, price: f64) -> f64 {
        self.grid().effective_tick(price)
    }

    /// **The lender's write**: `grid` replaces the cell's when it differs, and the generation moves. `true` when it
    /// changed. The lock is held for the swap alone.
    pub fn store(&self, grid: SymbolProperties) -> bool {
        let mut held = lock(&self.0.grid);
        if *held == grid {
            return false;
        }
        *held = grid;
        self.0.generation.fetch_add(1, Ordering::Release);
        true
    }
}

/// **How a bridge borrows a symbol's cell**: [`Self::lend`]. Bound to ONE account's venue and network. Cloning shares
/// the lender.
#[derive(Clone)]
pub struct GridLender(Arc<Lend>);

/// The lender's own answer for a symbol ([`GridLender::lend`]).
type Lend = dyn Fn(&str) -> Result<GridCell, String> + Send + Sync;

impl GridLender {
    /// A lender over `lend` (the gatewayhub's table, a test's map).
    pub fn new(lend: impl Fn(&str) -> Result<GridCell, String> + Send + Sync + 'static) -> Self {
        Self(Arc::new(lend))
    }

    /// The cell of `symbol` (the engine's spelling, as the door is asked for its facts), or why there is none, in words
    /// (the venue's list could not be read, it lists no such symbol, its row has no usable grid). The first ask of a
    /// symbol may read the venue's list (the lender's single-flight read, on the asking thread, as a factory's own grid
    /// fetch did); every later ask of it is a lookup.
    ///
    /// # Errors
    /// The lender's words: nothing is lent.
    pub fn lend(&self, symbol: &str) -> Result<GridCell, String> {
        (self.0)(symbol)
    }
}

/// A lender of ONE stated `grid` for every symbol: a test's or a smoke's stand-in for the gatewayhub's table, so a
/// bridge that signs only on lent grids runs outside a gatewayhub on the grid its caller states.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn lender_of(grid: SymbolProperties) -> GridLender {
    let cell = GridCell::new(grid);
    GridLender::new(move |_| Ok(cell.clone()))
}

impl std::fmt::Debug for GridLender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GridLender")
    }
}

/// **A client that signs on a lent grid, moved onto a new one in place**: the venue's view of the cell's grid written
/// into the client's own fields (`crate::per_symbol::VenueRestPerSymbol::with_grids` calls it when a cell's generation
/// moved). It reads nothing and sends nothing.
pub trait GridBorrower {
    /// Sign every later order on `grid`.
    fn regrid(&mut self, grid: SymbolProperties);
}

/// **The lent grids one exec thread signs on, by symbol** (decision 0337 item 4: a bridge signs on the datahub's row,
/// never on a read of its own): each symbol's cell is borrowed on its first order and followed by one atomic load on
/// every later one ([`GridHold::moved`]). A bridge with no lender, or a symbol the lender has no cell for, has no grid,
/// and its order is refused with nothing sent ([`RefusalBridgeCoreOrder::GridNoLender`],
/// [`RefusalBridgeCoreOrder::GridNotLent`]). It lives on the exec thread (one owner, no lock).
#[derive(Default)]
pub struct GridBookLent {
    lender: Option<GridLender>,
    held: std::collections::HashMap<Symbol, (GridHold, SymbolProperties)>,
}

impl GridBookLent {
    /// A book over `lender` (`AdapterRequest::grids`).
    #[must_use]
    pub fn new(lender: Option<GridLender>) -> Self {
        Self { lender, held: std::collections::HashMap::new() }
    }

    /// The grid `symbol`'s order signs on now.
    ///
    /// # Errors
    /// No lender, or the lender's refusal: nothing is held, and the next order asks again.
    pub fn grid_of(&mut self, symbol: Symbol) -> Result<SymbolProperties, RefusalBridgeCoreOrder> {
        let Some(lender) = &self.lender else {
            return Err(RefusalBridgeCoreOrder::GridNoLender { symbol });
        };
        if let Some((hold, grid)) = self.held.get_mut(&symbol) {
            if let Some(moved) = hold.moved() {
                *grid = moved;
            }
            return Ok(*grid);
        }
        let cell = lender
            .lend(symbol.as_str())
            .map_err(|why| RefusalBridgeCoreOrder::GridNotLent { symbol, why })?;
        let mut hold = GridHold::new(cell);
        let grid = hold.moved().unwrap_or_else(|| hold.cell().grid());
        self.held.insert(symbol, (hold, grid));
        Ok(grid)
    }

    /// `request`'s price, trigger and size put on its symbol's lent grid in place (`vike_risk::put_order_on_grid`, the
    /// gate's own law), and that grid: a bridge writes the order in ITS decimals, so a cell stored between two reads
    /// cannot put an order on one grid and write it on another.
    ///
    /// # Errors
    /// [`Self::grid_of`]'s: the request is left as it was, and nothing may be sent.
    pub fn put_on_grid(
        &mut self,
        request: &mut OrderRequest,
    ) -> Result<SymbolProperties, RefusalBridgeCoreOrder> {
        let grid = self.grid_of(request.symbol)?;
        vike_risk::put_order_on_grid(request, &grid);
        Ok(grid)
    }

    /// A modify's new `qty`, `price` and `trigger` of `order` on its symbol's lent grid (`vike_risk::modified_qty_on_grid`,
    /// `vike_risk::modified_price_on_grid`, `vike_risk::trigger_on_grid`, the gate's own law); a modify that names none
    /// of them asks for no grid.
    ///
    /// # Errors
    /// [`Self::grid_of`]'s: the order keeps its terms, and nothing may be sent.
    #[expect(
        clippy::type_complexity,
        reason = "a modify's three new terms, in the order every bridge's modify takes them"
    )]
    pub fn modified_on_grid(
        &mut self,
        order: &OrderRequest,
        qty: Option<f64>,
        price: Option<f64>,
        trigger: Option<f64>,
    ) -> Result<(Option<f64>, Option<f64>, Option<f64>), RefusalBridgeCoreOrder> {
        if qty.is_none() && price.is_none() && trigger.is_none() {
            return Ok((None, None, None));
        }
        let grid = self.grid_of(order.symbol)?;
        Ok(Self::modified_on(&grid, order, qty, price, trigger))
    }

    /// [`Self::modified_on_grid`]'s new terms on `grid`, one already read ([`Self::grid_of`]): a bridge that writes the
    /// replacement in that grid's decimals puts its new terms on the same read.
    #[must_use]
    pub fn modified_on(
        grid: &SymbolProperties,
        order: &OrderRequest,
        qty: Option<f64>,
        price: Option<f64>,
        trigger: Option<f64>,
    ) -> (Option<f64>, Option<f64>, Option<f64>) {
        let tick = vike_model::nz_step(grid.tick_size);
        let on_tick = |t| vike_risk::trigger_on_grid(&order.order_type, order.side, t, tick);
        (
            qty.map(|q| vike_risk::modified_qty_on_grid(q, grid)),
            price.map(|p| vike_risk::modified_price_on_grid(order, p, grid)),
            trigger.map(on_tick),
        )
    }
}

/// One borrower's hold on a cell: the cell and the generation its client was last set to (`None`: never).
#[derive(Debug, Clone)]
pub struct GridHold {
    cell: GridCell,
    seen: Option<u64>,
}

impl GridHold {
    /// A hold whose first [`Self::moved`] answers the cell's grid.
    #[must_use]
    pub fn new(cell: GridCell) -> Self {
        Self { cell, seen: None }
    }

    /// The cell's grid when it moved since the last call (or this is the first), else `None`: one atomic load on the
    /// common path.
    pub fn moved(&mut self) -> Option<SymbolProperties> {
        let generation = self.cell.generation();
        if self.seen == Some(generation) {
            return None;
        }
        // The generation is read BEFORE the grid: a store between the two is seen again by the next call.
        self.seen = Some(generation);
        Some(self.cell.grid())
    }

    /// The cell held.
    #[must_use]
    pub fn cell(&self) -> &GridCell {
        &self.cell
    }
}

#[cfg(test)]
#[path = "grid_cell_tests.rs"]
mod tests;
