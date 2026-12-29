//! The fill pass: the resting book judged on a bar, a quote, or the last bar's close or open (`judge`, the engine's
//! `fill_pending` twin), the references it reads (`last_taker`, `last_bar`) and what one pass ends: the volume
//! cap's cut, the in-pass one-cancels-other, an order left nothing to fill.

use vike_execution::ContingencyInPass;
use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_fills::fill_model::{FillModel, FillModelBar, side_bar, trailing_path_fill};
use vike_fills::fill_resolution::{
    VolumeCapRest, order_entries_by_path, resolve_intrabar_fills_path_first, volume_cap_rest,
};
use vike_fills::queue_model::queues;

use vike_marketdata::{Bar, BarSides, Symbol};
use vike_model::events::{CancelCause, Event, OrderCanceled, OrderModified, OrderTriggered};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{FillMode, OrderKind, OrderRelease, OrderResting, OrderStopAdjustTo};

use super::exec::post_only_cross;
use super::watched::{BUSY_KIND_LISTS, BUSY_KIND_RESTING, BUSY_QUOTED, BUSY_TERMS};
use super::{ExecutionClientPaper, LastBar, LegMark, taker_of};
use crate::refusals::{RefusalPaperOrder, refusal_error};

/// One fill the volume cap cut (`ExecutionClientPaper::fill_volume_capped`): the order's size before this pass
/// (`requested`, the size it rests again at when the cap holds it whole), the size the cap allows, the raw price and
/// the stamp with the fill's mode (`emit_fill`'s). Scalars only, so `judge`'s frame carries no order for it (F0).
struct CappedFill {
    requested: f64,
    allowed: f64,
    px: f64,
    at: (i64, FillMode),
}

/// What a fill pass did with one resting order (`ExecutionClientPaper::judge_order`).
#[derive(Clone, Copy)]
enum Judged {
    /// It rests on, where it lies.
    Rests,
    /// It fired at this raw price; the pass fills it.
    Fired(f64),
    /// It ended at its release, already said (a crossing post-only order).
    Ended,
}

/// **The take law of one bar** (MOM-6), the single orders' and the combos' alike: whether an order of `takes` (the core's
/// clock as the book took each) was taken at or after `close`, the close of the bar opened at `open`, so takes no part
/// in it; each one whose take is at or past `close` is held. A take inside the bar shows the core's clock is the bars'
/// (`agrees`, learned here and kept); until one has, no take holds anything, so history replayed through a live core
/// on the wall clock (the r7 gate) fills as a backtest does. How often: once per own bar opened before the newest
/// take (`ExecutionClientPaper::hold_taken_after_close`), and once per combo pass the core said a close for
/// (`ExecutionClientPaper::fill_combos`, a bar while a combo rests); never on a plain book's bar.
pub(super) fn takes_after_close(
    agrees: &mut bool,
    open: i64,
    close: i64,
    mut takes: impl Iterator<Item = i64> + Clone,
) -> bool {
    *agrees = *agrees || takes.clone().any(|t| t > open && t < close);
    *agrees && takes.any(|t| t >= close)
}

impl ExecutionClientPaper {
    /// `on_bar_sides`' EAGER branch (its doc): every bar but an idle book's own plain one, `own_bar` whether `bar` is
    /// this book's own symbol's. Out of line, so the idle bar's caller pays none of this body's frame (F0).
    #[inline(never)]
    pub(crate) fn on_bar_eager(&mut self, bar: &Bar, sides: Option<&BarSides>, own_bar: bool) {
        // a book given a term its bars work by (`BUSY_TERMS`), or a rare order kind may rest on (in a kind list, or in
        // `pending` itself), leaves the plain body here, so every other book's body asks the idle word's three bits,
        // in this one test, for them all; the facts of a book's money alone (a converted symbol's quote) set none
        if self.busy & (BUSY_TERMS | BUSY_KIND_LISTS | BUSY_KIND_RESTING) != 0 {
            // the terms' body with their steps (`on_bar_with_terms`)
            if self.busy & BUSY_TERMS != 0 {
                self.on_bar_with_terms(bar, sides, own_bar);
                return;
            }
            // in a kind list: the same body with the four lists' steps (`on_bar_with_kind_lists`)
            if self.busy & BUSY_KIND_LISTS != 0 {
                self.on_bar_with_kind_lists(bar, sides, own_bar);
                return;
            }
            debug_assert!(
                self.kind_lists_empty(),
                "the kind bit says empty while a kind list holds something"
            );
            // in `pending` alone (a stop, a trailing order): the list-free body with the pass's kind tests, IN LINE
            // as it ran before the pass had a plain copy. Behind the cold door each such bar paid for the call, the
            // four list steps and the two clears (F0 on the CI box, 2026-12-25: `sampled-core 100000 group` and `exits`
            // +14 instr/bar). The bar that leaves nothing resting drops the bit
            self.on_bar_body::<false, false, true>(bar, sides, own_bar);
            if self.pending.is_empty() {
                self.busy &= !BUSY_KIND_RESTING;
            }
            return;
        }
        debug_assert!(
            self.kind_lists_empty(),
            "the kind bit says empty while a kind list holds something"
        );
        self.on_bar_body::<false, false, false>(bar, sides, own_bar);
    }

    /// [`Self::on_bar_eager`] of a book given opt-in terms its bars work by (`BUSY_TERMS`): the body with `note_bar`
    /// and the path walk's pass (`client/in_bar.rs`'s `judge_bar`). How often: every bar of such a book (it never
    /// idles); never on a plain book's, nor on one told only the facts of its money (a converted symbol's quote).
    #[cold]
    #[inline(never)]
    fn on_bar_with_terms(&mut self, bar: &Bar, sides: Option<&BarSides>, own_bar: bool) {
        self.on_bar_body::<true, true, true>(bar, sides, own_bar);
    }

    /// [`Self::on_bar_eager`] of a book whose kind lists may hold something (`BUSY_KIND_LISTS`): the body with the
    /// deadlines' sweep, the combo marks, the held post-only orders, the combo book and the pass's kind tests
    /// (`Self::judge_order`). The bar that leaves nothing a bit stands for drops it, so a book that never idles
    /// leaves this body again: for the plain one, or, while an order of a kind still rests (`BUSY_KIND_RESTING`),
    /// for the list-free body with the kind tests, which `on_bar_eager` runs in line. How often: every eager bar from
    /// the first timed, combo or released post-only order to the bar that leaves the four lists empty, or the book's
    /// next idle bar; never on a book of market, `Gtc` limit and `Gtc` stop orders, whatever is cancelled on it
    /// (`Watched::edit_held`).
    #[cold]
    #[inline(never)]
    fn on_bar_with_kind_lists(&mut self, bar: &Bar, sides: Option<&BarSides>, own_bar: bool) {
        self.on_bar_body::<false, true, true>(bar, sides, own_bar);
        if self.pending.is_empty() {
            self.busy &= !BUSY_KIND_RESTING;
        }
        if self.kind_lists_empty() {
            self.busy &= !BUSY_KIND_LISTS;
        }
    }

