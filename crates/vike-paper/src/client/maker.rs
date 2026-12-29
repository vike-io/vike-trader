//! **The maker law on a paper book** ([`ExecutionClientPaper::with_maker_law`]; `[exchange] quotes.maker`, the
//! strategy header's `quotes_maker`): the simulator's `StrategyEngineConfig::quotes_maker`
//! (`crates/vike-simulator/src/engine/deferral.rs`'s `fill_tagged`), never a second law.
//!
//! A QUOTE is what the simulator's seam makes one (`OrderBroker::place` of an `OrderPlacement::Limit`, not
//! reduce-only): here a plain limit, good till cancelled, with no link, no release, no visible size, no attribute and
//! no combo. It rests in the same book and fills by the same bar or quote law (`judge`) as maker, but each quote is
//! judged ALONE, in book order, so none takes another's adverse-first place or bracket cap, and OUTSIDE the volume cap
//! (whole at the touch, `quotes_law.rs`'s pinned rule). On a bar the quotes go FIRST, before the ordinary pass, as the
//! simulator's bar lane runs `fill_tagged` first; on a quote they go AFTER the quote's ordinary orders, as its tick
//! lane does (`client/models.rs`). A quote the pass did not fill rests on, and the ordinary pass after it cannot fill
//! it on the same prices (the same law). Its cancel and modify are any order's.
//!
//! ⚠ Not here: the simulator's `cancel_all` keeps its quotes (only a cancel by id pulls one); a paper book has no
//! cancel-all door, the core cancels each order by its id.

use vike_model::{OrderRequest, OrderType, TimeInForce};

use super::ExecutionClientPaper;

/// The keys (`qid`) of the orders the book took as quotes, in the order it took them; one that left the book leaves the
/// list at the next pass (`resting_quotes`).
#[derive(Default)]
pub(super) struct MakerLaw {
    quotes: Vec<u64>,
    /// `true` while a quote's own pass runs, which the volume cap reads (`volume_capped_at`).
    passing: bool,
}

/// Whether `request` is a quote of the maker law (the module doc).
fn is_quote(request: &OrderRequest) -> bool {
    request.order_type == OrderType::Limit
        && !request.reduce_only
        && request.time_in_force == TimeInForce::Gtc
        && request.combo_legs.is_empty()
        && request.parent_order_id.is_none()
        && request.linked_order_ids.is_empty()
        && request.contingency_type.is_none()
        && request.release.is_none()
        && request.display_quantity.is_none()
        && request.attributes.is_none()
}

impl ExecutionClientPaper {
    /// The order `key` that `request` rested, noted as a quote when the law is on and it is one.
    pub(super) fn note_quote(&mut self, key: u64, request: &OrderRequest) {
        if self.terms.as_ref().is_some_and(|t| t.maker.is_some())
            && is_quote(request)
            && let Some(law) =
                self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.maker.as_mut())
        {
            law.quotes.push(key);
        }
    }

    /// The quotes resting now, in book order; the list keeps only those still resting or in flight. Empty without the
    /// law.
    pub(super) fn resting_quotes(&mut self) -> Vec<u64> {
        if self.terms.as_ref().is_none_or(|t| t.maker.as_ref().is_none_or(|m| m.quotes.is_empty()))
        {
            return Vec::new();
        }
        let flying: Vec<u64> = {
            let law = self.terms.as_ref().and_then(|t| t.maker.as_ref());
            law.map(|m| {
                m.quotes
                    .iter()
                    .copied()
                    .filter(|&q| self.flying_key(|e| e.0 == q).is_some())
                    .collect()
            })
            .unwrap_or_default()
        };
        let resting: Vec<u64> = {
            let law = self.terms.as_ref().and_then(|t| t.maker.as_ref());
            self.pending
                .iter()
                .map(|o| o.qid)
                .filter(|q| law.is_some_and(|m| m.quotes.contains(q)))
                .collect()
        };
        if let Some(law) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.maker.as_mut()) {
            law.quotes.retain(|q| resting.contains(q) || flying.contains(q));
        }
        resting
    }

    /// `pass`, a quote's own fill pass, outside the volume cap.
    pub(super) fn maker_fills(&mut self, pass: impl FnOnce(&mut Self)) {
        self.set_passing(true);
        pass(self);
        self.set_passing(false);
    }

    fn set_passing(&mut self, on: bool) {
        if let Some(law) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.maker.as_mut()) {
            law.passing = on;
        }
    }

    /// Whether a quote's own pass runs now (`volume_capped_at`, which only a book given a cap reaches).
    pub(super) fn maker_passing(&self) -> bool {
        self.terms.as_ref().and_then(|t| t.maker.as_ref()).is_some_and(|m| m.passing)
    }
}
