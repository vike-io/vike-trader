//! Commission: the `UnderlyingSource` seam and `commission_for`, the one commission decision every fill takes.

use std::sync::{Arc, LazyLock};

use vike_fills::broker_sim::commission;
use vike_marketdata::Symbol;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    CommissionSchedule, ContractValue, NotionalKind, OrderCommissions, OrderResting, Venue,
};

use super::{ExecutionClientPaper, paper_contract_value};
use crate::refusals::RefusalPaperOrder;

/// An optional UNDERLYING/index-price source for the paper book: `(venue, symbol, ts) -> Option<f64>`, the
/// venue and the symbol typed (a source compares them, never their text),
/// mirroring `vike_simulator::StrategyEngineConfig::properties`' `(venue, symbol, ts) -> Option<_>` shape
/// (PR-2a). It supplies the underlying (index) price a Deribit-options
/// [`CommissionSchedule::PercentOfUnderlying`] fill needs to book the ACCURATE
/// `min(0.03% × underlying, 12.5% × premium)` commission via
/// [`CommissionSchedule::commission_with_underlying`] instead of the premium-only approximation the paper
/// fill site otherwise degrades to — which understates the true commission ~20x for options priced well
/// below their underlying (see [`vike_model::CommissionSchedule`]'s module note on the residual paper gap).
///
/// `None` (every constructor today), or a source that does not price an option at submit, makes the
/// book REFUSE an order on an option its `PercentOfUnderlying` schedule charges
/// ([`super::unpriced_option_refusal`]): never charged on the premium. Every other commission shape and
/// symbol books the previous number bit-for-bit. See [`ExecutionClientPaper::commission_for`].
pub(super) type UnderlyingSource = Arc<dyn Fn(Venue, Symbol, i64) -> Option<f64> + Send + Sync>;

/// **What the catalog and the engine said of this book's OWN symbol, read once and kept while they ADMIT
/// it** (`ExecutionClientPaper::own_facts`), so a submit and a fill of it ask no name: no fiat-quote
/// refusal (or the one the book was told to take, an own-mark pair of its account currency:
/// `ExecutionClientPaper::with_account_currency`), its [`ExecutionClientPaper::unit`], and whether its option
/// commission needs the underlying source at each submit. A refusal is never kept: a symbol the operator's kept-list refresh admits later is admitted
/// then, as the refusal's words promise. A statement of a unit (`on_contract_value`) drops them.
/// shortcut: a kept-list refresh that changes an ADMITTED instrument's unit or quote currency is not
/// followed until the book is rebuilt; upgrade if the catalog ever signals a change.
#[derive(Clone, Copy)]
pub(super) struct OwnFacts {
    /// What one unit of the symbol is worth (the fee's and the book walk's, `client/book_fill.rs`).
    pub(super) unit: ContractValue,
    /// `super::unpriced_option_refusal` refuses it unless the underlying source prices it at the submit.
    pub(super) priced_by_source: bool,
}

impl OwnFacts {
    /// [`ExecutionClientPaper::inverse_unit`] of the symbol.
    pub(super) fn inverse(self) -> Option<ContractValue> {
        Some(self.unit).filter(|value| value.kind == NotionalKind::Inverse)
    }
}

impl ExecutionClientPaper {
    /// [`OwnFacts`] of this book's own symbol: the kept ones, else read by name now and kept when they
    /// admit it; `None` while it is refused. `#[inline]`: the kept ones (every order after the first) are a copy in
    /// the caller's frame.
    #[inline]
    pub(super) fn own_facts(&mut self) -> Option<OwnFacts> {
        if self.own_facts.is_some() {
            return self.own_facts;
        }
        self.read_own_facts()
    }

    /// [`Self::inverse_unit`] of this book's own symbol: from the facts its submit read ([`Self::own_facts`]),
    /// else by name. A fill's commission, its impact charge and its volume cap read this one answer.
    #[inline]
    pub(super) fn own_inverse_unit(&mut self) -> Option<ContractValue> {
        self.own_facts().map_or_else(|| self.inverse_unit(self.key.symbol), OwnFacts::inverse)
    }