    /// [`Self::on_bar_eager`]'s body; `TERMS` whether the book holds opt-in terms its bars work by (the door asked
    /// `BUSY_TERMS`), so the plain body compiles neither `note_bar` nor the path walk's test; `KIND_LISTS` whether a kind list may hold something
    /// (the door asked `BUSY_KIND_LISTS`), so a list-free body compiles no test of the four; `KIND_ORDERS` whether an
    /// order of a kind may rest (the door asked `BUSY_KIND_RESTING`), handed to the pass (`Self::judge`'s), so the
    /// plain body's pass compiles none of the kind tests. The kind lists' steps need the pass's kind tests (a held
    /// post-only order is one), so `KIND_LISTS` without `KIND_ORDERS` does not compile.
    #[inline]
    fn on_bar_body<const TERMS: bool, const KIND_LISTS: bool, const KIND_ORDERS: bool>(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        own_bar: bool,
    ) {
        const { assert!(KIND_ORDERS || !KIND_LISTS, "the kind lists' body needs the pass's kind tests") };
        let quoted = self.quoted();
        // every write below lands on the references themselves, so a kept bar's are made first: here in a body whose
        // steps before the writes may read them. The list-free body has no such step: it makes them in the arm that
        // writes one (below), and its own unquoted bar, which writes both, drops the kept bar unmade, its arrival read
        // by the readers' own formula (`last_taker`): the same bits, and ~20 instr less a bar after an idle one (F0)
        let list_free = !TERMS && !KIND_LISTS;
        if !list_free {
            self.settle_kept();
        }
        // simulated time advanced to `bar.ts` — retire any resting order whose TIF deadline has
        // passed BEFORE filling (an expired order must not fill on the bar that expires it).
        // No-op unless an expiring-TIF order is resting, asked here so an empty book calls nothing.
        if KIND_LISTS && !self.expiry.is_empty() {
            self.expire_due(bar.timestamp);
        }
        // the impact model's market context, kept before any fill of this bar is priced (a symbol-less
        // bar is this book's own), and the volume cap's last volume; nothing without either (`note_bar`)
        if TERMS {
            self.note_bar(bar, sides);
        }
        // what the market offered as this bar arrived: a held post-only order released on it is
        // judged against this, the reference its submit would have met at that moment.
        let arrival = self.last_taker();
        // Record this bar as the mark for its symbol — ONLY while a combo is resting, so a plain
        // run neither allocates nor changes behavior. A symbol-less bar marks this book's own
        // symbol (the single-book compatibility case `ExecutionClientPaperMulti::on_bar` relies on).
        if KIND_LISTS && !self.combos.is_empty() {
            self.mark_combo_leg(bar, sides);
        }
        if own_bar && !quoted {
            // an order taken after this bar opened may have been taken after it closed (the one compare a bar makes
            // for it): the rest of the bar is the cold door's, which holds such an order first. Asked before the bar
            // becomes the last, whose step from the one before it reads. The door is the arm's tail: the hold called
            // here and returned from gave every eager bar a stack frame (F0 of #5017: +16 instr a bar)
            if bar.timestamp < self.taken_last {
                self.on_bar_after_take::<TERMS, KIND_LISTS, KIND_ORDERS>(bar, sides);
                return;
            }
            if list_free {
                self.kept = None;
            }
            // what the market offers now on the book's own symbol — the one reference a post-only `submit` is judged
            // against; a combo leg's bar on this book never moves it
            self.last_taker = Some(taker_of(bar, sides));
            self.last_bar = Some(LastBar::of(bar, sides));
            self.on_bar_pass::<TERMS, KIND_LISTS, KIND_ORDERS>(bar, sides, arrival);
        } else {
            if list_free {
                self.settle_kept();
            }
            // a quoted own bar keeps the quote's reference, judges no order (its path holds prices from before them)
            // and ends the quote clock's hold on the book; the bit is cleared here, where it is set, so an unquoted
            // bar writes nothing for it (F0)
            if own_bar {
                self.busy &= !BUSY_QUOTED;
                self.last_bar = Some(LastBar::of(bar, sides));
            }
        }
        self.on_bar_combos::<KIND_LISTS>(bar);
    }

    /// The rest of [`Self::on_bar_body`]'s own unquoted bar opened before the newest take (`taken_last`): the orders
    /// taken after it closed held (`hold_taken_after_close`), then its references and its pass as every bar's. The
    /// arrival is read again: nothing between the body's read and its door writes the post-only reference. How often:
    /// once per own bar that opened before the newest take, the first bar after each order a live core takes; never
    /// in a backtest.
    #[cold]
    #[inline(never)]
    fn on_bar_after_take<const TERMS: bool, const KIND_LISTS: bool, const KIND_ORDERS: bool>(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
    ) {
        // the list-free body left a kept bar unmade: the hold reads the last bar's field
        self.settle_kept();
        let arrival = self.last_taker();
        self.hold_taken_after_close(bar, sides);
        self.last_taker = Some(taker_of(bar, sides));
        self.last_bar = Some(LastBar::of(bar, sides));
        self.on_bar_pass::<TERMS, KIND_LISTS, KIND_ORDERS>(bar, sides, arrival);
        self.on_bar_combos::<KIND_LISTS>(bar);
    }

    /// [`Self::on_bar_body`]'s pass over the book on its own unquoted bar, once the bar's references are written (a
    /// combo leg's bar's prices are not the book's own orders'; a quoted bar's path holds prices from before them).
    #[inline]
    fn on_bar_pass<const TERMS: bool, const KIND_LISTS: bool, const KIND_ORDERS: bool>(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        arrival: Option<(f64, f64)>,
    ) {
        // a book with nothing resting and no held post-only order judges nothing (`judge` would only clear an empty
        // list), so the list body does not call the pass; a list-free body calls it, whose own first test is that
        // emptiness: the bar's test of it cost every eager bar 1-2 instr, and a list-free eager bar rests something
        // all but always (F0)
        if !KIND_LISTS || !(self.pending.is_empty() && self.post_only_at_release.is_empty()) {
            if TERMS {
                self.judge_bar(bar, sides, arrival);
            } else {
                self.judge::<false, KIND_ORDERS, false>(
                    bar,
                    sides,
                    arrival,
                    None,
                    FillMode::NextOpen,
                );
            }
        }
    }

    /// [`Self::on_bar_body`]'s combo book, AFTER the single-symbol pass — so the existing path is untouched. With no
    /// combo resting and no leg mark kept it would only find that (`fill_combos`' early return), so it is not called.
    #[inline]
    fn on_bar_combos<const KIND_LISTS: bool>(&mut self, bar: &Bar) {
        if KIND_LISTS && !(self.combos.is_empty() && self.leg_marks.is_empty()) {
            self.fill_combos(bar.timestamp);
        }
    }

    /// The resting orders `keys` (their `qid`s) judged at the close of the last bar ([`ExecutionClient::fill_at_close`]'s
    /// doc); nothing before the first bar. A TRIGGER order among them (`close_waits`, which `submit` fills) is left
    /// resting: the core judges its arm from the next price, never at the close it was placed at, so one the close is
    /// already past meets the next quote (R22). A close no trigger order reached pays one emptiness test for it.
    pub(super) fn fill_keys_at_close(&mut self, keys: &[u64], bar_width_ms: i64) {
        let Some(LastBar { close: (buy, sell), window_start: start, .. }) = self.last_bar() else {
            return;
        };
        let kept: Vec<u64>;
        let keys = if self.close_waits.is_empty() {
            keys
        } else {
            let waits = std::mem::take(&mut self.close_waits);
            kept = keys.iter().copied().filter(|k| !waits.contains(k)).collect();
            &kept
        };
        let arrival = self.last_taker();
        let stamp = vike_marketdata::interval::bar_close(start, bar_width_ms);
        self.judge_at(sell, buy, stamp, arrival, Some(keys), FillMode::Close);
    }

    /// Queue `event` about the order the core numbered `number` by that number, or, with none, as [`Self::emit`] does.
    pub(super) fn emit_as(&mut self, event: Event, number: Option<vike_execution::OrderCoreId>) {
        match number {
            Some(_) => self.emit_numbered(event, number),
            None => self.emit(event),
        }
    }

    /// One QUOTE of this book's own symbol, its door's body ([`ExecutionClient::on_tick_quote_key`]'s doc): the standing
    /// quote, the TIF expiry, then every resting order judged on it. A book with nothing resting and no held
    /// post-only order judges nothing (`judge` would only clear that empty list, `on_bar_sides`' own gate), so it
    /// is not called, nor is it on the plain door for a quote that reaches no resting order's level
    /// (`client/reach.rs`), which the pass would leave as it was. `#[inline]`: a paper node's tick lane calls it per
    /// quote.
    #[inline]
    pub(crate) fn quote_now(&mut self, bid: f64, ask: f64, timestamp: i64) {
        // a book that may hold a timed order or holds a term its quotes work by takes the cold door: one byte, read
        // where the body read `expiry` before (`quote_cold`), so the plain book pays nothing per quote for the terms
        // (F0)
        if self.quote_cold {
            self.quote_cold_door(bid, ask, timestamp);
            return;
        }
        self.quote_judges::<false>(bid, ask, timestamp, None);
    }

