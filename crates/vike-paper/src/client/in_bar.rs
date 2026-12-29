//! The simulator's in-bar rules the paper book applies (decision 0327): the PATH WALK
//! (`vike_model::InBarRules::path_walk`, [`ExecutionClientPaper::with_path_walk`]) and the rules that order the book
//! the bars meet ([`ExecutionClientPaper::with_in_bar`]: the price order with its ties rule, the queue order, the
//! committed stops, the trail from a fill), each by the one law of `vike_fills::in_bar`.
//!
//! A bar of the bar clock is judged on its four stretches in turn (`vike_fills::bar_walk::walk_of`, the simulator's
//! own walk: the open, the nearer extreme, the farther extreme, the close), each stamped with the bar's time, carrying
//! its volume (the volume cap reads each stretch's, as the simulator's granular lane does) and keeping the bar's
//! symbol; with quote sides each side's bar is walked so too, stretch for stretch. The resting orders therefore fill
//! in the order the path reaches them, where the one bar's pass resolves them adverse-first, and
//! `crates/vike-simulator/tests/r7_gate.rs` holds the two equal under the rule.
//!
//! **The book's order** (`with_in_bar`). As a bar arrives, before its pass, the book is put in the price order
//! (`vike_fills::in_bar::price_order`) and the lone exit stops its open gaps through are committed
//! (`vike_fills::in_bar::committed_stops`): the simulator's `after_decide` after the strategy decided on the bar
//! before, over the same book (the core places nothing between that decision and this bar). On a walked bar each
//! stretch is then cut at every level resting (`vike_fills::in_bar::cut_levels`, `vike_fills::bar_walk::cut_at`),
//! and under the price or the queue order each piece's fired orders fill in the book's order, the order-list entries
//! by the path (`judge`'s `ORDERED`), as the simulator's walked bar dispatches them; a bar not walked is one stretch,
//! judged whole by the pass law, as the simulator's is. A new order joins the book where the queue order puts it
//! (`vike_fills::in_bar::queue_at`, an if-touched exit leg ahead of its exit's limit), and a trailing order placed in a
//! fill's hook waits for its activation under the trail from a fill (`vike_fills::in_bar::trail_from_fill`). The
//! exit an order is a leg of and the fill whose hook placed it are the core's facts
//! (`vike_execution::ExecutionClient::in_bar_facts`, which a book given a rule asks for).
//!
//! ⚠ **Declared residuals:** under the walk alone (and under the committed stops or the trail from a fill without the
//! price or the queue order) orders that trigger on ONE stretch together are resolved by this book's pass law
//! (`judge`'s adverse-first resolution with the bracket cap), where the simulator's walk dispatches them in its book's
//! order. A stretch is a straight move, so the two legs of one exit (a stop below, a target above) never trigger on
//! one; two orders of one side can, and their fills may then come in another order. The core hands a fill's hook its
//! fill after the bar's pass, so what the hook places meets the book from the next bar, where the simulator's walk
//! meets it at the next point of the same bar. A reduce-only order left no room ends `CancelCause::ReduceOnly` here
//! and is dropped there. The daemon refuses every rule but the walk by name (`vike_model::PAPER_EXCHANGE_KEYS`): only
//! a backtest on the core hands them (`crate::exchange_terms`). A quote and a close (`fill_at_close`) are one price
//! each, walked by nothing. An order the latency gate takes in flight at its submit (`client/latency.rs`'s
//! `hold_order`) skips the rules' word; the gate holds only on a tick replay's quote clock, and a profile stating a
//! latency beside a rule does not load, the rules being a bar replay's
//! (`crates/vike-backtest/tests/events_core/in_bar.rs`), so no book given a rule holds one.

use vike_marketdata::{Bar, BarSides};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{FillMode, InBarExit, InBarOrderFacts, InBarRules, OrderRequest, OrderResting};

use super::ExecutionClientPaper;

/// The in-bar rules a book was given beyond the walk ([`ExecutionClientPaper::with_in_bar`]) and the core's facts
/// they read.
pub(super) struct InBarBook {
    rules: InBarRules,
    /// `(qid, exit)`: each resting leg of an exit, by the exit the core told (`InBarOrderFacts::exit`); a leg that
    /// left the book leaves the list at the next bar.
    exits: Vec<(u64, InBarExit)>,
    /// The facts told for the order the core submits next, until that submit claims them; another submit, or the
    /// next bar, drops them (the trait's doc: a fact is never kept waiting for its order).
    told: Option<(OrderIdKey, InBarOrderFacts)>,
}