    /// [`Self::own_facts`] while none are kept.
    #[inline(never)]
    fn read_own_facts(&mut self) -> Option<OwnFacts> {
        let symbol = self.key.symbol;
        // the one refusal a book told its account's currency takes: its own symbol, that currency's own-mark pair
        let own_mark = self
            .terms
            .as_ref()
            .and_then(|terms| terms.account_currency)
            .and_then(|account| super::own_mark_quote(self.venue, symbol, account));
        // ...and a book told its own symbol is converted (`ExecutionClientPaper::with_converted_quote`) takes it whole
        let converted = self.terms.as_ref().is_some_and(|terms| terms.commission_asset.is_some());
        if (own_mark.is_some()
            || converted
            || super::foreign_quote_refusal(self.venue, symbol).is_none())
            && let Ok(unit) = self.unit(symbol)
        {
            let priced_by_source =
                super::unpriced_option_refusal(self.venue, symbol, self.commission_schedule)
                    .is_some();
            self.own_facts = Some(OwnFacts { unit, priced_by_source });
            // ...and its fills state that quote (`Self::commission_asset_of`); the terms exist: they told the book
            // its account's currency. A book that states a quote at all (this one, or the one it was told:
            // `ExecutionClientPaper::with_converted_quote`) states the account's own currency instead when its
            // commission is a bare money amount of it (a rate beside the amount keeps the quote: the amount is
            // written in quote money where the rate changes, `Self::state_commission_in_quote`)
            if let Some(terms) = self.terms.edit(&mut self.busy).as_mut() {
                if let Some(quote) = own_mark {
                    terms.commission_asset = Some(quote);
                }
                if terms.commission_asset.is_some()
                    && terms.commission_stated.is_none()
                    && let Some(account) = terms.commission_in_account_currency
                {
                    terms.commission_asset = Some(account);
                }
            }
        }
        self.own_facts
    }

    /// **The book's schedule written in QUOTE money at `rate`** (`ExecutionClient::on_quote_rate`: the
    /// account-currency units one unit of its symbol's quote is worth), for a book whose schedule's money amount is
    /// the ACCOUNT's beside a rate (`PaperTerms::commission_stated`, the owner's word of 2026-12-27). The shared
    /// law's one call here (`vike_model::CommissionSchedule::in_quote`), from the schedule as the venue states it,
    /// so no rewrite compounds; a rate the law refuses keeps the schedule the book had. Every other book: nothing.
    ///
    /// How often: once per new rate of the book's symbol (a bar of its rate pair on history, the node's rate timer
    /// live, the boot restore). Never per fill, per bar or per quote: a fill reads the one schedule as before.
    #[cold]
    #[inline(never)]
    pub(super) fn state_commission_in_quote(&mut self, rate: f64) {
        let stated = self.terms.as_ref().and_then(|terms| terms.commission_stated);
        if let Some(quoted) = stated.and_then(|stated| stated.in_quote(rate)) {
            self.commission_schedule = Some(quoted);
        }
    }

    /// **What one unit of `symbol` is worth to THIS book, or why it refuses it**: [`paper_contract_value`]'s
    /// answer by the name, else the unit the engine stated from the venue's facts for a symbol whose name
    /// fixes none (`stated_unit`: an IG epic, the owner's ruling of 2026-11-16). The refusal stands
    /// while nothing is stated.
    pub(super) fn unit(&self, symbol: Symbol) -> Result<ContractValue, RefusalPaperOrder> {
        paper_contract_value(self.venue, symbol).or_else(|why| self.stated_value(symbol).ok_or(why))
    }

    /// The unit the engine stated for `symbol` (`stated_unit`): the book's own symbol's, found by its handle (one
    /// pointer compare on a fill of the book's own symbol), `None` for any other symbol and while none is stated.
    fn stated_value(&self, symbol: Symbol) -> Option<ContractValue> {
        self.stated_unit.filter(|_| symbol == self.key.symbol)
    }

