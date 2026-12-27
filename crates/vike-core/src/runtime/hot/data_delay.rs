//! HOT: the delay label's stamp on an order that passed pre-trade: one bit of the rare word on every order of a
//! usual run (`stamp_data_delay`). The role's contract, the label's two writes, its read and its stamp on a core
//! whose feeds labelled a stream: `crates/vike-core/src/runtime/cold/data_delay.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Record the label of an order that PASSED pre-trade (the role's contract, "Where the label is
    /// recorded"): the core's table is the authority, so a caller's value is overwritten, and an
    /// order priced off data that is not real-time gets its one note. Never refuses or holds. On a
    /// core whose feeds label nothing this is one read of [`RARE_DATA_DELAYS`] and allocates nothing.
    ///
    /// How often: once per order that passed pre-trade (the submit lowering's three sites), in a backtest and live.
    ///
    /// `#[inline]`: a core whose feeds label nothing asks one test here and calls nothing.
    #[inline]
    pub(crate) fn stamp_data_delay(&mut self, req: &mut OrderRequest) {
        if self.rare & RARE_DATA_DELAYS == 0 {
            req.data_delay = None;
        } else {
            self.stamp_labelled_delay(req);
        }
    }
}
