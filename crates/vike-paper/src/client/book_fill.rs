//! **The book options**: a paper book that fills by the L2 book and models queue position, as the simulator's tick
//! replay does (`vike_simulator`'s `run_ticks` with `fill_model = "l2book"` and a `queue_model`). OPT-IN: a book given
//! neither ([`ExecutionClientPaper::with_book_walk`], [`ExecutionClientPaper::with_queue_model`]) keeps no book, judges
//! nothing on a print and fills as it always did, byte for byte; its one cost is a read of the `terms` pointer on a
//! quote that finds an order resting.
//!
//! With either option on:
//! - **The core hands the book every L2 book of its symbol** (`ExecutionClient::on_l2_book`, asked once through
//!   `ExecutionClient::takes_l2_books`), BEFORE the strategies hear it. The book keeps it (its `Arc`, no copy) and moves its
//!   queue estimates by it (`vike_fills::queue_model::QueueTracker::apply_depth`); it judges no order on it, as the
//!   simulator fills nothing on a book event.
//! - **A quote and a trade print judge every resting order** (`quote_book`, `trade_now`; the simulator fills on both),
//!   stamped with the tick's time, in `FillMode::Tick`, and a print, like a quote, is then the book's clock (its next
//!   own bar judges nothing).
//! - **The price is the simulator's tick law**: with the walk, `vike_fills::fill_model::FillModelL2Book` against the
//!   last book handed (on the tick's own bar: a quote's bid and ask at its mid, a print's price and size), which with no
//!   book yet IS the L1 quote rule; without it, the quote rule the quote clock always judged by
//!   (`vike_fills::fill_model::side_bar`), and a print's price by the bar law, as the simulator's tick tier delegates.
//! - **A resting limit waits in its queue** (`vike_fills::queue_model::queues`): seeded at the back of its level the
//!   first time a tick judges it (the level's size in the last book, else the seed depth), moved by every book, and,
//!   once the price law says it may fill, judged by the ONE gate (`vike_fills::queue_model::queue_gate`): a strict cross
//!   fills it whole, a print at its price fills only the excess past the front (a PARTIAL fill; the rest rests on; a
//!   reduce-only one's at most the position it reduces, R33, as a whole fill's), a quote touch only once the front is
//!   clear. A modify that raises its size joins the back again (`modify.rs`), as the
//!   simulator's new identity does.
//!
//! `crates/vike-simulator/tests/r7_gate.rs`'s tick rows hold the fills bit for bit against the simulator.
//!
//! What is NOT the simulator's (each a gap the r7 rows do not reach): the bookless seed reads no quote size (the
//! hook carries none, so it is the seed depth); a feed gap is never seen (the core hands the next whole book, which
//! moves the queue as a depth change, where the simulator drops its book and re-anchors with the min-clamp); and the
//! simulator's minimum hold gates only its optimistic maker quotes, which no paper order is.

use std::sync::Arc;

use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_fills::fill_model::{FillModel, FillModelBar, FillModelL2Book};
use vike_fills::fill_resolution::closed_or_turned;
use vike_fills::queue_model::{QueueModelKind, QueueTick, QueueTracker, QueueVerdict, queue_gate};
use vike_marketdata::{Bar, BarSides, L2Book};
use vike_model::events::CancelCause;
use vike_model::{ContractValue, FillMode, OrderResting};

use super::ExecutionClientPaper;
use super::watched::BUSY_QUOTED;

/// The book options' state, behind the book's one `terms` pointer (`PaperTerms::book`).
pub(super) struct BookFill {
    /// Walk the last book for the price ([`ExecutionClientPaper::with_book_walk`]), else the quote rule.
    walk: bool,
    /// The queue model's estimates for the book's one symbol (slot 0), `None` without one
    /// ([`ExecutionClientPaper::with_queue_model`]).
    queue: Option<QueueTracker>,
    /// The last L2 book the core handed (`ExecutionClient::on_l2_book`), `None` before the first.
    book: Option<Arc<L2Book>>,
    /// The tick the pass in hand judges against (set by `judge_tick` before `judge::<true, true>`).
    tick: QueueTick,
    /// The queue partials of the pass in hand, `(qid, size, raw price)`, filled after it (`fill_partials`); empty
    /// between passes.
    partials: Vec<(u64, f64, f64)>,
}