    /// [`super::unpriced_option_refusal`] for THIS book at `ts`: `None` when its [`UnderlyingSource`]
    /// prices `symbol`'s underlying then. `submit` refuses an option it would otherwise charge on the
    /// premium. shortcut: a source that prices at submit and not at the fill still charges the
    /// premium there; upgrade when a production source exists.
    pub(super) fn option_commission_refusal(
        &self,
        symbol: Symbol,
        ts: i64,
    ) -> Option<RefusalPaperOrder> {
        let why = super::unpriced_option_refusal(self.venue, symbol, self.commission_schedule)?;
        let priced = self
            .underlying_source
            .as_ref()
            .is_some_and(|src| src(self.venue, symbol, ts).is_some());
        (!priced).then_some(why)
    }

    /// [`Self::unit`] of `symbol` when it is an INVERSE contract, else `None`: the one read of the unit
    /// a fill's commission ([`Self::commission_for`]) and its currency ([`Self::commission_asset_for`]) share.
    pub(super) fn inverse_unit(&self, symbol: Symbol) -> Option<ContractValue> {
        self.unit(symbol).ok().filter(|value| value.kind == NotionalKind::Inverse)
    }

    /// [`Self::inverse_unit`] of a combo leg's `symbol`, its unit read from the catalog once per symbol and kept
    /// (`leg_units`) while the catalog admits it; a refusal is read again at the next fill, as [`Self::own_facts`]
    /// keeps none. shortcut: [`OwnFacts`]'s, a kept-list refresh changing an admitted leg's unit is not followed until
    /// the book is rebuilt; upgrade with it.
    pub(super) fn leg_inverse_unit(&mut self, symbol: Symbol) -> Option<ContractValue> {
        let unit = match self.leg_units.iter().find(|(kept, _)| *kept == symbol) {
            Some(&(_, unit)) => unit,
            None => {
                let unit = self.unit(symbol).ok()?;
                self.leg_units.push((symbol, unit));
                unit
            }
        };
        Some(unit).filter(|value| value.kind == NotionalKind::Inverse)
    }

    /// The commission for ONE leg fill of `qty` @ `px` on `symbol` (interned: the book's own `key`, or a combo
    /// leg's) at `ts`, `inverse` its [`Self::inverse_unit`]. This is the single commission decision both
    /// [`Self::emit_fill`] (single-symbol) and [`Self::emit_combo_fills`] (per combo leg) route through.
    ///
    /// - an INVERSE contract ([`paper_contract_value`]): the schedule's rate on the order's dollars,
    ///   `|qty|·u`, priced at 1, which is price-free like its notional (`ContractValue::order_notional`).
    ///   The venue charges `rate·|qty|·u/px` in the settle coin and the engine values that at the fill
    ///   price `px`: this number. It is stated in `USD` ([`Self::commission_asset_for`]).
    /// - `commission_schedule = Some(PercentOfUnderlying)` AND an [`UnderlyingSource`] is wired AND it
    ///   prices `(venue, symbol, ts)`: the ACCURATE [`CommissionSchedule::commission_with_underlying`]
    ///   (0.03%-of-underlying, premium-cap-bounded). `px` is the traded PREMIUM here (the fill
    ///   price), `underlying` comes from the source. THIS is the deliberate behavior change.
    /// - anything else: [`vike_fills::broker_sim::commission`], the simulator's own decision. With
    ///   `commission_schedule = None` (the `new` path, the r7 gate's) that is the flat `maker_commission`/`taker_commission`
    ///   rate; with a schedule it is [`CommissionSchedule::commission_on`].
    ///
    /// Every linear rate term scales by `self.multiplier` (a schedule's per-share commission and minimum do
    /// not), which every constructor leaves at `1.0`.
    ///
    /// Each call is a whole order's ONLY fill, so a per-order minimum is charged once: a book with no terms fills a
    /// single-symbol order once (`on_bar` never re-rests a partly filled one), and each combo leg is its own
    /// instrument's execution. A book with terms charges an order's pieces by [`Self::commission_in_pieces`].
    pub(super) fn commission_for(
        &self,
        is_maker: bool,
        qty: f64,
        px: f64,
        symbol: Symbol,
        ts: i64,
        inverse: Option<ContractValue>,
    ) -> f64 {
        self.commission_on(&mut OrderCommissions::default(), is_maker, qty, px, symbol, ts, inverse)
    }

