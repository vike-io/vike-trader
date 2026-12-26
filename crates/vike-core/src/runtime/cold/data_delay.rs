//! COLD: the delay label's two writes (a feed's label change, `note_data_delay`), its read (`delay_of`), its stamp
//! on a core whose feeds labelled a stream (`stamp_labelled_delay`), and the role's contract, below. The one bit
//! every order pays is `crates/vike-core/src/runtime/hot/data_delay.rs`'s `stamp_data_delay`.
//!
//! The delay label is decision 0140's (its Decision section, item 2: an order may be priced off delayed data).
//!
//! A feed reports a stream's label (real-time, delayed, frozen) only when it is first known and
//! when it changes; it arrives here as `Ingest::DataDelay`, an occasional control message, never on
//! the per-tick path. [`CoreThread::note_data_delay`] files it twice: in the `(venue, symbol)`
//! table the submit path stamps `OrderRequest::data_delay` from, and on every mount of that pair,
//! whose strategy dispatches COPY it into `LiveBroker::data_delay`; a mount that DECLARES the pair as
//! a leg reads it from its leg table (`LiveBrokerState::leg_values`), rebuilt cold when a label changes.
//!
//! # ⚠ One labelling stream per symbol
//!
//! The table is keyed `(venue, symbol)` and the update's `stream` is dropped: a symbol carries ONE
//! label, the last any of its streams reported. That is exact while each symbol has one labelling
//! stream. ibkr's socket feed labels its `"quotes"` lane and nothing else; its cpapi feed labels every stream it
//! serves, a bars lane included (`crates/bridges/vike-ibkr/src/feed/cpapi/lane.rs`'s `note_delay`), so there a symbol
//! with two streams is last-writer-wins already
//! (`crates/bridges/vike-ibkr/src/feed/cpapi/decode.rs`'s `decode_history` says what that costs). A second labelling
//! stream on one symbol (say a bars lane served at another entitlement) makes the label last-writer-wins between
//! them. Keying by stream would not cure that
//! cheaply: an order is priced off a SYMBOL, so the submit stamp would have to pick a stream, and the
//! one lookup per submit would become a choice the core cannot make. The day a second labelling
//! stream appears, the rule for which one an order is priced off is decided first.
//!
//! # Where the label is recorded, and where it is not
//!
//! [`CoreThread::stamp_data_delay`] runs after an order PASSES pre-trade and records the label on the
//! order (the in-memory registry record, hence snapshots and the published `OrderView` the GUI
//! shows) and, when the label is not real-time, writes ONE note per order naming its order client id, symbol
//! and label (the core's recent-events line). The journal does NOT carry it: the stamp follows the
//! minted-submit write and `Ingest::DataDelay` is not journaled, so a replay re-folds every order
//! unlabelled; recording it there would split the journal from what a replay reproduces
//! (`vike_execution::state_hash` leaves the label out for the same reason). So the boot restore and the
//! materialized order history carry no label.
//!
//! ⚠ In the core the label is information, never a gate. Nothing here refuses, holds, re-routes or re-prices an
//! order, and nothing blocks arming a strategy. The ibkr bridge does refuse orders on the stamp
//! (`crates/bridges/vike-ibkr/src/execution/delayed_order.rs`'s `refusal`, decision 0140 as amended 2026-10-27).
//! Nothing is logged per MESSAGE: the per-order note is per order, and the one line per delayed stream is the feed
//! side's, `vike_tradehub_core::CoreLaneSink`'s.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// The label the pair `key` last reported, or `None` when it reported none. Allocation-free: one lookup by the
    /// typed key, and one read of [`RARE_DATA_DELAYS`] on a core whose feeds label nothing.
    ///
    /// How often: once per mount installed (`install_mount`), once per declared leg as the leg table is rebuilt
    /// (`leg_values_of`), and once per order that passed pre-trade on a core whose feeds labelled a stream
    /// ([`Self::stamp_labelled_delay`]); never per bar or quote.
    pub(crate) fn delay_of(
        &self,
        key: vike_model::InstrumentKey,
    ) -> Option<vike_model::StreamDelay> {
        if self.rare & RARE_DATA_DELAYS == 0 {
            return None;
        }
        self.cold.data_delays.get(&key).copied()
    }

    /// File one label change: the submit path's table, then every mount on exactly that
    /// `(venue, symbol)` (the mount's OWN pair), then, on a core with a declared mount, the leg table
    /// a declared LEG's label is read from (`rebuild_leg_values`, cold like this message). The
    /// update's stream is not a key (module doc, "One labelling stream per symbol"). The pair arrives typed
    /// (`vike_execution::DataDelayUpdate`, typed where the feed's names entered), so nothing is read here as text.
    /// Cold and out of line, as the dispatch's other control arms, and handed the whole update: inlined into
    /// `dispatch`, its body (and, measured again in T14b, the arm's own unpacking) cost every market message there a
    /// register spill (the F0 bench's `core-msg` and `tick-core-msg` rows).
    ///
    /// How often: once per label a feed reports (`Ingest::DataDelay`: when a stream's label is first known and when it
    /// changes); never per tick, bar or order.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_data_delay(&mut self, update: DataDelayUpdate) {
        let DataDelayUpdate { venue, symbol, stream: _, delay } = update;
        self.cold
            .data_delays
            .with(&mut self.rare, |d| d.insert(vike_model::InstrumentKey { venue, symbol }, delay));
        let cold = &mut *self.cold;
        for (slot, k) in cold.mount_delays.iter_mut().zip(cold.mount_vs.iter()) {
            if k.venue == venue && k.symbol == symbol {
                *slot = Some(delay);
            }
        }
        // a step broker keeps its slot's label as a copy: every one takes its slot's again before its next step
        // (`CoreHot::mount_trading_gen`)
        self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
        if self.rare & RARE_MOUNT_MULTI != 0 {
            self.rebuild_leg_values();
        }
    }

    /// [`Self::stamp_data_delay`] on a core whose feeds labelled something.
    ///
    /// How often: once per order that passed pre-trade on a core whose feeds labelled a stream (`RARE_DATA_DELAYS`);
    /// never on a core whose feeds label nothing.
    #[inline(never)]
    pub(in crate::runtime) fn stamp_labelled_delay(&mut self, req: &mut OrderRequest) {
        req.data_delay =
            self.delay_of(vike_model::InstrumentKey { venue: req.venue, symbol: req.symbol });
        if let Some(delay) = req.data_delay
            && !delay.is_real_time()
            && self.keeps_recent()
        {
            self.say_order_flow(NoteCoreOrderFlow::PricedOffDelayed {
                order: self.name_of_key(req.order_client_id),
                symbol: req.symbol,
                delay: delay.word(),
            });
        }
    }
}
