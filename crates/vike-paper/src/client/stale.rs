//! **The stale-price wait on a paper book** ([`ExecutionClientPaper::with_price_staleness`]): the shared law
//! (`vike_fills::staleness`) where the simulator applies it (`crates/vike-simulator/src/engine/deferral.rs`'s
//! `defer_stale_wait`, read by every resting order's lane through `gate_pending`), never a copy of its rules. Off, a
//! book reads nothing of it (the combo book's own leg-mark bound, `combo_mark_staleness_ms`, is another rule).
//!
//! The book notes each event of its own symbol BEFORE that event's fill pass, as the simulator's `note_print` does: a
//! bar that traded or saw both sides (a bar folded from quotes), a two-sided quote (`is_fresh_print`). When its last
//! fresh print is older than the bound at the event (`is_stale`), every resting market, market-on-close and
//! market-to-limit order (`defers`) waits past it: it takes part in nothing stamped before the next millisecond (its
//! own release, raised, its price condition kept), so it meets the next event as ever and fills on the first fresh
//! one. A priced order never waits (a repeated price cannot meet its condition), nor does a quote of the maker law. On
//! the quote clock a two-sided quote is a print, so only a one-sided one can find a market order stale, as the
//! simulator's tick lane is inert by construction.
//!
//! ⚠ Not here: the close and open passes (`fill_at_close`, `fill_at_open`) and the order a submit meets at the
//! standing quote, which have no twin in the simulator's wait (its close pass reads the print of the step after the
//! bar, which a paper book has not seen at its close).

use vike_model::OrderRelease;

use super::ExecutionClientPaper;

/// The wait's bound (ms) and the stamp of the book's last fresh print (`None`: none yet, which is stale).
pub(super) struct StaleWait {
    bound: i64,
    last_print: Option<i64>,
}

impl StaleWait {
    pub(super) fn new(bound: i64) -> Self {
        StaleWait { bound, last_print: None }
    }
}

impl ExecutionClientPaper {
    /// An event of the book's own symbol at `ts`, a fresh print or not, before its fill pass (the module doc).
    /// Nothing without the wait.
    pub(super) fn wait_if_stale(&mut self, ts: i64, fresh: bool) {
        let Some(wait) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.stale.as_mut())
        else {
            return;
        };
        if fresh {
            wait.last_print = Some(ts);
        }
        if !vike_fills::staleness::is_stale(wait.last_print, ts, wait.bound) {
            return;
        }
        let past = ts.saturating_add(1);
        for order in self.pending.edit(&mut self.busy).iter_mut() {
            if vike_fills::staleness::defers(order.kind) {
                let at = order.release.map_or(past, |r| r.at.max(past));
                order.release =
                    Some(OrderRelease { at, price: order.release.and_then(|r| r.price) });
            }
        }
    }
}