    /// [`Self::quote_now`]'s door while `quote_cold`: the opt-in terms' (`client/models.rs`, which judge by the same
    /// body) for a book given a term its quotes work by (`BUSY_TERMS`), else the body with its TIF expiry. The flag
    /// drops once neither is left.
    #[cold]
    #[inline(never)]
    fn quote_cold_door(&mut self, bid: f64, ask: f64, timestamp: i64) {
        if self.busy & BUSY_TERMS != 0 {
            self.quote_with_terms(bid, ask, timestamp);
            return;
        }
        if self.expiry.is_empty() {
            self.quote_cold = false;
        }
        self.quote_judges::<true>(bid, ask, timestamp, None);
    }

    /// [`Self::quote_now`]'s body: every resting order, or only those whose key `only` holds, judged on the quote.
    /// `COLD`: called from the cold door (`quote_cold`), the one caller that may hold a timed order or a term; the
    /// plain door's body compiles neither the expiry test nor the book options' (`client/book_fill.rs`), and asks the
    /// quote reach (`client/reach.rs`) before the pass, which the cold door judges on every quote.
    /// `inline(always)`: `quote_now` keeps the one frame its body was before the exchange models' cold door split it
    /// out (`only` folds to `None` there), F0 tick-core 1M/0 -2.00 instr/quote against main (batch #4416, `quote_cold`).
    #[inline(always)]
    pub(super) fn quote_judges<const COLD: bool>(
        &mut self,
        bid: f64,
        ask: f64,
        timestamp: i64,
        only: Option<&[u64]>,
    ) {
        let side = |px: f64| (px.is_finite() && px > 0.0).then_some(px);
        let (bid, ask) = (side(bid), side(ask));
        self.quote = Some((bid, ask, timestamp));
        self.busy |= BUSY_QUOTED;
        // asked here, as `on_bar_sides` asks, so a book with no timed order calls nothing
        if COLD && !self.expiry.is_empty() {
            self.expire_due(timestamp);
        }
        let (Some(bid), Some(ask)) = (bid, ask) else {
            self.meet_one_sided(bid, ask, timestamp, only);
            return;
        };
        // what the market offers now (the post-only reference), all a book with nothing to judge takes
        if self.pending.is_empty() && self.post_only_at_release.is_empty() {
            self.last_taker = Some((ask, bid));
            return;
        }
        // the plain door asks the quote reach before the pass, out of this frame (F0)
        if !COLD {
            self.quote_reached(bid, ask, timestamp, only);
            return;
        }
        // what the market offered before this quote, read where it is judged against
        let arrival = self.last_taker();
        self.last_taker = Some((ask, bid));
        // a book with its book options on judges by the tick law (`client/book_fill.rs`): asked only behind the cold
        // door, as only a book with terms has them
        if self.book_options() {
            self.quote_book(bid, ask, timestamp, arrival, only);
            return;
        }
        self.judge_at(bid, ask, timestamp, arrival, only, FillMode::Tick);
    }

    /// [`Self::quote_judges`]' two-sided quote on the plain door, a book resting something: the pass only when the
    /// quote reaches a resting order's level (`client/reach.rs`), since on any other it would move nothing, and what
    /// the market offers now (the post-only reference) either way. Out of line, so the quote of an empty book keeps
    /// the frame it had (F0).
    #[inline(never)]
    fn quote_reached(&mut self, bid: f64, ask: f64, timestamp: i64, only: Option<&[u64]>) {
        if !self.quote_moves(bid, ask) {
            self.last_taker = Some((ask, bid));
            return;
        }
        // what the market offered before this quote, read where it is judged against
        let arrival = self.last_taker();
        self.last_taker = Some((ask, bid));
        self.judge_at(bid, ask, timestamp, arrival, only, FillMode::Tick);
    }

    /// What the other side of the market offered at the last bar or quote this book saw (the `last_taker` field's
    /// doc): the field once a quote or an eager write set it, else the kept bar's ([`KeptBar`]), made here by the
    /// eager branch's own formula. Every reader asks this, never the field.
    pub(super) fn last_taker(&self) -> Option<(f64, f64)> {
        self.last_taker.or_else(|| self.kept.map(|kept| taker_of(&kept.bar(), None)))
    }

    /// The last bar of this book's own symbol ([`LastBar`]): the kept bar's while one is kept ([`KeptBar`]), made here
    /// by the eager branch's own formula, else the one the eager branch wrote. Every reader asks this, never the field.
    pub(super) fn last_bar(&self) -> Option<LastBar> {
        match self.kept {
            Some(kept) => Some(LastBar::of(&kept.bar(), None)),
            None => self.last_bar,
        }
    }

    /// A kept bar's references written down, as its readers make them (`Self::last_taker`, `Self::last_bar`), before
    /// `on_bar_sides`' eager branch writes over them: a quote's taker that came after the kept bar stays.
    fn settle_kept(&mut self) {
        if self.kept.is_some() {
            self.last_taker = self.last_taker();
            self.last_bar = self.last_bar();
            self.kept = None;
        }
    }

    /// **An order the core took after `bar` closed, by its clock, takes no part in it** (MOM-6): a bar handed after the
    /// take (a bars fill after a reconnect, a late bar) holds prices from before such an order. Its take is in `ids`;
    /// its release is raised past the bar's stamp, as `submit` raises it to the closed bars (`bars_closed`), so the pass
    /// skips it by the test it makes of every order and the next bar judges it. An order taken inside the bar takes part
    /// (the in-bar law) and shows the core's clock is the bars' (`clock_agrees`): until one has, no take holds an order,
    /// so history replayed through a live core on the wall clock (the r7 gate) fills as a backtest does (the law is
    /// `takes_after_close`, the combos' too). The raised release is one past a bar's stamp, never the closed instant, so
    /// a `fill_at_open` naming the order leaves it on. A restored order and one a pass put back hold no take. How often: once per own bar that
    /// opened before the newest take, the first bar after each order a live core takes; never in a backtest, whose
    /// orders are taken at the next bar's open.
    #[cold]
    #[inline(never)]
    fn hold_taken_after_close(&mut self, bar: &Bar, sides: Option<&BarSides>) {
        let open = sides.map_or(bar.timestamp, |s| s.ask.timestamp);
        // shortcut: the close is the open plus the step from the book's bar before, the bar's width while one series
        // judges the book; a longer series' bar that takes over a stalled one (BOOK MOVED) gets a close short of its
        // own, so an order taken in its last stretch waits a bar. Upgrade: the core states each bar's close with it.
        let Some(last) = self.last_bar else { return };
        let step = open - last.window_start;
        if step <= 0 {
            return;
        }
        let close = open.saturating_add(step);
        let ids = &self.ids;
        if !takes_after_close(&mut self.clock_agrees, open, close, ids.iter().map(|e| e.3)) {
            return;
        }
        let after =
            |qid: u64| ids.binary_search_by_key(&qid, |e| e.0).is_ok_and(|i| ids[i].3 >= close);
        let at = bar.timestamp.saturating_add(1);
        for order in self.pending.edit(&mut self.busy).iter_mut().filter(|o| after(o.qid)) {
            let own = order.release;
            let at = own.map_or(at, |r| r.at.max(at));
            order.release = Some(OrderRelease { at, price: own.and_then(|r| r.price) });
        }
    }

    /// `on_bar_sides`' note of `bar` (a symbol-less bar is this book's own): the impact model's context, and the
    /// traded volume of this book's own bar while the volume cap is set (`fill_at_close` caps by it). Out of line,
    /// as [`Self::mark_combo_leg`]: it runs only with a model or a cap, and inlined it costs every bar a spill.
    #[cold]
    #[inline(never)]
    fn note_bar(&mut self, bar: &Bar, sides: Option<&BarSides>) {
        let own = bar.symbol.is_none_or(|s| s == self.key.symbol);
        let Some(terms) = self.terms.edit(&mut self.busy).as_mut() else { return };
        if own && terms.volume_limit.is_some() {
            terms.last_volume = Some(bar.volume);
        }
        if terms.impact.is_some() {
            self.keep_bar_for_impact(bar.symbol.unwrap_or(self.key.symbol), bar);
        }
        // the opt-in exchange models, before this bar's fill pass (`client/models.rs`)
        self.models_on_bar(bar, sides, own);
    }