impl BookFill {
    /// Whether it walks the book for the price ([`ExecutionClientPaper::with_book_walk`]).
    pub(super) fn walks(&self) -> bool {
        self.walk
    }

    /// Whether a fill on a quote is priced by WALKING a book: the walk on and a book handed (with none
    /// yet the walk is the L1 quote rule, `book_price`), the impact law's book-walk lane.
    pub(super) fn walked(&self) -> bool {
        self.walk && self.book.is_some()
    }

    /// Whether it models the queue ([`ExecutionClientPaper::with_queue_model`]).
    pub(super) fn queues(&self) -> bool {
        self.queue.is_some()
    }
}

impl Default for BookFill {
    fn default() -> Self {
        BookFill {
            walk: false,
            queue: None,
            book: None,
            tick: QueueTick::Quote { bid: f64::NAN, ask: f64::NAN },
            partials: Vec::new(),
        }
    }
}

impl ExecutionClientPaper {
    /// **Fill by walking the L2 book** (the simulator's `fill_model = "l2book"`): a taker, a marketable limit and a
    /// fired stop are priced by consuming the last book the core handed for the order's own size, a limit capped at its
    /// price, and an order the shown depth cannot cover rests (`vike_fills::fill_model::FillModelL2Book`). Turns the
    /// book options on (the module doc): quotes and prints judge by the tick law. OPT-IN, like every term.
    #[must_use]
    pub fn with_book_walk(mut self) -> Self {
        self.book_fill_mut().walk = true;
        self
    }

    /// **Model the queue position of resting limits** (the simulator's `queue_model` and `queue_seed_depth`): `kind`
    /// estimates the size ahead of each resting limit at its level, and `seed_depth` is the size ahead of one whose
    /// level no book has shown (`vike_fills::queue_model::QueueTracker`). Turns the book options on (the module doc).
    /// OPT-IN, like every term.
    #[must_use]
    pub fn with_queue_model(mut self, kind: QueueModelKind, seed_depth: f64) -> Self {
        self.book_fill_mut().queue = Some(QueueTracker::new(kind, seed_depth, 0, 1));
        self
    }

    /// The book options, made on the first builder that sets one.
    fn book_fill_mut(&mut self) -> &mut BookFill {
        self.terms_mut().book.get_or_insert_with(BookFill::default)
    }