    /// [`Self::commission_for`]'s body over `order`, what the fill's ORDER filled and was charged before it, which
    /// this fill advances. `inline(always)`: `commission_for` is the body it was, inlined into `emit_fill_plain`; a hint
    /// left it a call of its own, +28 instr a fill (F0 2026-12-23 against the mark: core 1000000 +1.45/bar, xv-core
    /// 100000 +6.95/bar).
    #[inline(always)]
    fn commission_on(
        &self,
        order: &mut OrderCommissions,
        is_maker: bool,
        qty: f64,
        px: f64,
        symbol: Symbol,
        ts: i64,
        inverse: Option<ContractValue>,
    ) -> f64 {
        if let Some(value) = inverse {
            // The simulator's one commission, which it books at `in_settle(fee, px)`.
            return commission(
                self.commission_schedule,
                self.maker_commission,
                self.taker_commission,
                is_maker,
                qty,
                px,
                value,
                None,
                order,
            );
        }
        // ONLY the Deribit-options `PercentOfUnderlying` shape has an underlying dimension; for every
        // other shape the underlying is irrelevant and `commission` is exact.
        // A unit the engine stated (an IG epic's `contractSize`) scales the rate as the venue's would.
        let value = self.stated_value(symbol).unwrap_or(ContractValue::linear(self.multiplier));
        // `px` is the traded premium (the fill price); `qty` the contract count. The underlying is
        // priced for a `PercentOfUnderlying` schedule only, and `commission` charges it on it.
        let underlying = match self.commission_schedule {
            Some(CommissionSchedule::PercentOfUnderlying { .. }) => {
                self.underlying_source.as_ref().and_then(|src| src(self.venue, symbol, ts))
            }
            _ => None,
        };
        commission(
            self.commission_schedule,
            self.maker_commission,
            self.taker_commission,
            is_maker,
            qty,
            px,
            value,
            underlying,
            order,
        )
    }

    /// [`Self::commission_for`] of a fill of `order` (the book's own symbol) by a book that holds opt-in terms, which
    /// can fill an order in pieces (the volume cap rests a market-to-limit's rest, the queue model rests a partial's):
    /// the order's own running commission, kept under its `qid` by an earlier piece, is advanced by this fill, so the
    /// per-order minimum is charged once per ORDER, as the simulator's `order_commissions` charges it. A `partial` fill
    /// leaves the order's remainder in the book, so its commission is kept for the remainder's fill; a whole one ends
    /// the order and keeps nothing. `forget_commission` drops what an order takes out of the book unfilled. Only the terms
    /// copy of `emit_fill` calls it (`emit_fill_with_terms`): a book with no terms charges each fill as its order's
    /// only one (F0).
    pub(super) fn commission_in_pieces(
        &mut self,
        order: &OrderResting,
        partial: bool,
        (is_maker, px, ts): (bool, f64, i64),
        inverse: Option<ContractValue>,
    ) -> f64 {
        let mut kept = if self.keeps_commission() {
            self.take_commission(order.qid)
        } else {
            OrderCommissions::default()
        };
        let symbol = self.key.symbol;
        let commission =
            self.commission_on(&mut kept, is_maker, order.size, px, symbol, ts, inverse);
        if partial && let Some(terms) = self.terms.edit(&mut self.busy).as_mut() {
            terms.order_commissions.push((order.qid, kept));
        }
        commission
    }