    /// `on_bar_sides`' mark of `bar` for a resting combo's leg (a symbol-less bar marks this book's own symbol), stamped
    /// with the close the core said its moment closes at (`RestingCombo::moment_close`), else the bar's own stamp.
    #[cold]
    #[inline(never)]
    fn mark_combo_leg(&mut self, bar: &Bar, sides: Option<&BarSides>) {
        let symbol = bar.symbol.unwrap_or(self.key.symbol);
        // a leg trades at its own side's touch (`combo.rs`'s `touch`)
        let mut mark = LegMark::of(bar, sides);
        if let Some(close) = self.combos.iter().find_map(|(_, c)| c.moment_close) {
            mark.timestamp = close;
        }
        self.leg_marks.edit(&mut self.busy).insert(symbol, mark);
    }

    /// Whether a market order of `side` cannot meet the current quote, which does not state the side it needs (a buy
    /// the ask, a sell the bid): `false` when it states that side, or no quote stands. The refusal is
    /// `RefusalPaperOrder::no_quote_side`'s.
    pub(super) fn side_unquoted(&self, side: i32) -> bool {
        self.quote.is_some_and(|(bid, ask, _)| if side > 0 { ask } else { bid }.is_none())
    }

    /// A quote that states ONE side or none, as the current market (the owner, 2026-11-17: a paper market
    /// order fills at the current quote or not at all). Each resting order that may fill now (every one,
    /// or those `only` names; not one a parent or a release holds) meets the side it needs where the quote
    /// states it, by the bar laws as on a two-sided quote; a MARKET order whose side it does not state is
    /// refused in words, never left waiting nor filled at an older quote; any other order waits for a
    /// quote that states its side.
    pub(super) fn meet_one_sided(
        &mut self,
        bid: Option<f64>,
        ask: Option<f64>,
        timestamp: i64,
        only: Option<&[u64]>,
    ) {
        let mut meets = Vec::new();
        let mut refused = Vec::new();
        for order in self.pending.iter() {
            if only.is_some_and(|keys| !keys.contains(&order.qid))
                || self.held.contains(&order.qid)
                || order.is_held(timestamp, |_| None)
            {
                continue;
            }
            match (if order.side > 0 { ask } else { bid }, order.kind) {
                (Some(_), _) => meets.push(order.qid),
                (None, OrderKind::Market) => refused.push((order.side, order.qid)),
                (None, _) => {}
            }
        }
        self.pending.edit(&mut self.busy).retain(|o| !refused.iter().any(|r| r.1 == o.qid));
        for (side, qid) in refused {
            let (order_client_id, number) = self.take_id(qid);
            // the paper venue refuses a market order its quote cannot meet, after it took it
            let symbol = self.key.symbol;
            let refused =
                (CancelCause::Refused, move || RefusalPaperOrder::no_quote_side(side, symbol));
            self.retire_refused((qid, number), order_client_id, refused, timestamp);
        }
        // an order judged here reads only the side the quote states; the other is never read
        if let (false, Some(px)) = (meets.is_empty(), bid.or(ask)) {
            let arrival = self.last_taker();
            let (bid, ask) = (bid.unwrap_or(px), ask.unwrap_or(px));
            self.judge_at(bid, ask, timestamp, arrival, Some(meets.as_slice()), FillMode::Tick);
        }
    }

    /// [`Self::judge`] on ONE price per side: `bid` what a sell meets, `ask` what a buy meets, at
    /// `timestamp`. The bar itself (an auction's price, a release's condition) is their mid. A fill at the last bar's
    /// close or open carries that bar's traded volume (`PaperTerms::last_volume`, kept while a cap is set; NaN without
    /// one), what the volume cap reads (`volume_capped_at`); a quote's bar is the one it always was, since the cap
    /// reads a quote's traded volume off its mode (none) and not off the bar (F0: nothing added per quote).
    pub(super) fn judge_at(
        &mut self,
        bid: f64,
        ask: f64,
        timestamp: i64,
        arrival: Option<(f64, f64)>,
        only: Option<&[u64]>,
        mode: FillMode,
    ) {
        let mut bar = vike_model::one_price_bar(timestamp, (bid + ask) / 2.0);
        if matches!(mode, FillMode::Close | FillMode::NextOpen) {
            bar.volume = self.terms.as_ref().and_then(|t| t.last_volume).unwrap_or(f64::NAN);
        }
        let sides = BarSides {
            bid: vike_model::one_price_bar(timestamp, bid),
            ask: vike_model::one_price_bar(timestamp, ask),
        };
        self.judge::<false, true, false>(&bar, Some(&sides), arrival, only, mode);
    }

    /// The volume cap's verdict on a fill of `size` judged on `bar` (`with_volume_limit`): the size it allows, or
    /// `None` when no cap is set or it does not cut. One read of the `terms` pointer on every fill of a book given
    /// none, the pointer `emit_fill` reads for its impact model too (F0); the law out of line.
    #[inline]
    fn volume_capped(&mut self, size: f64, px: f64, bar: &Bar, mode: FillMode) -> Option<f64> {
        let limit = self.terms.as_ref()?.volume_limit?;
        self.volume_capped_at(size, px, bar, limit, mode)
    }

    /// [`Self::volume_capped`] with the cap `limit` set: the law (`vike_fills::fill_resolution::volume_cap`) on the
    /// traded volume a fill in `mode` states: a quote's none, a bar's (or the last bar's, `judge_at`) `bar.volume`,
    /// none when that is NaN. An inverse order on bars that count the settle coin is compared in the coin it is worth
    /// at the raw fill price `px` ([`Self::coin_counted`], the impact charge's rule; the simulator's `coin_volume_of`).
    /// The maker law's pass fills a quote outside the cap (`client/maker.rs`).
    #[cold]
    #[inline(never)]
    fn volume_capped_at(
        &mut self,
        size: f64,
        px: f64,
        bar: &Bar,
        limit: f64,
        mode: FillMode,
    ) -> Option<f64> {
        if self.maker_passing() {
            return None;
        }
        // a fill that states no traded volume is never cut (`volume_cap`'s `None`), so it reads no unit
        let traded = match mode {
            FillMode::Tick | FillMode::Venue => None,
            FillMode::Close | FillMode::NextOpen => (!bar.volume.is_nan()).then_some(bar.volume),
        }?;
        let inverse = self.own_inverse_unit();
        let coin = self
            .coin_counted(vike_fills::market_impact::ImpactLane::Bar, inverse)
            .map(|unit| vike_fills::market_impact::settle_coin_quantity(unit, size, px));
        vike_fills::fill_resolution::volume_cap(size, limit, Some(traded), coin)
    }

