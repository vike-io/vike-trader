//! HOT: the account a fill's row of a mount's ledger is keyed by (`mount_row_account_key`): one compare on every
//! fill a mount owns, in a backtest and live. The risk sweeps, a mount's valuation and the other routes of its
//! ledger's rows: `crates/vike-core/src/runtime/cold/risk.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// [`Self::mount_row_account`] for a venue that is TYPED (an applied fill's), the row's route resolved by its
    /// caller (`row_engine`: `route_of_key` of the mount's route, else engine 0), the venue kept by an engine
    /// (`kept_venue`), no text compared. The same answer.
    ///
    /// How often: once per fill a mount owns, in a backtest and live (`dispatch_applied_fills_rounds`), and where a
    /// cold fill delivery or a leverage cap's row asks.
    pub(crate) fn mount_row_account_key(
        &self,
        row_engine: usize,
        venue: vike_model::Venue,
        engine_index: usize,
    ) -> Option<vike_model::accounts::account_keys::AccountLabel> {
        if engine_index == row_engine {
            return None;
        }
        let key = self.engine(engine_index).route_key;
        (self.kept_venue(venue) == Some(key.venue)).then_some(key.label)
    }
}
