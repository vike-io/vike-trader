//! The single-symbol fill: `emit_fill` books one resting order's fill and dual-publishes it.

use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_execution::{BookEvent, BookEventKind, BookFill, Polled};
use vike_fills::broker_sim::{adverse_fill_amount, adverse_fill_price};
use vike_model::events::{
    Event, FillEvent, LiquiditySide, OrderFilled, OrderPartiallyFilled, TradeId,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{Fill, FillMode, OrderResting};

use super::ExecutionClientPaper;

impl ExecutionClientPaper {
    /// **The trade id of this book's next fill: `paper-<order client id>-<n>`**, `n` counting this book's fills (a
    /// combo's legs share an order). The engine's two fill-dedup ledgers come back from the journal at a restart
    /// and a book does not, so a bare `paper-<n>` counted from one again and the next process's first fills were
    /// refused as already folded, silently (a restored id carries no print): the order stayed `Accepted` with
    /// nothing booked (the CI box, ibkr paper, 2026-11-17). An order client id is never reused by an engine, so the id
    /// is new in every process; the one order that outlives its process, a journaled one the boot rests again
    /// (`rest_restored`), moves `fill_n` past the `n` of its journaled fills. Ids already journaled stay as they were.
    pub(super) fn next_trade_id(&mut self, order_client_id: OrderIdKey) -> TradeId {
        self.fill_n += 1;
        TradeId::paper(order_client_id, self.fill_n)
    }

    /// Book one fill of the order `order_client_id` names (numbered `number` when the core numbered it), which
    /// leaves the book: the id is moved into the last event that names it (the FSM wrap), and copied only for the
    /// two fills that event and the bare fill carry. Stamped `ts` and made in `mode`, which the recorded `fills` keep
    /// (the events carry no mode: the core states it by the call that made the fill).
    ///
    /// `#[inline]`: a test of the terms pointer and a call, so a fill pass that has just read the pointer for the
    /// volume cap (`judge.rs`'s `volume_capped`) reads it once: a plain book's fill calls [`Self::emit_fill_plain`],
    /// which tests no term (F0 2026-12-23: -2 instr a fill against main, core 1000000 -0.11/bar; the same split
    /// tested at the top of an out-of-line `emit_fill` cost +2 a fill in its register choice).
    #[inline]
    pub(super) fn emit_fill(
        &mut self,
        order_client_id: OrderIdKey,
        number: Option<vike_execution::OrderCoreId>,
        requested_quantity: f64,
        order: &OrderResting,
        raw_price: f64,
        at: (i64, FillMode),
    ) {
        // a book given opt-in terms takes the same body with their steps (`emit_fill_with_terms`)
        if self.terms.is_some() {
            self.emit_fill_with_terms(
                order_client_id,
                number,
                requested_quantity,
                order,
                raw_price,
                at,
            );
        } else {
            self.emit_fill_plain(order_client_id, number, requested_quantity, order, raw_price, at);
        }
    }

    /// [`Self::emit_fill`] of a book given no opt-in term: the body with neither the impact model's test nor the kept
    /// commission. Out of line: the one copy every plain fill runs.
    #[inline(never)]
    fn emit_fill_plain(
        &mut self,
        order_client_id: OrderIdKey,
        number: Option<vike_execution::OrderCoreId>,
        requested_quantity: f64,
        order: &OrderResting,
        raw_price: f64,
        at: (i64, FillMode),
    ) {
        self.emit_fill_body::<false>(
            order_client_id,
            number,
            requested_quantity,
            order,
            raw_price,
            at,
        );
    }

    /// [`Self::emit_fill`] of a book given opt-in terms: the body with the impact model's price and the per-order
    /// commission of an order that fills in pieces (`client/commissions.rs`'s `commission_in_pieces`).
    #[cold]
    #[inline(never)]
    fn emit_fill_with_terms(
        &mut self,
        order_client_id: OrderIdKey,
        number: Option<vike_execution::OrderCoreId>,
        requested_quantity: f64,
        order: &OrderResting,
        raw_price: f64,
        at: (i64, FillMode),
    ) {
        self.emit_fill_body::<true>(
            order_client_id,
            number,
            requested_quantity,
            order,
            raw_price,
            at,
        );
    }

    /// [`Self::emit_fill`]'s body; `TERMS` whether the book holds opt-in terms (its door asked), so the plain body
    /// compiles neither the impact model's test nor the kept commission. Each copy has its one caller.
    #[inline]
    fn emit_fill_body<const TERMS: bool>(
        &mut self,
        order_client_id: OrderIdKey,
        number: Option<vike_execution::OrderCoreId>,
        requested_quantity: f64,
        order: &OrderResting,
        raw_price: f64,
        (ts, mode): (i64, FillMode),
    ) {
        // Maker/taker by ORDER KIND, not by crossing aggressiveness: a MARKETABLE limit (priced
        // through the book, filled on the next bar's open) books as a maker fill, here and in the
        // engine's `dispatch_fill`. See the classification caveat in `vike_model::money::commissions` — it flips
        // the commission SIGN under a rebate-bearing `CommissionSchedule::ProbabilityScaled`.
        let is_maker = order.books_as_maker();
        let px = self.booked_price::<TERMS>(order, raw_price, (ts, mode), is_maker);
        // `None` (the `new` path) = the byte-identical flat-rate primitive (r7 gate); `Some` = the
        // per-venue schedule the mount looked up. Slippage-adjusted `px` feeds both, as before. The
        // Deribit-options underlying accuracy (when an underlying source is wired) lives inside
        // `commission_for`; this single-symbol fill's instrument is this book's own symbol (`key`).
        let inverse = self.own_inverse_unit();
        let commission = if TERMS {
            // a book with terms may fill an order in pieces, which pay the order's minimum once; the partial law
            // below, asked first: a piece that leaves a rest keeps the order's commission for it
            let partial = order.size < requested_quantity - LOCAL_VIEW_QUANTITY_TOLERANCE;
            self.commission_in_pieces(order, partial, (is_maker, px, ts), inverse)
        } else {
            self.commission_for(is_maker, order.size, px, self.key.symbol, ts, inverse)
        };
        self.position += order.side as f64 * order.size;
        // on the engine's lot, as the account holds it; `0.0`, no lot, is the one value with no bit set: one compare
        if self.lot.to_bits() != 0 {
            self.put_position_on_lot();
        }
        // a filled order has left the resting book, so it can never expire afterwards: its deadline
        // goes by its number (nothing for the `Gtc` default, which recorded none). A fill that leaves a rest resting (a
        // queue piece's, a volume-capped market-to-limit's) holds the deadline out across this call
        // (`client/expiry.rs`'s `fill_keeping_deadline`).
        if !self.expiry.is_empty() {
            super::expiry::forget_deadline(
                self.expiry.edit(&mut self.busy),
                &mut self.expiry_next,
                order.qid,
            );
        }
        if self.capture_fills {
            self.fills.lock().unwrap().push(Fill {
                side: order.side,
                size: order.size,
                price: px,
                commission,
                timestamp: ts,
                is_maker,
                symbol: self.key.symbol,
                mode,
                // the book knows no strategy order id; the engine stamps the strategy's own `Fill`
                order_strategy_id: None,
                rebalance_strategy_id: None,
            });
        }
        // sim_exchange terminality: a cumulative short of the request by more than the one quantity
        // tolerance is a partial fill
        let partial = order.size < requested_quantity - LOCAL_VIEW_QUANTITY_TOLERANCE;
        // both events name the order by its number when the core numbered it, and a typed book says them as one typed
        // answer (decision 0310): the engine writes the fill's two texts from the order's name, the trade id by this count
        if let Some(numbered) = number.filter(|_| self.typed) {
            self.fill_n += 1;
            let kind = BookEventKind::Fill(BookFill {
                venue: self.venue,
                symbol: self.key.symbol,
                side: order.side,
                last_qty: order.size,
                last_price: px,
                commission,
                commission_asset: self.commission_asset_of::<TERMS>(inverse),
                liquidity_side: LiquiditySide::from_maker(is_maker),
                n: self.fill_n,
                full: !partial,
            });
            self.events.push_back(Polled::Book(BookEvent { order: numbered, at: ts, kind }));
            return;
        }
        let fill = FillEvent {
            trade_id: self.next_trade_id(order_client_id),
            order_client_id,
            venue: self.venue,
            symbol: self.key.symbol,
            side: order.side,
            last_qty: order.size,
            last_price: px,
            commission,
            commission_asset: self.commission_asset_of::<TERMS>(inverse),
            liquidity_side: LiquiditySide::from_maker(is_maker),
            timestamp: ts,
            mark_price: None,
            position_side: vike_model::events::PositionSide::Both,
        };
        // bare fill FIRST (Account folds it), then the FSM wrap — the dual-publish rule
        self.emit_numbered(Event::Fill(fill.clone()), number);
        let wrap = if partial {
            Event::OrderPartiallyFilled(OrderPartiallyFilled {
                order_client_id,
                fill,
                timestamp: ts,
            })
        } else {
            Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp: ts })
        };
        self.emit_numbered(wrap, number);
    }

    /// The book's position put on the engine's lot (`vike_model::position_on_lot`), as the account holds it: out of
    /// line, so [`Self::emit_fill`] with no lot is the fill it was (F0 of 2026-12-22).
    #[inline(never)]
    fn put_position_on_lot(&mut self) {
        self.position = vike_model::position_on_lot(self.position, Some(self.lot));
    }

    /// The price a fill of `order` at `raw_price`, stamped and made `at`, books at: the flat `slippage`, plus the
    /// opt-in impact model's charge by its lane (over the prints for a fill on a quote, else the bars), then the
    /// opt-in fixed amount on a fill no limit bounds (`client/slippage.rs`): the
    /// simulator's `fill_terms` order. With neither configured, `adverse_fill_price(raw, side, self.slippage)`
    /// exactly, as before. [`Self::emit_fill`]'s, and where a volume-capped market-to-limit rests its rest
    /// (`fill_volume_capped`).
    ///
    /// `inline(always)`: so `emit_fill` is the body it always was; F0 2026-12-08, it and vike-execution's 16 marks
    /// made `#[inline]` together: core +20..+24/bar, folio 100 full +238.5/step, tick +20/quote. `TERMS` whether the
    /// book may hold terms: `false` ([`Self::emit_fill_plain`]'s) asks no impact model.
    #[inline(always)]
    pub(super) fn booked_price<const TERMS: bool>(
        &mut self,
        order: &OrderResting,
        raw_price: f64,
        (ts, mode): (i64, FillMode),
        is_maker: bool,
    ) -> f64 {
        // with no impact model the fraction is `slippage` itself (`slippage_for`'s first answer)
        let slip = if !TERMS || !self.impact_armed() {
            self.slippage
        } else {
            self.booked_impact(order, (raw_price, mode), ts, is_maker)
        };
        let px = adverse_fill_price(raw_price, order.side, slip);
        adverse_fill_amount(px, order.side, self.slippage_amount, order.is_limit_bounded()).0
    }

    /// [`Self::booked_price`]'s fraction with an impact model armed, out of line so a book given none keeps
    /// `emit_fill` the body it was: inlined there, the charge's build spilled the hot path's registers and cost
    /// every fill of every book +5 instructions (F0 2026-12-22, core +0.26/bar, folio 100 +25.85/step). Not
    /// `#[cold]`: a cold call still moved the hot path's register choice, +3 a fill (same F0).
    #[inline(never)]
    fn booked_impact(
        &mut self,
        order: &OrderResting,
        at: (f64, FillMode),
        ts: i64,
        is_maker: bool,
    ) -> f64 {
        let inverse = self.own_inverse_unit();
        let fill = self.impact_charge(order, at, is_maker, inverse);
        self.slippage_for(self.key.symbol, ts, &fill)
    }
}