    /// The resting book judged on `bar` (each order on its side's path, `sides`), the engine's
    /// `fill_pending` twin: every resting order, or only those whose key (`qid`) `only` holds (the rest are
    /// left as they are). `arrival` is what the market offered before `bar` (a held post-only order
    /// released on it is judged against that). Fills are stamped `bar.timestamp` and made in `mode`
    /// (`vike_model::Fill::mode`: the bar clock's `NextOpen`, the close pass's `Close`, the quote clock's `Tick`).
    ///
    /// `BOOK`: the pass of a book whose book options are on, on a quote or a trade print (`client/book_fill.rs`): each
    /// order is priced by the tick law (`book_price`) and a resting limit is gated by its queue (`queue_judge`). The
    /// bar pass is `BOOK` false, which compiles with neither, as it always did.
    ///
    /// `KIND_ORDERS`: whether an order of a kind may rest or a held post-only order wait. `false` only for the plain
    /// bar body's pass (its door asked the idle word's `BUSY_KIND_RESTING` and `BUSY_KIND_LISTS`,
    /// `Self::on_bar_eager`), which compiles neither the held post-only orders' steps nor [`Self::judge_order`]'s
    /// kind tests; every other caller passes `true`, the pass as it always was.
    ///
    /// `ORDERED`: the pass of a stretch of a walked bar under the in-bar rules' price or queue order
    /// (`client/in_bar.rs`): more than one fired order fills in the order it rests, the order-list entries by the path,
    /// with no adverse-first sort and no cap ([`Self::fill_in_book_order`]). Every other caller passes `false`, which
    /// compiles the pass as it was.
    ///
    /// `inline(never)`: the plain copy has ONE caller, so left to itself it goes inside `on_bar_eager` (seen in the
    /// bench's symbols), whose every bar then pays for the pass's frame, a bar of a book that rests a stop too. The
    /// price is a call on each bar a plain book's pass runs. Counted on the CI box 2026-12-25 against main `89ccc1e92f`,
    /// instr/bar, the copy inside and then here: `sampled-core 100000 group` -0.68 and -4.45, `exits` -21.71 and
    /// -25.56; `rules` (a plain limit rests on every bar) -128.90 and -125.29, `sampled-core 1000000 market` -45.95
    /// and -45.65, `core 1000000` -57.30 and -57.15. It also keeps the book options' copy out of `judge_tick`
    /// (`client/book_fill.rs`), which no F0 row runs.
    #[inline(never)]
    pub(super) fn judge<const BOOK: bool, const KIND_ORDERS: bool, const ORDERED: bool>(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        arrival: Option<(f64, f64)>,
        only: Option<&[u64]>,
        mode: FillMode,
    ) {
        debug_assert!(
            KIND_ORDERS || self.post_only_at_release.is_empty(),
            "the kind bit says empty while a held post-only order waits"
        );
        // an empty book (most bars) judges nothing: the pass below would only forget every held
        // post-only order, none of which rests any more
        if self.pending.is_empty() {
            if KIND_ORDERS
                && let Some(releases) = self.post_only_at_release.edit_held(&mut self.busy)
            {
                releases.clear();
            }
            return;
        }
        // judged where each order lies, out of `self` for the pass (nothing in it reads `pending`), until the first order
        // leaves the book: a pass that leaves the book as it was moves no row. From that order on the pass is the drain
        // it always was: each order taken out, the ones that rest on pushed into `spare`'s storage, then put back behind
        // those judged in place (the book's order kept); the last order leaving is popped, nothing behind it to move.
        let mut triggered = std::mem::take(&mut self.triggered);
        let mut resting = std::mem::take(self.pending.edit(&mut self.busy));
        let own_bar = bar.symbol.is_none_or(|s| s == self.key.symbol);
        let mut at = 0;
        let mut first = Judged::Rests;
        while at < resting.len() {
            first = self.judge_order::<BOOK, KIND_ORDERS>(
                &mut resting[at],
                bar,
                sides,
                arrival,
                only,
                own_bar,
            );
            if !matches!(first, Judged::Rests) {
                break;
            }
            at += 1;
        }
        if at + 1 == resting.len() {
            if let Judged::Fired(px) = first {
                // the book's ONE order fired, on a book that fills a lone fire as one (`lone_pass_max`): filled where
                // it lies, out of line (`fill_lone_in_place`), and the pass ends there
                if at == 0 && self.lone_pass_max > 0 {
                    self.fill_lone_in_place(resting, triggered, px, bar, mode);
                    return;
                }
                if let Some(order) = resting.pop() {
                    triggered.push((order, px));
                }
            } else {
                resting.pop();
            }
        } else if at < resting.len() {
            let mut kept = std::mem::take(&mut self.spare);
            let mut drained = resting.drain(at..);
            if let (Some(order), Judged::Fired(px)) = (drained.next(), first) {
                triggered.push((order, px));
            }
            for mut order in drained {
                match self.judge_order::<BOOK, KIND_ORDERS>(
                    &mut order, bar, sides, arrival, only, own_bar,
                ) {
                    Judged::Rests => kept.push(order),
                    Judged::Fired(px) => triggered.push((order, px)),
                    Judged::Ended => {}
                }
            }
            resting.append(&mut kept);
            self.spare = kept;
        }
        debug_assert!(self.pending.is_empty(), "nothing in the pass rests an order");
        *self.pending.edit(&mut self.busy) = resting;
        // a held post-only order that left the book unreleased (cancelled, expired) is judged never
        if KIND_ORDERS && !self.post_only_at_release.is_empty() {
            let pending = &self.pending;
            let releases = self.post_only_at_release.edit(&mut self.busy);
            releases.retain(|k| pending.iter().any(|o| o.qid == *k));
        }
        // a pass of one order takes the one-order path unless a reduce-only order may rest (`lone_pass_max` 0): the
        // compare the plain path always made, against a field. Every pass of such a book goes to the cold
        // `judge_reduce_only`, which a pass of more than one order on any other book pays one flag for (F0)
        if triggered.len() > self.lone_pass_max {
            if ORDERED {
                self.fill_in_book_order(&triggered, bar, mode);
            } else if self.reduce_only_rests {
                self.judge_reduce_only(&triggered, bar, mode);
            } else {
                // adverse-first intrabar resolution (the engine's exact path when >1 trigger)
                self.fill_many::<false>(&triggered, bar, mode, false);
            }
        } else if let Some((order, px)) = triggered.first() {
            self.fill_lone(order, *px, bar, mode);
        }
        triggered.clear();
        self.triggered = triggered;
        debug_assert_eq!(self.ids.len(), self.pending.len(), "a resting order's id, and no other");
    }

