//! **The one grid of every symbol an exec client signs on, lent** (G4, owner 2026-12-18): the table of
//! `vike_bridge_core::grid_cell::GridCell`s this daemon lends its started bridges
//! (`vike_bridge_core::venue_adapter::AdapterRequest::grids`), and the grid DETECTOR that moves them
//! ([`super::grid_watch`], decision 0337).
//!
//! * **One copy, the DATAHUB's** (decision 0337: one store of the grid). A public-list venue's cell is filled from the
//!   datahub's kept row of the symbol (`vike_catalog::kept_list_now`, [`GridCells::datahub_grid`]), in the venue's
//!   units as the row states them (okx's contracts and `ctVal x ctMult` as `contract_size`, which its exec clients
//!   size by), and the door answers the symbol's facts on the grid its cell holds
//!   ([`super::symbol_facts::SymbolPropertiesCache::with_datahub_grids`], [`GridCells::door_grid`]), so the gate (which
//!   admitted the symbol on that grid) and the wire round on the same grid, and the engine is never told a grid before
//!   the wire signs on it. A borrower reads no grid of its own. A symbol the datahub holds no row of is the AUTO-FETCH:
//!   the venue's read, handed over and superseded until the datahub records it.
//! * **A cell moves when the datahub's row moves**, never on a venue timer: the detector reads each watched symbol from
//!   its venue once every four hours (and at once on a venue's grid event or an order the venue refused), hands a difference to
//!   the datahub, and when the datahub says it is on disk the cell takes the datahub's row and its generation moves; a row
//!   the datahub wrote of itself (an operator's refresh, the daily update) is taken at the symbol's next door ask, else
//!   at the kept list's re-read ([`super::grid_watch`]'s module doc). The 10-minute re-read of every venue's whole list that refreshed the cells
//!   before (`CELL_REFRESH` over the facts' `LISTING_TTL`) is gone (the owner, 2026-12-20).
//! * **One list serves every network** (decision 0337's item 1): a demo account (hyperliquid's testnet, okx's and
//!   binance's demo included) is lent the same mainnet cell a `live` one is ([`lender`]), and follows its moves.
//! * **The exec thread never waits for it.** A borrower reads the cell's generation (one atomic load) and copies its
//!   grid only when it moved; a store takes a cell's lock for a swap.
//! * **Bounded.** At most [`MAX_CELLS`] cells are kept; past it a cell is still lent, filled once, and follows no change
//!   (said at warn): the engines' own caps of extra symbols keep a real daemon far below it.
//! * **The tick pumps borrow the same table** ([`book_grids`], G4-b): a pump's book stands on its symbol's MAINNET cell,
//!   the one a `live` account's exec clients sign on, and follows its moves (`crate::data::feed_tick`). The
//!   composition root builds ONE table for both and starts its one detector (`gatewayhub_cli/wire.rs`).
//!
//! Which venues are lent: those whose facts are a PUBLIC list read by the cache ([`lent_venue`]), oanda, whose cells
//! are read from the account's OWN list the door answers it from, and alpaca, ig, ibkr, fxcm and dukascopy, whose cells
//! a symbol with no datahub row reads through the door's facts of the account ([`lender_over`], `TradeLaneBridge`'s
//! `grid_lender`); those five bridges sign on nothing else. ctrader (its session's symbol map) is not lent. IBKR's
//! market rules ride in the row's `tick_scheme` (its bands), as any grid does.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex, PoisonError};

use vike_bridge_core::grid_cell::{GridCell, GridLender};
use vike_model::{SymbolProperties, Venue, VenueNetwork};

use super::grid_watch::{GridReaders, GridWatchState};
use super::symbol_facts::SymbolPropertiesCache;

/// The most cells kept (one per lent symbol of a scope: a venue's mainnet, an oanda account).
pub const MAX_CELLS: usize = 512;

/// One lent cell, and what the detector moves it by.
pub(super) struct LentCell {
    pub(super) cell: GridCell,
    pub(super) venue: Venue,
    /// The symbol as the borrower asked for it (the engine's spelling).
    pub(super) symbol: String,
}

/// See the module doc.
#[derive(Default)]
pub struct GridCells {
    pub(super) cells: Mutex<HashMap<String, LentCell>>,
    /// The detector's watch set and its unrecorded differences ([`super::grid_watch`]).
    pub(super) watch: Mutex<GridWatchState>,
    /// How many symbols the order path judges now (SUPERSEDED, or their cells moved within `MOVED_CHECK_FOR`): its one
    /// atomic load (`GridCells::order_refusal`).
    pub(super) superseded: AtomicUsize,
    /// How each venue's grid is read, the datahub's rows and the read budget ([`super::grid_watch`]).
    pub(super) readers: Mutex<GridReaders>,
    /// Whether its periodic pass runs (`GridCells::spawn_watcher`: one per table, however many lend from it).
    pub(super) watching: AtomicBool,
}