impl InBarBook {
    pub(super) fn new(rules: InBarRules) -> Self {
        InBarBook { rules, exits: Vec::new(), told: None }
    }

    /// The exit the order `qid` is a leg of.
    fn exit_of(&self, qid: u64) -> Option<InBarExit> {
        self.exits.iter().find(|(q, _)| *q == qid).map(|&(_, e)| e)
    }
}

impl ExecutionClientPaper {
    /// The bar clock's pass over the resting book: on the bar's walk when [`ExecutionClientPaper::with_path_walk`]
    /// armed it, the book first ordered when [`ExecutionClientPaper::with_in_bar`] gave a rule, else on the whole bar
    /// (`judge::<false, true, false>`, the bar pass). Asked only behind `on_bar_eager`'s terms door
    /// (`on_bar_body::<true, true, true>`): a plain book's bar pass calls `judge` itself and tests nothing for these.
    #[inline]
    pub(super) fn judge_bar(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        arrival: Option<(f64, f64)>,
    ) {
        if self.terms.as_ref().is_some_and(|t| t.path_walk || t.in_bar.is_some()) {
            self.judge_in_bar(bar, sides, arrival);
        } else {
            self.judge::<false, true, false>(bar, sides, arrival, None, FillMode::NextOpen);
        }
    }

    /// [`Self::judge_bar`] of a book given the walk or an in-bar rule: the book ordered as `bar` arrives
    /// ([`Self::order_book_in_bar`]), then the bar judged on its walk, cut at the price order's levels and filled in
    /// the book's order under the price or the queue order, or, not walked, whole. How often: every bar of such a
    /// book; never on another.
    #[cold]
    #[inline(never)]
    fn judge_in_bar(&mut self, bar: &Bar, sides: Option<&BarSides>, arrival: Option<(f64, f64)>) {
        let walk = self.terms.as_ref().is_some_and(|t| t.path_walk);
        let (ordered, cuts) = self.order_book_in_bar(bar.open);
        if !walk {
            self.judge::<false, true, false>(bar, sides, arrival, None, FillMode::NextOpen);
        } else if ordered {
            self.judge_walk::<true>(bar, sides, arrival, &cuts);
        } else {
            self.judge_walk::<false>(bar, sides, arrival, &cuts);
        }
    }