    /// [`Self::judge`]'s verdict on ONE resting order, `order` where the pass holds it (`own_bar` whether `bar` is this
    /// book's own symbol's): it rests on (unjudged, held, not reached, triggered short of its limit, adjusted, queued),
    /// fired at a price, or ended at its release (a crossing post-only order). The law may change it in place.
    /// `inline(always)`: the pass's per-order body, at its two loops (in place, then drained), one frame as when it was
    /// the loop's body; F0 against the plain `#[inline]` (2026-12-17): tick-core 1000000 100 -0.08 instr/quote,
    /// tick-core-msg -0.07, core 1000000 -0.26 instr/bar, folio-core 10000 100 -25.46 instr/bar, xv-core -1.24 instr/step.
    ///
    /// `KIND_ORDERS` ([`Self::judge`]'s): `false` compiles out the held post-only test, the trailing walk and the
    /// events of a kind change and of an adjustment, none of which a market or a limit with no adjustment can meet
    /// (asserted of each order the plain pass judges, in a debug build).
    #[inline(always)]
    fn judge_order<const BOOK: bool, const KIND_ORDERS: bool>(
        &mut self,
        order: &mut OrderResting,
        bar: &Bar,
        sides: Option<&BarSides>,
        arrival: Option<(f64, f64)>,
        only: Option<&[u64]>,
        own_bar: bool,
    ) -> Judged {
        if only.is_some_and(|keys| !keys.contains(&order.qid)) {
            return Judged::Rests;
        }
        // a held OTO exit (inactive) never fills until its parent arms it, and an order whose
        // release does not hold at this bar (`OrderResting::is_held`: a release inside the bar
        // waits for the next one; a price condition reads this bar's open, the price as the bar
        // arrives, of this book's own symbol only) takes part in nothing yet — keep both resting.
        let own = self.key.symbol;
        let price_of = |s: Symbol| (own_bar && s == own).then_some(bar.open);
        if self.held.contains(&order.qid) || order.is_held(bar.timestamp, price_of) {
            return Judged::Rests;
        }
        // a post-only order with a release is judged once, now that it is released; a
        // crossing one ends here (it is already accepted, so the FSM's edge is a cancel)
        if KIND_ORDERS
            && !self.post_only_at_release.is_empty()
            && let Some(i) = self.post_only_at_release.iter().position(|k| *k == order.qid)
        {
            self.post_only_at_release.edit(&mut self.busy).swap_remove(i);
            if let Some(px) = order.price
                && let Some(taker) = post_only_cross(arrival, order.side, px)
            {
                let (order_client_id, number) = self.take_id(order.qid);
                let retired = (order.qid, number);
                let side = order.side;
                let why = move || RefusalPaperOrder::post_only_cross(side, px, taker, true);
                self.retire_refused(
                    retired,
                    order_client_id,
                    (CancelCause::PostOnly, why),
                    bar.timestamp,
                );
                return Judged::Ended;
            }
        }
        let kind = order.kind;
        // the plain pass's law (`BUSY_KIND_RESTING`): it meets no order the kind tests below would answer
        debug_assert!(
            KIND_ORDERS
                || (matches!(kind, OrderKind::Market | OrderKind::Limit) && order.adjust.is_none()),
            "the kind bit says no order of a kind rests while one does"
        );
        // a trailing order with an activation is walked along every bar's path, the
        // simulator's bar lane (`vike_fills::fill_model::trailing_path_fill`); every other
        // order, a released trailing limit included, takes the bar law
        let walked = KIND_ORDERS
            && matches!(kind, OrderKind::Trailing | OrderKind::TrailingLimit)
            && order.activation.is_some();
        let adjust = if KIND_ORDERS { order.adjust.as_deref().copied() } else { None };
        let path = side_bar(order.side, kind, bar, sides);
        // whether it waits in a queue is decided on the kind it rests as, before the law may change it (the
        // simulator's queued lane classifies first)
        let queued = BOOK && queues(order);
        let fill = if walked {
            trailing_path_fill(order, path)
        } else if BOOK {
            self.book_price(order, bar, path, sides)
        } else {
            FillModelBar.fill_price(order, path)
        };
        match fill {
            None => {
                // a kind change to the `Limit` is a release: a stop-limit, limit-if-touched or
                // trailing-limit triggered short of its limit rests on as the `Limit` at L
                // (`OrderResting::rest_as_limit`), and the book says so, as a venue does
                debug_assert!(
                    KIND_ORDERS || order.kind == kind,
                    "the bar law changed the kind of a market or a limit"
                );
                if KIND_ORDERS && order.kind != kind && order.kind == OrderKind::Limit {
                    let triggered = Event::OrderTriggered(OrderTriggered {
                        order_client_id: self.id_of(order.qid),
                        timestamp: bar.timestamp,
                    });
                    self.emit_as(triggered, self.number_of(order.qid));
                } else if let Some(adj) = adjust
                    && order.adjust.is_none()
                {
                    // a stop's adjustment fired (`vike_model::apply_stop_adjust`): the one event
                    // that carries prices says its new trigger (a stop-limit target's limit as
                    // `new_price`), so the FSM and every order view show it; its new KIND has
                    // no event field, so the FSM keeps the kind it was sent as
                    let new_price = match adj.to {
                        OrderStopAdjustTo::StopLimit { limit, .. } => Some(limit),
                        OrderStopAdjustTo::Stop { .. } | OrderStopAdjustTo::Trailing { .. } => None,
                    };
                    let order_client_id = self.id_of(order.qid);
                    let modified = Event::OrderModified(OrderModified {
                        venue_order_id: None,
                        order_client_id,
                        new_qty: None,
                        new_price,
                        new_trigger_price: Some(adj.to.stop()),
                        timestamp: bar.timestamp,
                    });
                    self.emit_as(modified, self.number_of(order.qid));
                }
                if queued {
                    self.queue_judge(order, None);
                }
                Judged::Rests
            }
            // a queued limit its queue holds back rests on (a partial's excess fills after the pass)
            Some(px) if queued && self.queue_judge(order, Some(px)) => Judged::Rests,
            Some(px) => Judged::Fired(px),
        }
    }

    /// The fired orders of a pass of more than one (or a reduce-only book's: [`Self::judge_reduce_only`]), resolved
    /// adverse-first along the bar (`resolve_intrabar_fills_path_first`) and filled in that order. `law` reads the
    /// reduce-only law at each fill ([`Self::reduce_only_ended`]); only the reduce-only book's copy passes `true`.
    /// `ORDERED` ([`Self::fill_in_book_order`]'s copy) fills them in the order they rest instead, the order-list
    /// entries by the path (`vike_fills::fill_resolution::order_entries_by_path`), with no cap.
    /// `inline(always)`: `judge`'s many-order path stays the body it was before R33, the `law` test folded out of it
    /// (the reduce-only book's copy is cold), F0 2026-12-09 against main core +0.10 instr/bar, all of it the submit's
    /// one reduce-only test (2 instructions an order).
    #[inline(always)]
    fn fill_many<const ORDERED: bool>(
        &mut self,
        triggered: &[(OrderResting, f64)],
        bar: &Bar,
        mode: FillMode,
        law: bool,
    ) {
        // Each clone carries its slot in `triggered` (so its order client id) in the engine-local
        // `qid` handle, which the resolver hands back untouched; the order's own key goes back below
        let orders: Vec<(OrderResting, f64)> = triggered
            .iter()
            .enumerate()
            .map(|(i, (o, p))| (OrderResting { qid: i as u64, ..o.clone() }, *p))
            .collect();
        // the pass's orders take their ids (and numbers) out of the book, by slot: only one that rests on
        // puts its own back (`rest_again`)
        let mut ids: Vec<(OrderIdKey, Option<vike_execution::OrderCoreId>)> =
            triggered.iter().map(|(o, _)| self.take_id(o.qid)).collect();
        // the order-list entries take the bar's path order, and the cap in it (the simulator's
        // rule); with fewer than two this is `resolve_intrabar_fills` exactly
        let entry: Vec<bool> = triggered
            .iter()
            .zip(&ids)
            .map(|((o, _), &(id, _))| self.contingency.is_list_entry(id, o.reduce_only))
            .collect();
        let resolved = if ORDERED {
            let mut orders = orders;
            order_entries_by_path(&mut orders, &entry, bar);
            orders
        } else {
            resolve_intrabar_fills_path_first(orders, self.position, &entry, bar).0
        };
        // resolve returns the SAME orders (possibly size-capped) in its own order; each is
        // re-paired with its order client id by the slot it carries, never by its terms: two orders of
        // one side, kind and price (two all-or-none exits of different sizes) would swap.
        // `(order client id, qty, shares)` of each leg filled in this pass, `shares` its OUO fill's law
        // (`ContingencyBook::ouo_shares_its_fill`) as it filled
        let mut filled: Vec<(OrderIdKey, f64, bool)> = Vec::new();
        for (mut order, px) in resolved {
            let slot = order.qid as usize;
            let (original, _) = &triggered[slot];
            order.qid = original.qid;
            let (order_client_id, number) = std::mem::take(&mut ids[slot]);
            let leg = ((original.qid, number), order_client_id, original.size);
            let Some(requested) = self.resolve_in_pass(leg, &filled, bar.timestamp) else {
                continue;
            };
            order.size = order.size.min(requested);
            if law
                && original.reduce_only
                && self.reduce_only_ended(&mut order, number, order_client_id, bar.timestamp)
            {
                continue;
            }
            if original.all_or_none && order.size < original.size - LOCAL_VIEW_QUANTITY_TOLERANCE {
                // an all-or-none order the cap (`vike_fills`' rule: size 0) or an OUO sibling
                // would cut does not fill in this pass: it rests on, whole, at what its OUO
                // group left it (already said with an `OrderModified`)
                let rests = OrderResting { size: requested, ..original.clone() };
                self.rest_again(rests, order_client_id, number);
                continue;
            }
            if order.size <= 1e-12 {
                // capped to ~0 by the bracket guard: the order has already left `pending`
                // (the triggered/still partition) and never re-rests, so it ends here.
                self.retire_unfilled(
                    (order.qid, number),
                    order_client_id,
                    CancelCause::ReduceOnly,
                    bar.timestamp,
                );
                continue;
            }
            let shares = self.contingency.ouo_shares_its_fill(order_client_id);
            // the volume cap, last, as the simulator's `volume_clamp` (nothing without `with_volume_limit`)
            if let Some(allowed) = self.volume_capped(order.size, px, bar, mode) {
                // `order` is `original` but for its size, its slot already given back above
                let fill = CappedFill { requested, allowed, px, at: (bar.timestamp, mode) };
                let size = self.fill_volume_capped(order_client_id, number, &order, fill);
                if size > 0.0 {
                    filled.push((order_client_id, size, shares));
                }
                continue;
            }
            self.emit_fill(order_client_id, number, requested, &order, px, (bar.timestamp, mode));
            self.apply_contingency(order_client_id, order.size, px, bar.timestamp);
            if order.size < requested - LOCAL_VIEW_QUANTITY_TOLERANCE {
                // the cap filled part of it, and it has left `pending` for good: the rest
                // ends here, or its FSM would stay partially filled forever
                self.retire_unfilled(
                    (order.qid, number),
                    order_client_id,
                    CancelCause::ReduceOnly,
                    bar.timestamp,
                );
            }
            filled.push((order_client_id, order.size, shares));
        }
    }