    /// Whether the book keeps any order's commission ([`Self::commission_in_pieces`]): read first, as `edit` marks the idle
    /// word, which a book with nothing kept has no cause to, and a book with no terms pays one pointer test.
    fn keeps_commission(&self) -> bool {
        self.terms.as_ref().is_some_and(|terms| !terms.order_commissions.is_empty())
    }

    /// What the order `qid` filled and was charged in earlier pieces, taken out of the book's terms: nothing for an
    /// order with no earlier piece.
    #[cold]
    #[inline(never)]
    fn take_commission(&mut self, qid: u64) -> OrderCommissions {
        let Some(terms) = self.terms.edit(&mut self.busy).as_mut() else {
            return OrderCommissions::default();
        };
        match terms.order_commissions.iter().position(|(key, _)| *key == qid) {
            Some(at) => terms.order_commissions.swap_remove(at).1,
            None => OrderCommissions::default(),
        }
    }

    /// Drop what the order `qid` filled in pieces, as it leaves the book unfilled (`unrest_key`, `retire_as`).
    #[inline]
    pub(super) fn forget_commission(&mut self, qid: u64) {
        if self.keeps_commission() {
            self.take_commission(qid);
        }
    }

    /// [`Self::forget_commission`] of every order keyed `order` that rests, the ones `unrest` takes out: asked before it, while
    /// the ids still name them, so its retain is the loop it was.
    #[inline]
    pub(super) fn forget_commission_named(&mut self, order: OrderIdKey) {
        if self.keeps_commission() {
            self.forget_named_kept_commission(order);
        }
    }

    /// [`Self::forget_commission_named`]'s body, while the book keeps some.
    #[cold]
    #[inline(never)]
    fn forget_named_kept_commission(&mut self, order: OrderIdKey) {
        let (ids, pending) = (&self.ids, &self.pending);
        if let Some(terms) = self.terms.edit(&mut self.busy).as_mut() {
            terms.order_commissions.retain(|(qid, _)| {
                super::id_in(ids, *qid) != Some(order) || !pending.iter().any(|o| o.qid == *qid)
            });
        }
    }

    /// The currency a fill states its commission in, `inverse` its symbol's [`Self::inverse_unit`]: `USD`
    /// for an inverse contract, whose commission [`Self::commission_for`] gives in dollars (left empty, the engine
    /// would read the settle coin and multiply it by the price again:
    /// `vike_execution::Account::commission_in_quote`); none for every other symbol, as every paper fill
    /// always said.
    pub(super) fn commission_asset_for(
        inverse: Option<ContractValue>,
    ) -> Option<vike_model::Asset> {
        // shortcut: a constant behind a `LazyLock`, the shape the interned `USD` had: MEASURED (core_stepper F0,
        // 2026-11-28) the plain `inverse.map(|_| Asset::USD)` moved the bar path +1 instr/bar through the book's
        // codegen with nothing of it on that path; drop the lock when a change to this book re-measures F0.
        static USD: LazyLock<Option<vike_model::Asset>> =
            LazyLock::new(|| Some(vike_model::Asset::USD));
        if inverse.is_some() { *USD } else { None }
    }

    /// [`Self::commission_asset_for`] of a fill of the book's OWN symbol; `TERMS` as `emit_fill_body`'s. A book that
    /// holds opt-in terms states the quote of an own-mark pair ([`ExecutionClientPaper::with_account_currency`]: its
    /// commission is in the quote, like its price; the account's currency for a money amount of it,
    /// [`ExecutionClientPaper::with_commission_in_account_currency`]); the plain copy is the plain answer and
    /// compiles nothing else.
    /// How often: once per fill. No `inline(always)` mark: a trivial accessor takes none.
    pub(super) fn commission_asset_of<const TERMS: bool>(
        &self,
        inverse: Option<ContractValue>,
    ) -> Option<vike_model::Asset> {
        if TERMS && let Some(quote) = self.terms.as_ref().and_then(|terms| terms.commission_asset) {
            return Some(quote);
        }
        Self::commission_asset_for(inverse)
    }
}
