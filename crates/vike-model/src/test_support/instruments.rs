//! Contract builders the instrument and picker tests each spelled.

use crate::{Asset, Contract, ContractPerp, Margining};

/// A perpetual margined as `margining` and settled in `settle` (an asset code, read here once), with
/// no value currency, funding interval or settling window.
pub fn perp(margining: Margining, settle: &str) -> Contract {
    Contract::Perp(ContractPerp {
        margining,
        settle: Asset::from_word(settle).expect("a settle asset code"),
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    })
}