    /// The one fired order of a pass: read where it lies (in `triggered`, where a pop moved it and `judge`'s `clear` of
    /// the list ends it; the one order of a book in the storage it rested in, [`Self::fill_lone_in_place`]), filled at
    /// `px` (the volume cap's cut first), or ended at about no size.
    /// `inline(always)`: `judge`'s plain one-order path stays the body it was before R33 (the reduce-only book's
    /// [`Self::judge_reduce_only`] holds the other copy, cold), F0 2026-12-09 against main core +0.10 instr/bar, all
    /// of it the submit's one reduce-only test (2 instructions an order).
    #[inline(always)]
    fn fill_lone(&mut self, order: &OrderResting, px: f64, bar: &Bar, mode: FillMode) {
        let (order_client_id, number) = self.take_id(order.qid);
        if order.size > 1e-12 {
            let requested = order.size;
            if let Some(allowed) = self.volume_capped(order.size, px, bar, mode) {
                // the volume cap (nothing without `with_volume_limit`)
                let fill = CappedFill { requested, allowed, px, at: (bar.timestamp, mode) };
                self.fill_volume_capped(order_client_id, number, order, fill);
            } else {
                // the links read the filled order's id after its fill (`apply_contingency`, nothing at all
                // while no link rests); without one the id moves into the fill's events, uncopied
                let linked = (!self.contingency.is_empty()).then_some(order_client_id);
                self.emit_fill(
                    order_client_id,
                    number,
                    requested,
                    order,
                    px,
                    (bar.timestamp, mode),
                );
                if let Some(order_client_id) = linked {
                    self.apply_contingency(order_client_id, order.size, px, bar.timestamp);
                }
            }
        } else {
            // ~0 size, which no cap made (one order triggered): `submit` refuses a size-less
            // order, so only a modify to (about) nothing reaches here. It ends too.
            let retired = (order.qid, number);
            let cause = CancelCause::User; // a modify took its size
            self.retire_unfilled(retired, order_client_id, cause, bar.timestamp);
        }
    }

    /// The end of a [`Self::judge`] pass in which the book's ONE order fired at `px`, on a book that fills a lone fire
    /// as one (`lone_pass_max`): the order is filled where it lies. `resting` (the book's storage, that order in it)
    /// leaves the book with it and the book takes `spare`'s empty storage (the two swap roles, so no pass allocates):
    /// no move of the order, where a `pop` and then a `push` move it twice. `triggered` goes back as it came, empty.
    /// How often: every fill of an order that rests alone in its book (a backtest's market order on the bar after it
    /// was placed, and the same live); never when another order rests beside it.
    /// `inline(never)`: with this body inside `judge`, every pass that fills nothing paid for it. Counted on the latency box
    /// 2026-12-25 against main, the whole change each time: `sampled-core 100000 rules` +3.20 instr/bar with the body
    /// inside `judge`, -4.00 with it here; `core 1000000` -4.15 and -3.16 (the call: about 19 instructions a lone
    /// fill).
    #[inline(never)]
    fn fill_lone_in_place(
        &mut self,
        mut resting: Vec<OrderResting>,
        triggered: Vec<(OrderResting, f64)>,
        px: f64,
        bar: &Bar,
        mode: FillMode,
    ) {
        self.triggered = triggered;
        debug_assert!(self.pending.is_empty(), "nothing in the pass rests an order");
        *self.pending.edit(&mut self.busy) = std::mem::take(&mut self.spare);
        // no order rests any more, so no held post-only order does (`judge`'s retain, of an empty book)
        if !self.post_only_at_release.is_empty() {
            self.post_only_at_release.edit(&mut self.busy).clear();
        }
        self.fill_lone(&resting[0], px, bar, mode);
        resting.clear();
        self.spare = resting;
        debug_assert_eq!(self.ids.len(), self.pending.len(), "a resting order's id, and no other");
    }

    /// A fill pass of a book that may hold a reduce-only order (`reduce_only_rests`), at least one order fired. One
    /// order its position covers, or a plain one, fills as on any book ([`Self::fill_lone`]); otherwise the pass takes
    /// the many-order path with the reduce-only law read at each fill (the core's `core_held_fire_quantity`: at most
    /// the position it reduces, nothing when none faces it). Then R33b ([`Self::end_reduce_only_exits`]) against the
    /// position the pass found. Out of line and cold: a book that holds no reduce-only order never reaches it (F0).
    #[cold]
    #[inline(never)]
    fn judge_reduce_only(&mut self, triggered: &[(OrderResting, f64)], bar: &Bar, mode: FillMode) {
        let before = self.position;
        match triggered {
            [(order, px)]
                if !order.reduce_only
                    || vike_model::is_covered_reduce(order.side, self.position, order.size) =>
            {
                self.fill_lone(order, *px, bar, mode);
            }
            _ => self.fill_many::<false>(triggered, bar, mode, true),
        }
        self.end_reduce_only_exits(before, bar.timestamp);
    }

    /// A fill pass of more than one fired order in the book's order ([`Self::judge`]'s `ORDERED`: a stretch of a
    /// walked bar under the in-bar rules' price or queue order, `client/in_bar.rs`), each in the order it rests, the
    /// order-list entries by the path, as the simulator's walked bar dispatches them. On a book that may hold a reduce-only order
    /// the law is read at each fill and R33b ends the pass, as [`Self::judge_reduce_only`]'s. How often: once per such
    /// stretch, or piece of one, that fires more than one order (more than none while a reduce-only order may rest);
    /// never on a book not given that rule.
    #[cold]
    #[inline(never)]
    fn fill_in_book_order(&mut self, triggered: &[(OrderResting, f64)], bar: &Bar, mode: FillMode) {
        if self.reduce_only_rests {
            let before = self.position;
            self.fill_many::<true>(triggered, bar, mode, true);
            self.end_reduce_only_exits(before, bar.timestamp);
        } else {
            self.fill_many::<true>(triggered, bar, mode, false);
        }
    }

    /// The reduce-only law on one fill of a pass, the core's (`vike_model::reduce_only_room`, with no
    /// close in flight): `order` fills at most the position it reduces as this pass's earlier fills left it, and with
    /// none facing it nothing: it ends (`CancelCause::ReduceOnly`) and this answers `true` (the caller goes on to the
    /// next). Out of line and cold: only a reduce-only order reaches it (F0), a queue partial's too
    /// (`client/book_fill.rs`'s `fill_partials`).
    #[cold]
    #[inline(never)]
    pub(super) fn reduce_only_ended(
        &mut self,
        order: &mut OrderResting,
        number: Option<vike_execution::OrderCoreId>,
        order_client_id: OrderIdKey,
        ts: i64,
    ) -> bool {
        let Some(room) = vike_model::reduce_only_room(order.side, self.position, 0.0) else {
            let cause = CancelCause::ReduceOnly;
            self.retire_unfilled((order.qid, number), order_client_id, cause, ts);
            return true;
        };
        order.size = order.size.min(room);
        false
    }