    /// The book options, `None` while they are off.
    fn book_fill(&mut self) -> Option<&mut BookFill> {
        self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.book.as_mut())
    }

    /// Whether the book options are on: one read of the `terms` pointer on a book given no term.
    #[inline]
    pub(super) fn book_options(&self) -> bool {
        self.terms.as_ref().is_some_and(|t| t.book.is_some())
    }

    /// `on_l2_book`'s body: `book` is the depth from now on, and every queue estimate moves from what the last book showed
    /// at its level to what this one shows (`QueueTracker::pre_depth`, `QueueTracker::apply_depth`).
    #[cold]
    #[inline(never)]
    pub(super) fn keep_book(&mut self, book: &Arc<L2Book>) {
        let Some(fill) = self.book_fill() else { return };
        if let Some(tracker) = fill.queue.as_mut() {
            let pre = tracker.pre_depth(0, fill.book.as_deref());
            tracker.apply_depth(0, &pre, Some(&**book));
        }
        fill.book = Some(Arc::clone(book));
    }

    /// One QUOTE judged by the tick law (`quote_now`, and `submit`'s meet of the standing quote with `only` its order):
    /// on the quote's bar (at its mid: `vike_marketdata::quote_tick_to_bar`'s) and its one-price sides, its bid and ask.
    #[cold]
    #[inline(never)]
    pub(super) fn quote_book(
        &mut self,
        bid: f64,
        ask: f64,
        timestamp: i64,
        arrival: Option<(f64, f64)>,
        only: Option<&[u64]>,
    ) {
        let bar = vike_model::one_price_bar(timestamp, (bid + ask) / 2.0);
        let sides = BarSides {
            bid: vike_model::one_price_bar(timestamp, bid),
            ask: vike_model::one_price_bar(timestamp, ask),
        };
        self.judge_tick(&bar, Some(&sides), arrival, only, QueueTick::Quote { bid, ask });
    }

    /// One TRADE PRINT judged by the tick law (`on_tick_trade_key` of a book whose options are on): the TIF expiry, then
    /// every resting order on the print's bar (`vike_marketdata::trade_tick_to_bar`'s: its price, its size the volume).
    #[cold]
    #[inline(never)]
    pub(super) fn trade_now(&mut self, price: f64, size: f64, timestamp: i64) {
        // the print is the clock, as a quote is (`quote_now`): the next own bar judges nothing
        self.busy |= BUSY_QUOTED;
        if !self.expiry.is_empty() {
            self.expire_due(timestamp);
        }
        if self.pending.is_empty() && self.post_only_at_release.is_empty() {
            return;
        }
        let bar = Bar { volume: size, ..vike_model::one_price_bar(timestamp, price) };
        let arrival = self.last_taker();
        self.judge_tick(&bar, None, arrival, None, QueueTick::Trade { price, size });
    }

    /// The tick pass: `judge::<true, true>` on `bar`, the queue partials it left, then the queue estimates of orders that no
    /// longer rest dropped (the simulator rebuilds its states each pass from the orders it judged).
    fn judge_tick(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        arrival: Option<(f64, f64)>,
        only: Option<&[u64]>,
        tick: QueueTick,
    ) {
        if let Some(fill) = self.book_fill() {
            fill.tick = tick;
        }
        self.judge::<true, true>(bar, sides, arrival, only, FillMode::Tick);
        self.fill_partials(bar.timestamp);
        let pending = &self.pending;
        let queue = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.book.as_mut());
        if let Some(tracker) = queue.and_then(|fill| fill.queue.as_mut()) {
            tracker.symbol[0].pending.retain(|qid, _| pending.iter().any(|o| o.qid == *qid));
        }
    }

    /// `judge::<true, true>`'s price of `order` on the tick's `bar` (its side's path `path`, a quote's one-price `sides`): the
    /// book walk when it is on (`FillModelL2Book::fill_price_book_valued` at the symbol's unit, the fee's, on the quote
    /// the sides state), else the bar law on the path.
    #[inline(never)]
    pub(super) fn book_price(
        &mut self,
        order: &mut OrderResting,
        bar: &Bar,
        path: &Bar,
        sides: Option<&BarSides>,
    ) -> Option<f64> {
        if !self.terms.as_ref().and_then(|t| t.book.as_ref()).is_some_and(|b| b.walk) {
            return FillModelBar.fill_price(order, path);
        }
        let value = self.own_facts().map_or_else(ContractValue::default, |f| f.unit);
        let book =
            self.terms.as_ref().and_then(|t| t.book.as_ref()).and_then(|b| b.book.as_deref());
        let quote = sides.map(|s| (s.bid.close, s.ask.close));
        FillModelL2Book.fill_price_book_valued(order, bar, quote, book, value)
    }

    /// The queue of the resting limit `order` in the pass in hand (`judge::<true, true>`, a [`vike_fills::queue_model::queues`]
    /// kind): its entry by the one rule (`vike_fills::queue_model::QueueTrackerSymbol::entry_for`: kept while it still
    /// names this order at this level, else a fresh one at the back of its level, the last book's size there or the seed
    /// depth). With the price law's `px` it is then judged by the one gate; `true` when the order rests on (a partial's
    /// excess is filled after the pass, `fill_partials`). `false` with no queue model: the order fills as the law says.
    #[cold]
    #[inline(never)]
    pub(super) fn queue_judge(&mut self, order: &OrderResting, px: Option<f64>) -> bool {
        let Some(fill) = self.book_fill() else { return false };
        let BookFill { queue, book, tick, partials, .. } = fill;
        let Some(QueueTracker { model, symbol, seed_depth, .. }) = queue.as_mut() else {
            return false;
        };
        let Some(price) = order.price else { return false };
        let (side, qid, book) = (order.side, order.qid, book.as_deref());
        let entry = symbol[0].entry_for(model.as_ref(), *seed_depth, side, price, qid, book);
        let Some(px) = px else { return true };
        match queue_gate(model.as_ref(), &mut entry.state, *tick, order.side, price, order.size) {
            QueueVerdict::Fill => false,
            QueueVerdict::Partial(size) => {
                partials.push((order.qid, size, px));
                true
            }
            QueueVerdict::Rest => true,
        }
    }

    /// The queue partials the pass in hand left, in book order: each order fills its excess at the price the law gave
    /// it (a PARTIAL fill) and rests on at what is left, as the simulator's queued lane shrinks its remainder by what
    /// filled, its deadline kept (a `Day` or `Gtd` rest expires as the whole order would). An order a fill of this pass
    /// took off the book (an OCO sibling's) fills nothing.
    ///
    /// The reduce-only law holds here as at `judge`'s whole fills. A reduce-only partial fills at most the position it
    /// reduces, and nothing when none faces it (R33, `reduce_only_ended`; the order ends `ReduceOnly`). One that leaves
    /// nothing for its order to close (the cap bound, or it closed the position exactly) ends the order's rest at once
    /// (`retire_unfilled`, `ReduceOnly`), as `fill_many` ends a capped order's rest, so the rest never outlives its
    /// position, on a print that found the book flat too. It ends at its piece even when a later partial of the same
    /// print reopens the position, while R33b's per-print sweep below keeps that side's other exits then: the split is
    /// the per-fill judging `end_reduce_only_exits`' shortcut names as its upgrade. A print whose partials close or
    /// turn the position ends that side's resting reduce-only orders (R33b, `end_reduce_only_exits`), whatever order's
    /// partial did it, a plain one's included.
    /// shortcut: they fill after the pass's whole fills, where the simulator resolves them with those in one
    /// adverse-first pass; they part only on a tick where a partial and another order fire together.
    /// shortcut: a rest within `LOCAL_VIEW_QUANTITY_TOLERANCE` ends the order (its fill said `OrderFilled`), where the
    /// simulator keeps a rest above 1e-12 resting; dust only.
    fn fill_partials(&mut self, ts: i64) {
        let mut partials = match self.book_fill() {
            Some(fill) if !fill.partials.is_empty() => std::mem::take(&mut fill.partials),
            _ => return,
        };
        let before = self.position;
        for &(qid, size, px) in &partials {
            let Some(resting) = self.pending.iter().find(|o| o.qid == qid).cloned() else {
                continue;
            };
            let (id, number) = (self.id_of(qid), self.number_of(qid));
            let mut part = OrderResting { size, ..resting.clone() };
            if part.reduce_only && self.reduce_only_ended(&mut part, number, id, ts) {
                // ended (`ReduceOnly`, no error); it still rests, so it leaves the book here
                self.unrest_key(qid);
                continue;
            }
            let size = part.size;
            // a piece's rest rests on, so it keeps its deadline (a rest that leaves below drops it)
            self.fill_keeping_deadline(qid, |c| {
                c.emit_fill(id, number, resting.size, &part, px, (ts, FillMode::Tick));
            });
            if !self.contingency.is_empty() {
                self.apply_contingency(id, size, px, ts);
            }
            let left = resting.size - size;
            if left <= LOCAL_VIEW_QUANTITY_TOLERANCE {
                self.unrest_key(qid);
            } else if part.reduce_only && closed_or_turned(part.side, self.position) {
                // nothing is left for its rest to close: it ends here, as `fill_many` ends a capped order's rest
                self.retire_unfilled((qid, number), id, CancelCause::ReduceOnly, ts);
                self.unrest_key(qid);
            } else if let Some(o) =
                self.pending.edit(&mut self.busy).iter_mut().find(|o| o.qid == qid)
            {
                o.size = left;
            }
        }
        if self.reduce_only_rests {
            self.end_reduce_only_exits(before, ts);
        }
        // the buffer goes back, empty, so the next pass allocates nothing
        partials.clear();
        if let Some(fill) = self.book_fill() {
            fill.partials = partials;
        }
    }

    /// A modify raised the resting order `qid`'s size: it joins the back of its level again (its estimate dropped, so
    /// the next tick seeds it afresh), as the simulator gives such an order a new identity (`modify_queue_id`).
    #[cold]
    #[inline(never)]
    pub(super) fn requeue(&mut self, qid: u64) {
        let queue = self.book_fill().and_then(|fill| fill.queue.as_mut());
        if let Some(tracker) = queue {
            tracker.symbol[0].pending.shift_remove(&qid);
        }
    }
}