    /// The book as a bar opening at `open` meets it, under the rules given ([`Self::with_in_bar`]; nothing without
    /// one): a told fact no submit claimed dropped, the legs that left the book forgotten, the book put in the price
    /// order, the lone exit stops the open gaps through committed (each no longer reduce-only), in the simulator's
    /// order. Answers whether the pass fills in the book's order (the price or the queue order) and the levels the walk
    /// is cut at (the price order's). How often: once per bar of a book given the walk or an in-bar rule.
    fn order_book_in_bar(&mut self, open: f64) -> (bool, Vec<f64>) {
        if self.terms.as_ref().is_none_or(|t| t.in_bar.is_none()) {
            return (false, Vec::new());
        }
        let quotes = self.resting_quotes();
        let is_quote = |q: u64| quotes.contains(&q);
        let pending = &self.pending;
        let Some(book) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.in_bar.as_mut())
        else {
            return (false, Vec::new());
        };
        book.told = None;
        book.exits.retain(|(q, _)| pending.iter().any(|o| o.qid == *q));
        let book = &*book;
        let rules = book.rules;
        let exit_of = |q: u64| book.exit_of(q);
        let ranked = rules.price_order.then(|| {
            vike_fills::in_bar::price_order(
                pending,
                exit_of,
                is_quote,
                rules.ties_in_placement_order,
            )
        });
        let committed = if rules.committed_stops {
            vike_fills::in_bar::committed_stops(pending, open, exit_of)
        } else {
            Vec::new()
        };
        let cuts = if rules.price_order {
            vike_fills::in_bar::cut_levels(pending, is_quote)
        } else {
            Vec::new()
        };
        if ranked.is_some() || !committed.is_empty() {
            let book = self.pending.edit(&mut self.busy);
            if let Some(ranked) = ranked {
                let mut slots: Vec<Option<OrderResting>> =
                    std::mem::take(book).into_iter().map(Some).collect();
                *book = ranked.iter().filter_map(|&k| slots[k].take()).collect();
            }
            for o in book.iter_mut().filter(|o| committed.contains(&o.qid)) {
                o.reduce_only = false;
            }
        }
        (rules.price_order || rules.queue_order, cuts)
    }

    /// The resting book judged on each stretch of `bar`'s walk in turn (the module doc), each of `sides` walked
    /// alongside, each stretch cut at `cuts` first (`vike_fills::bar_walk::cut_at`, the price order's levels; none
    /// cut nothing). `ORDERED`: each piece's fired orders fill in the book's order (`judge`'s). `arrival` is what the
    /// market offered before `bar`, the same for every stretch.
    fn judge_walk<const ORDERED: bool>(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        arrival: Option<(f64, f64)>,
        cuts: &[f64],
    ) {
        let ts = bar.timestamp;
        let own = |stretch: Bar| Bar { symbol: bar.symbol, ..stretch };
        let walk = vike_fills::bar_walk::walk_of(bar, ts).map(own);
        let side_walks = sides.map(|s| {
            (vike_fills::bar_walk::walk_of(&s.bid, ts), vike_fills::bar_walk::walk_of(&s.ask, ts))
        });
        for (k, stretch) in walk.iter().enumerate() {
            let stretch_sides = side_walks
                .as_ref()
                .map(|(bid, ask)| BarSides { bid: bid[k].clone(), ask: ask[k].clone() });
            // shortcut: a bar carrying quote sides is walked uncut (each side would be cut where its own path meets
            // the levels); cut the sides too once a run on the core reads sided bars under the price order
            if cuts.is_empty() || stretch_sides.is_some() {
                self.judge::<false, true, ORDERED>(
                    stretch,
                    stretch_sides.as_ref(),
                    arrival,
                    None,
                    FillMode::NextOpen,
                );
                continue;
            }
            for piece in vike_fills::bar_walk::cut_at(stretch, cuts) {
                let piece = own(piece);
                self.judge::<false, true, ORDERED>(&piece, None, arrival, None, FillMode::NextOpen);
            }
        }
    }

    /// The core's facts for the order `order` it submits next (`ExecutionClient::in_bar_facts`), kept until that
    /// submit claims them; a book given no in-bar rule keeps nothing. How often: once per order with a fact, on a core
    /// whose book asked (`ExecutionClient::wants_in_bar_facts`).
    pub(super) fn in_bar_told(&mut self, order: OrderIdKey, facts: InBarOrderFacts) {
        let Some(book) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.in_bar.as_mut())
        else {
            return;
        };
        book.told = Some((order, facts));
    }

    /// The rules' word on the order `key` that `request` just rested, the book's last (`terms_submitted`, once the
    /// latency gate left it): the core's facts for it claimed (any other told fact dropped), its exit kept, a trailing
    /// order placed in a fill's hook left to wait for its activation (`trail_from_fill`), and, under the queue order,
    /// the order moved where that order puts it, an if-touched exit leg ahead of its exit's limit. How often: once per
    /// submit of a book given an in-bar rule; never on another book.
    #[cold]
    #[inline(never)]
    pub(super) fn in_bar_submitted(&mut self, key: u64, request: &OrderRequest) {
        let Some(book) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.in_bar.as_mut())
        else {
            return;
        };
        let told = book.told.take().filter(|(order, _)| *order == request.order_client_id);
        let facts = told.map(|(_, facts)| facts).unwrap_or_default();
        if let Some(exit) = facts.exit {
            book.exits.push((key, exit));
        }
        let rules = book.rules;
        let Some(at) = self.pending.len().checked_sub(1).filter(|&at| self.pending[at].qid == key)
        else {
            return;
        };
        let resting = &self.pending[at];
        if rules.trail_from_fill
            && request.order_type.is_trailing()
            && vike_fills::in_bar::trail_from_fill(resting.activation, facts.delivered_at)
        {
            self.pending.edit(&mut self.busy)[at].extreme = None;
        }
        if !rules.queue_order {
            return;
        }
        let quotes = self.resting_quotes();
        if quotes.contains(&key) {
            return;
        }
        let is_quote = |q: u64| quotes.contains(&q);
        let to = vike_fills::in_bar::queue_at(
            &self.pending[..at],
            &self.pending[at],
            facts.delivered_at,
            is_quote,
        );
        self.move_resting(at, to);
        let ahead = facts.exit.and_then(|exit| {
            let book = self.terms.as_ref()?.in_bar.as_ref()?;
            vike_fills::in_bar::exit_leg_ahead(&self.pending, to, exit, |q| book.exit_of(q))
        });
        if let Some(ahead) = ahead {
            self.move_resting(to, ahead);
        }
    }

    /// The resting order at `from` moved to `to`, ahead of it; nothing when `to` is not ahead.
    fn move_resting(&mut self, from: usize, to: usize) {
        if to < from {
            let book = self.pending.edit(&mut self.busy);
            let order = book.remove(from);
            book.insert(to, order);
        }
    }
}