    /// R33b, at the end of a fill pass: the position `before` it, when the pass CLOSED or TURNED it
    /// (`vike_model::closed_or_turned`, the core's form: what is left on its side is
    /// `vike_model::POSITION_TOLERANCE` or less, absolute, or it is on the other side; never for a pass
    /// that found the book flat by the same law), takes
    /// the resting reduce-only orders that reduced it (its closing side) with it, each ended
    /// (`CancelCause::ReduceOnly`), as the core clears a core-held stop whose position went (`vike_core`'s `clear_stale_core_held_stops`)
    /// and a venue cancels a reduce-only order: none outlives it to close the next position opened on the far side of
    /// its trigger. A held OTO exit waits for its own entry, which no position has met yet, so it stays. Out of line
    /// and cold: only [`Self::judge_reduce_only`] and a reduce-only book's queue partials (`client/book_fill.rs`'s
    /// `fill_partials`) ask (F0).
    /// shortcut: judged once per pass, so a position closed and reopened inside ONE pass keeps its old exits; judge it
    /// per fill if a pass is ever seen filling an entry after the exit that closed the position.
    #[cold]
    #[inline(never)]
    pub(super) fn end_reduce_only_exits(&mut self, before: f64, ts: i64) {
        // one "flat" for both ends of the pass: a book found at dust (a sum's residue) closed nothing
        let side = vike_model::closing_side(before);
        if vike_model::closed_or_turned(side, before)
            || !vike_model::closed_or_turned(side, self.position)
        {
            return;
        }
        let held = &self.held;
        let gone: Vec<u64> = self
            .pending
            .iter()
            .filter(|o| o.reduce_only && o.side == side && !held.contains(&o.qid))
            .map(|o| o.qid)
            .collect();
        for qid in gone {
            self.pending.edit(&mut self.busy).retain(|o| o.qid != qid);
            if let Some(releases) = self.post_only_at_release.edit_held(&mut self.busy) {
                releases.retain(|k| *k != qid);
            }
            let (order_client_id, number) = self.take_id(qid);
            let cause = CancelCause::ReduceOnly;
            self.retire_unfilled((qid, number), order_client_id, cause, ts);
        }
        // the reduce-only way holds while any reduce-only order rests, the other side's included
        self.reduce_only_rests = self.pending.iter().any(|o| o.reduce_only);
        self.lone_pass_max = usize::from(!self.reduce_only_rests);
    }

    /// A fill the volume cap cut to `fill.allowed` ([`Self::volume_capped`]): what it cut off goes by
    /// `vike_fills::fill_resolution::volume_cap_rest`, as the simulator's `volume_clamp` sends it. An all-or-none
    /// order fills nothing and rests whole, at `fill.requested`; a market-to-limit fills what is allowed and rests the
    /// rest as the `Limit` at that fill's price (as it was when nothing filled); any other kind fills what is allowed
    /// and its rest ends `OrderCanceled` (`CancelCause::VolumeCap`), never silently. Returns the size that
    /// filled. Out of line and cold: only a book given a cap reaches it, and `judge` must not carry its work (F0).
    #[cold]
    #[inline(never)]
    fn fill_volume_capped(
        &mut self,
        id: OrderIdKey,
        number: Option<vike_execution::OrderCoreId>,
        order: &OrderResting,
        fill: CappedFill,
    ) -> f64 {
        let CappedFill { requested, allowed, px, at } = fill;
        let ts = at.0;
        let rest = volume_cap_rest(order.kind, order.all_or_none);
        match rest {
            VolumeCapRest::HeldWhole => {
                let whole = OrderResting { size: requested, ..order.clone() };
                self.rest_again(whole, id, number);
                return 0.0;
            }
            VolumeCapRest::Rests if allowed <= 1e-12 => {
                let whole = OrderResting { size: requested, ..order.clone() };
                self.rest_again(whole, id, number);
                return 0.0;
            }
            VolumeCapRest::Ends if allowed <= 1e-12 => {
                self.retire_unfilled((order.qid, number), id, CancelCause::VolumeCap, ts);
                return 0.0;
            }
            VolumeCapRest::Rests | VolumeCapRest::Ends => {}
        }
        let left = order.size - allowed;
        let order = OrderResting { size: allowed, ..order.clone() };
        // the price this fill books at, where a market-to-limit's rest rests (`emit_fill` prices it the same way)
        let price = self.booked_price::<true>(&order, px, at, order.books_as_maker());
        // a market-to-limit's rest rests on, so it keeps its deadline (a rest that ends below drops it)
        self.fill_keeping_deadline(order.qid, |c| {
            c.emit_fill(id, number, requested, &order, px, at)
        });
        self.apply_contingency(id, allowed, px, ts);
        if rest == VolumeCapRest::Rests {
            let mut remainder = OrderResting { size: left, limit: Some(price), ..order };
            remainder.rest_as_limit();
            self.rest_again(remainder, id, number);
        } else {
            self.retire_unfilled((order.qid, number), id, CancelCause::VolumeCap, ts);
        }
        allowed
    }

    /// End the order keyed `qid` (`order_client_id`, the core's `number`) that left `pending` with nothing to fill: a
    /// terminal `OrderCanceled` for `cause`, named by the number when the core numbered it, its
    /// deadline (by its key) and its links dropped as `cancel` drops them, so no order leaves the book silently and its
    /// FSM ends. `#[inline(never)]`: a thin wrapper of [`Self::retire_as`] that would otherwise inline into `judge` and
    /// its other callers, growing the fill pass's frame for an order that does not fill.
    #[inline(never)]
    pub(super) fn retire_unfilled(
        &mut self,
        retired: (u64, Option<vike_execution::OrderCoreId>),
        order_client_id: OrderIdKey,
        cause: CancelCause,
        ts: i64,
    ) {
        self.retire_as(retired, order_client_id, (cause, None), ts);
    }

    /// [`Self::retire_unfilled`] of a refusal this book states as its error, which `why` builds here, out of the fill
    /// pass's frame: the cancel carries that error ([`refusal_error`]). Cold: a refusal after the book took the order
    /// (a market order its quote cannot meet, a post-only order that crosses at its release).
    #[cold]
    #[inline(never)]
    fn retire_refused(
        &mut self,
        retired: (u64, Option<vike_execution::OrderCoreId>),
        order_client_id: OrderIdKey,
        (cause, why): (CancelCause, impl FnOnce() -> RefusalPaperOrder),
        ts: i64,
    ) {
        let error = refusal_error(&why());
        self.retire_as(retired, order_client_id, (cause, error), ts);
    }

    /// The one body of [`Self::retire_unfilled`] and [`Self::retire_refused`] (and of the latency gate's refused entry,
    /// `client/latency.rs`).
    pub(super) fn retire_as(
        &mut self,
        (qid, number): (u64, Option<vike_execution::OrderCoreId>),
        order_client_id: OrderIdKey,
        (cause, error): (CancelCause, Option<vike_errors::NestedError>),
        ts: i64,
    ) {
        if !self.expiry.is_empty() {
            super::expiry::forget_deadline(
                self.expiry.edit(&mut self.busy),
                &mut self.expiry_next,
                qid,
            );
        }
        self.forget_commission(qid);
        self.contingency.remove(order_client_id);
        let canceled = Event::OrderCanceled(OrderCanceled {
            order_client_id,
            timestamp: ts,
            error,
            cause,
            filled_qty: None,
        });
        self.emit_as(canceled, number);
    }

    /// What the legs `filled` earlier in this bar's fill pass (`(order client id, qty, shares)`) leave the leg
    /// `order_client_id` (numbered `qid`), of `size`, that the pass reaches next: the size it may fill, or `None` when it ends
    /// here unfilled (retired). The law is the contingency book's (`vike_execution::ContingencyKeyBook::in_pass`); this
    /// carries it out on the leg, out of `pending` already: an OCO end is cancelled (`oco`), an OUO end (`ouo`), and an
    /// OUO leg's rest is said with an `OrderModified` (an all-or-none leg it cut rests on at what is left instead:
    /// `on_bar` fills it in no pass that cuts it).
    fn resolve_in_pass(
        &mut self,
        (key, order_client_id, size): ((u64, Option<vike_execution::OrderCoreId>), OrderIdKey, f64),
        filled: &[(OrderIdKey, f64, bool)],
        ts: i64,
    ) -> Option<f64> {
        let cause = match self.contingency.in_pass(order_client_id, size, filled) {
            ContingencyInPass::Whole => return Some(size),
            ContingencyInPass::EndsOco => CancelCause::Oco,
            ContingencyInPass::EndsOuo => CancelCause::Ouo,
            ContingencyInPass::Reduced(left) => {
                let modified = Event::OrderModified(OrderModified {
                    order_client_id,
                    venue_order_id: None,
                    new_qty: Some(left),
                    new_price: None,
                    new_trigger_price: None,
                    timestamp: ts,
                });
                self.emit_as(modified, key.1);
                return Some(left);
            }
        };
        self.retire_unfilled(key, order_client_id, cause, ts);
        None
    }
}
