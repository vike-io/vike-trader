//! **The opt-in exchange models on a paper book, in the simulator's order** (owner 2026-12-15, «do 1-4, why not all
//! 1-7»): the order latency (`client/latency.rs`), the stale-price wait (`client/stale.rs`) and the maker law
//! (`client/maker.rs`), each a builder of `client.rs` and each the simulator's law, never a second one. They live in
//! the book's one `terms` pointer (`PaperTerms`), so a book built without them reads that pointer where it already
//! did and fills byte for byte as before; a book given any opt-in term takes these cold doors instead:
//!
//! - **a bar** (`note_bar`, before the bar's fill pass): the gate's due actions and fills land, the bar's print is
//!   noted and a stale one holds the market-ish orders past it, then the maker law fills its quotes, first, as the
//!   simulator's bar lane does (`StrategyEngine::fill_tagged` before the ordinary pass);
//! - **a quote** ([`ExecutionClientPaper::quote_with_terms`]): the same, the quote's ordinary orders judged first and
//!   the maker law's quotes after them, as the simulator's tick lane does (`fill_pending_tick`), then the fills of this
//!   quote held for the response leg;
//! - **a submit** ([`ExecutionClientPaper::terms_submitted`]): a quote of the maker law noted, and an order sent on the
//!   quote clock handed to the latency gate; one it leaves meets the standing quote in
//!   [`ExecutionClientPaper::submit_with_terms`], by the book options' tick law where they are on.

use vike_marketdata::{Bar, BarSides};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{FillMode, OrderRequest};

use super::ExecutionClientPaper;

impl ExecutionClientPaper {
    /// A bar's part of the models (the module doc), `own` whether it is this book's own symbol's.
    pub(super) fn models_on_bar(&mut self, bar: &Bar, sides: Option<&BarSides>, own: bool) {
        self.deliver_due(bar.timestamp);
        if !own {
            return;
        }
        // a bar folded from quotes saw both sides of the market (`vike_fills::staleness`' rule 1)
        let fresh = vike_fills::staleness::is_fresh_print(bar, sides.is_some());
        self.wait_if_stale(bar.timestamp, fresh);
        // a quote since the last bar was the clock: the bar judges no order (`on_bar_eager`), a quote neither
        if !self.quoted() {
            for q in self.resting_quotes() {
                let arrival = self.last_taker();
                self.maker_fills(|book| {
                    book.judge::<false, true, false>(
                        bar,
                        sides,
                        arrival,
                        Some(&[q]),
                        FillMode::NextOpen,
                    )
                });
            }
        }
    }

    /// One QUOTE of a book given opt-in terms (`quote_now`'s cold door; the module doc).
    #[cold]
    #[inline(never)]
    pub(super) fn quote_with_terms(&mut self, bid: f64, ask: f64, timestamp: i64) {
        self.deliver_due(timestamp);
        let side = |px: f64| (px.is_finite() && px > 0.0).then_some(px);
        let (b, a) = (side(bid), side(ask));
        self.wait_if_stale(timestamp, b.is_some() && a.is_some());
        let from = self.events.len();
        let quotes = self.resting_quotes();
        if quotes.is_empty() {
            self.quote_judges::<true>(bid, ask, timestamp, None);
        } else {
            let others: Vec<u64> =
                self.pending.iter().map(|o| o.qid).filter(|q| !quotes.contains(q)).collect();
            self.quote_judges::<true>(bid, ask, timestamp, Some(&others));
            for q in quotes {
                let only = [q];
                match (b, a) {
                    (Some(b), Some(a)) => {
                        let arrival = self.last_taker();
                        self.maker_fills(|book| {
                            book.judge_at(b, a, timestamp, arrival, Some(&only), FillMode::Tick);
                        });
                    }
                    _ => self.maker_fills(|book| book.meet_one_sided(b, a, timestamp, Some(&only))),
                }
            }
        }
        self.hold_heard(from);
    }

    /// The models' word on the order `key` that `request` just rested (`submit`'s, after its own work): a quote of
    /// the maker law is noted, and one sent on the quote clock under the latency gate goes in flight, out of the book:
    /// `true` then, and nothing more of the submit runs (it meets no standing quote). One that stays takes the in-bar
    /// rules' word last (`client/in_bar.rs`'s `in_bar_submitted`), which may move it in the book.
    #[cold]
    #[inline(never)]
    pub(super) fn terms_submitted(&mut self, key: u64, request: &OrderRequest) -> bool {
        self.note_quote(key, request);
        if self.hold_order(key, request) {
            return true;
        }
        if self.terms.as_ref().is_some_and(|t| t.in_bar.is_some()) {
            self.in_bar_submitted(key, request);
        }
        false
    }

    /// The rest of `submit` for a book given opt-in terms, the order `key` just rested (`submit`'s door, so the plain
    /// book's meet carries none of this): the models' word on it ([`Self::terms_submitted`]), then, unless the latency
    /// gate took it in flight, `submit`'s meet of the standing quote, by the tick law where the book options are on
    /// (`client/book_fill.rs`'s `quote_book`), as a quote judges.
    #[cold]
    #[inline(never)]
    pub(super) fn submit_with_terms(&mut self, key: u64, request: &OrderRequest) {
        if self.terms_submitted(key, request) {
            return;
        }
        if self.quoted()
            && !self.held_for_close
            && let Some((bid, ask, at)) = self.quote
        {
            let at = at.max(request.timestamp);
            let order = [key];
            match (bid, ask) {
                (Some(bid), Some(ask)) => {
                    let arrival = self.last_taker();
                    if self.book_options() {
                        self.quote_book(bid, ask, at, arrival, Some(&order));
                    } else {
                        self.judge_at(bid, ask, at, arrival, Some(&order), FillMode::Tick);
                    }
                }
                _ => self.meet_one_sided(bid, ask, at, Some(&order)),
            }
        }
    }

    /// The core's number or the name of the order a door names, as the book holds it, resting or in flight: its key.
    pub(super) fn key_named(
        &self,
        name: OrderIdKey,
        number: Option<vike_execution::OrderCoreId>,
    ) -> Option<u64> {
        let rests = |e: &(u64, OrderIdKey, Option<vike_execution::OrderCoreId>)| match number {
            Some(n) if e.2.is_some() => e.2 == Some(n),
            _ => e.1 == name,
        };
        let resting = self.ids.iter().find(|e| rests(&(e.0, e.1, e.2))).map(|e| e.0);
        resting.or_else(|| self.flying_key(|e| rests(e)))
    }
}