impl GridCells {
    /// The cell lent under `key`, or a new one filled by `read`. The first read runs with no lock held; two first asks
    /// of one key may both read, and the first kept wins. A change the datahub records of `symbol` on `venue` moves
    /// it.
    ///
    /// # Errors
    /// `read`'s refusal: nothing is lent and nothing kept (the cache remembers the failure).
    pub fn lend(
        &self,
        key: String,
        venue: Venue,
        symbol: &str,
        read: impl FnOnce() -> Result<SymbolProperties, String>,
    ) -> Result<GridCell, String> {
        if let Some(lent) = self.held().get(&key) {
            return Ok(lent.cell.clone());
        }
        let grid = read()?;
        let mut cells = self.held();
        if cells.len() >= MAX_CELLS && !cells.contains_key(&key) {
            tracing::warn!(
                cells = cells.len(),
                %key,
                "the grid cells table is full: this symbol's grid is lent as read now and follows no change"
            );
            return Ok(GridCell::new(grid));
        }
        let lent = cells.entry(key).or_insert_with(|| LentCell {
            cell: GridCell::new(grid),
            venue,
            symbol: symbol.to_string(),
        });
        Ok(lent.cell.clone())
    }

    /// **`grid` into every cell of `symbol` on `venue`**: the datahub recorded it. Returns how many cells
    /// moved (a cell already on it does not).
    pub fn store(&self, venue: Venue, symbol: &str, grid: SymbolProperties) -> usize {
        self.held()
            .values()
            .filter(|lent| lent.venue == venue && lent.symbol == symbol)
            .filter(|lent| lent.cell.store(grid))
            .count()
    }

    pub(super) fn held(&self) -> std::sync::MutexGuard<'_, HashMap<String, LentCell>> {
        self.cells.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether `venue`'s grids are lent: its facts are a public list the cache reads (`TradeLaneBridge::symbol_facts`'s
/// `facts` / `facts_on` arms) and its exec clients borrow.
#[must_use]
pub fn lent_venue(venue: Venue) -> bool {
    matches!(
        venue,
        Venue::Binance
            | Venue::Aster
            | Venue::Bybit
            | Venue::Okx
            | Venue::Deribit
            | Venue::Hyperliquid
    )
}

/// **The lender a start of `venue` is handed, whatever its account's network** (decision 0337's item 1: one list serves
/// every network): each symbol's cell from `cells` ([`lender_over`]: the datahub's row first), else from `facts`' row
/// of the venue's mainnet list; `facts`' words refuse a symbol neither answers. A demo account and a `live` one share
/// the symbol's one cell. `None` for a venue [`lent_venue`] does not name.
#[must_use]
pub fn lender(
    cells: &Arc<GridCells>,
    facts: &Arc<SymbolPropertiesCache>,
    venue: Venue,
) -> Option<GridLender> {
    if !lent_venue(venue) {
        return None;
    }
    let network = VenueNetwork::Mainnet.word();
    let facts = Arc::clone(facts);
    Some(lender_over(cells, venue, format!("{venue}\u{1f}{network}"), move |symbol| {
        facts.grid_on(venue.word(), network, symbol).map_err(|refusal| refusal.reason)
    }))
}

/// **A lender whose cells stand on the datahub's row** ([`GridCells::datahub_grid`], so the wire signs on the row the
/// engine is told), else are read by `read` (a symbol's grid, or why there is none), kept in `cells` under `scope`
/// (whose list they are): a symbol's cell is filled on its first ask, and a change the datahub records moves it. The
/// public-list venues' is [`lender`]; oanda's reads the account's own list (`TradeLaneBridge`'s `grid_lender`).
pub fn lender_over(
    cells: &Arc<GridCells>,
    venue: Venue,
    scope: String,
    read: impl Fn(&str) -> Result<SymbolProperties, String> + Send + Sync + 'static,
) -> GridLender {
    let (cells, read) = (Arc::clone(cells), Arc::new(read));
    GridLender::new(move |symbol: &str| {
        cells.lend(format!("{scope}\u{1f}{symbol}"), venue, symbol, || {
            cells.datahub_grid(venue, symbol).map_or_else(|| read(symbol), Ok)
        })
    })
}

/// **The pumps' book grids** (G4-b, `crate::data::feed_tick::FeedTickGrids`): the cell of a pump's symbol on its venue's
/// MAINNET, the network the public feed streams, from `cells` (the trade lane's table, so a pump and a `live` account's
/// exec clients hold the SAME cell). A refusal keeps its class: a list the venue could not answer now is `NotNow`, any
/// other the subscribe's refusal, in the facts' words.
#[must_use]
pub fn book_grids(
    cells: &Arc<GridCells>,
    facts: &Arc<SymbolPropertiesCache>,
) -> crate::data::feed_tick::FeedTickGrids {
    use vike_data::DataClientError;
    let (cells, facts) = (Arc::clone(cells), Arc::clone(facts));
    Arc::new(move |venue: Venue, symbol: &str| {
        let Some(lend) = lender(&cells, &facts, venue) else {
            // not-a-refusal: every pump venue is a lent one (`lent_venue`); another reaching here is a table bug
            return Err(DataClientError::Subscribe(
                format!("gatewayhub: {venue}'s grids are not lent, so its pump has no book grid")
                    .into(),
            ));
        };
        lend.lend(symbol).map_err(|why| {
            // The class is read off the facts (a lend's words carry none): the read the lend just made, remembered.
            match facts.grid_on(venue.word(), VenueNetwork::Mainnet.word(), symbol) {
                Err(refusal) if !refusal.code.is_transient() => {
                    DataClientError::Subscribe(refusal.reason.into())
                }
                Err(refusal) => DataClientError::NotNow(refusal.reason.into()),
                Ok(_) => DataClientError::NotNow(why.into()),
            }
        })
    })
}

#[cfg(test)]
#[path = "grid_cells_tests.rs"]
mod grid_cells_tests;
