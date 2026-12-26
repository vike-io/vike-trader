//! **The grid a BASE-sized fill rounds on, read off a KEPT row** (decision 0337: one store, one view of it): the row's
//! tick, lot and minimums as its venue states them, an okx linear contract's restated in base
//! ([`crate::okx_grid_in_base`]), and none for a row whose sizes count something a fill does not. A backtest's
//! `exchange.snap_to_properties` rounds its fills on it (`crates/vike-backtest/src/run/kept_rows.rs`'s `grids`), and
//! the datahub's properties tape records it (`crates/vike-datahub/src/properties_tape.rs`'s `record_pass`), so the two
//! never read one row two ways.

use vike_model::{Instrument, Margining, SymbolProperties};

/// **`row`'s grid for a fill that counts the base coin**, classed by the row's `Contract` (what the venue's fetch
/// typed, never the name), or `None` when it states none such a fill can round on:
///
/// - no tick or no lot (dukascopy's and fxcm's bundled names, polymarket's tick with no lot);
/// - a contract that is not linear: an inverse row counts US dollars;
/// - a row that counts CONTRACTS (`contract_size` set) on any venue but okx, whose linear SWAP or FUTURES row is
///   restated in base by the bridge's own conversion: `contract_size` is no one meaning a shared rule could scale by
///   (deribit's is the LOT, `vike_deribit::catalog::contract_value_of`).
///
/// `OrderBrokerSimulator::apply_fill` rounds a BASE size on the answer, so an okx row raw would round 0.013 BTC to
/// 0.01 and drop a 0.004 BTC open where the venue's real step is 0.0001.
#[must_use]
pub fn trading_grid(row: &Instrument) -> Option<SymbolProperties> {
    let class = row.asset_class();
    let grid = match row.properties.contract_size {
        size if size <= 0.0 => row.properties,
        size if row.venue == vike_model::Venue::Okx && size.is_finite() => {
            crate::okx_grid_in_base(&row.properties, size)
        }
        _ => return None,
    };
    let linear = matches!(row.contract.margining(), None | Some(Margining::Linear));
    (linear && grid.tick_size > 0.0 && grid.step_size > 0.0)
        .then_some(SymbolProperties { asset_class: Some(class), ..grid })
}
