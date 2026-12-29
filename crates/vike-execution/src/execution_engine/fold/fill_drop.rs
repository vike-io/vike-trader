//! Which fills the fold takes: the symbol and ownership test, the drop reasons ([`FillDrop`]), a
//! hand trade kept out, an unproven fill parked, an unrated one held, a non-finite one refused.

use vike_model::FiniteNumbers;
use vike_model::events::FillEvent;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};

use crate::bus::EventBusFold;
use crate::execution_engine::{Engine, ExecutionClient};

use super::{FillDrop, MAX_UNPROVEN_FILLS};

#[cfg(doc)]
use vike_model::events::Event;

#[cfg(doc)]
use crate::bus::EventHandler;

impl<C: ExecutionClient> Engine<C> {
    /// order-client-id-ownership routing for a bare [`Event::Fill`] whose symbol is NOT mounted (the
    /// fill-drop hazard). True iff the fill names an order THIS engine manages (registry hit on
    /// its `order_client_id`) AND carries position truth for that order — the order's own
    /// `request.symbol` (a single-leg order on a never-mounted instrument, e.g. a deribit option
    /// ticket) or one of its `combo_legs` symbols (the real per-leg position deltas). Without it
    /// such a fill is symbol-filtered: order Filled via the wrap, `Account` flat.
    ///
    /// The combo-INSTRUMENT net print matches NEITHER arm (a combo request's `symbol` is EMPTY by
    /// `build_combo`'s contract, and the venue-minted combo id is not a leg) and deliberately
    /// stays OUT of the fold: Deribit reports one combo execution as N leg rows PLUS one
    /// aggregate net-price row under the combo instrument, and books NO position under the combo
    /// id (`vike-deribit`'s `deribit_combo_fill_probe`). Folding the net print would mint a
    /// phantom position at the net price and double-count PnL.
    ///
    /// Hot-fold budget: mounted-symbol fills short-circuit at [`Self::accepts_symbol_key`];
    /// label-less fills return on the empty check without hashing; only LABELED foreign-symbol
    /// fills pay the one registry probe. No logging on any path (the p99 gate).
    pub(super) fn owns_fill_symbol(&self, fill: &FillEvent) -> bool {
        if fill.order_client_id.is_empty() {
            return false;
        }
        let Some(mo) = self.registry.get(&fill.order_client_id) else {
            return false;
        };
        // handles: one pointer compare each, no text read
        let symbol = fill.symbol;
        symbol == mo.request.symbol || mo.request.combo_legs.iter().any(|l| l.symbol == symbol)
    }

    /// **Why the fold would DROP `fill` now, or `None` when it would book it**: the `Fill` arm's guards of
    /// [`EventHandler::on_event`] in the SAME order, read without moving anything (the dedup half is
    /// `Account::apply_fill`'s). For a caller that must not announce a fold that does not happen: the reconcile
    /// confirm asks it of every fill a held row proposes (`vike_core`'s `confirm_reconcile`). Cold, never on the fold;
    /// `crates/vike-execution/tests/engine/fill_drop_reason.rs` pins each answer against what `on_event` does.
    #[cold]
    pub fn fill_drop_reason(&self, fill: &FillEvent) -> Option<FillDrop> {
        let accepted = self.accepts_symbol_key(fill.symbol);
        let owned = self.owns_fill_symbol(fill);
        if !accepted && !owned {
            return Some(FillDrop::UntradedSymbol);
        }
        if self.is_hand_trade(fill) {
            return Some(FillDrop::HandTrade);
        }
        if self.account.kind_is_unknown_for(&fill.symbol) {
            return Some(FillDrop::UnknownContractKind);
        }
        if !accepted && self.account.has_foreign_quote() {
            return Some(FillDrop::UnknownQuoteCurrency);
        }
        if accepted
            && self.account.has_foreign_quote()
            && self.account.quote_unrated(fill.symbol)
            && !owned
        {
            return Some(FillDrop::UnratedQuote);
        }
        if !fill.numbers_finite() {
            return Some(FillDrop::NonFinite);
        }
        if fill.venue != self.account.venue {
            return Some(FillDrop::ForeignVenue);
        }
        if self.account.has_folded_fill(&fill.trade_id) {
            return Some(FillDrop::AlreadyFolded);
        }
        if self.account.before_fill_floor(fill.timestamp)
            || self.account.unprovable_fill(fill.timestamp)
        {
            return Some(FillDrop::BeforeDedupWindow);
        }
        None
    }

    /// **A trade placed by hand on a spot pair** (the spot rule, owner 2026-11-11: a hand trade in the venue's app is
    /// NOT the strategy's): a fill that names no order client id, on a symbol booked `Cash`. Every order this
    /// workspace places carries an id, and so does every fill it makes itself (a reconcile leg `EXT-…`, a settlement
    /// `resolution:…`); each spot bridge gives a fill of an order placed by hand none (bybit, okx: the venue sends
    /// none; binance and aster: an id no generator of ours mints; hyperliquid: no cloid). The empty test comes
    /// first, so a fill of ours never reaches the mode lookup, and an engine with no `Cash` row answers with two
    /// `is_empty` tests (`Account::default_margin_mode_of`).
    #[inline]
    pub(super) fn is_hand_trade(&self, fill: &FillEvent) -> bool {
        fill.order_client_id.is_empty()
            && self.account.default_margin_mode_of_key(fill.symbol) == vike_model::MarginMode::Cash
    }

    /// KEEP one hand trade on a spot pair OUT of the book ([`Self::is_hand_trade`]): nothing moves and its `trade_id`
    /// is not burned; the wallet moved and this ledger did not (`Account::note_unfolded_cash`, so the next cash pass
    /// adopts the quote coin the trade moved). Said at `info!`, once per such fill. `#[cold]` + `#[inline(never)]`:
    /// a hand trade is rare, never a per-message cost.
    #[cold]
    #[inline(never)]
    pub(super) fn keep_hand_trade_out(&mut self, fill: &FillEvent) -> EventBusFold {
        tracing::info!(
            target: "vike_execution::account",
            venue = %fill.venue,
            symbol = %fill.symbol,
            trade_id = %fill.trade_id,
            "a fill with no order client id on a spot pair (a trade placed by hand in the venue's app) is the \
             user's, not the strategy's: it is not folded into the strategy's position"
        );
        self.account.note_unfolded_cash();
        EventBusFold::Dropped
    }

    /// PARK one fill the account refused as [`crate::account::FillFold::Unproven`] (no stamp, an id the ledger
    /// does not hold, a floor standing) for the core, which holds it as a `MissingFill` row for the operator
    /// (`vike_core`'s `hold_unproven_fills`): it may be a fill the venue sends again after the `Snapshot` window
    /// left its id out, so it is never booked, and an operator's confirm of the row is refused in words
    /// ([`Self::fill_drop_reason`]). Said once at `error!` per fill (a malformed venue frame, never routine);
    /// the same trade id parked twice is one row; past [`MAX_UNPROVEN_FILLS`] the oldest goes. `#[cold]`.
    #[cold]
    #[inline(never)]
    pub(super) fn park_unproven_fill(&mut self, fill: &FillEvent) -> EventBusFold {
        if self.unproven_fills.iter().any(|f| f.trade_id == fill.trade_id) {
            return EventBusFold::Dropped;
        }
        tracing::error!(
            target: "vike_execution::account",
            venue = %fill.venue,
            symbol = %fill.symbol,
            trade_id = %fill.trade_id.text_in(self.registry.sessions()),
            order_client_id = %self.registry.sessions().display(fill.order_client_id),
            "HELD a fill that carries NO timestamp and whose trade id this account's ledger does not hold, while \
             the ledger keeps only a window of days (restored from a bounded journal Snapshot): it cannot be told from \
             a fill booked before the window, so it is NOT booked. It is held for the operator as a reconcile row"
        );
        if self.unproven_fills.len() >= MAX_UNPROVEN_FILLS {
            self.unproven_fills.remove(0);
        }
        self.unproven_fills.push(fill.clone());
        EventBusFold::Dropped
    }

    /// HOLD one externally-originated fill on a symbol the engine declared quoted in another currency and
    /// holds no rate for yet (`Account::quote_unrated`): say so at `error!` and answer [`EventBusFold::Dropped`].
    /// Nothing moves and the `trade_id` is not burned (the guard sits before the dedup insert), so the
    /// venue's own record of the fill is what reconcile raises (`MissingFill`, held for an operator under
    /// the default `quarantine`) and a redelivery once the rate stands folds it at that rate.
    /// `#[cold]` + `#[inline(never)]`: a fault transition, never a per-message cost.
    #[cold]
    #[inline(never)]
    pub(super) fn hold_unrated_fill(&self, fill: &FillEvent) -> EventBusFold {
        tracing::error!(
            target: "vike_execution::account",
            venue = %fill.venue,
            symbol = %fill.symbol,
            trade_id = %fill.trade_id.text_in(self.registry.sessions()),
            order_client_id = %self.registry.sessions().display(fill.order_client_id),
            "HELD a fill that came from outside this engine on a symbol it holds no conversion rate \
             for yet (declared quoted in another currency, not rated): folding it now would book it at \
             the venue's own unit, wrong by the whole rate. Nothing was folded; reconcile raises it \
             and it folds at the rate once the node has rated the symbol"
        );
        EventBusFold::Dropped
    }

    /// Refuse one money-lane event whose folded f64s were not all finite: count it, say so loudly,
    /// and answer [`EventBusFold::Dropped`]. The ONE policy site for [`vike_model::FiniteNumbers`] (the
    /// predicate is pure; this decides what a violation DOES).
    ///
    /// **Drop, not halt**: halting on one malformed frame would hand any single venue a kill
    /// switch over every OTHER venue in the process. Dropping costs this one event, RECOVERABLY —
    /// reconcile raises the gap as `MissingFill` / `PositionDrift` — while a folded NaN propagates
    /// through `compute_fill` into `average_price` and makes every later comparison false, so reconcile
    /// cannot even SEE the divergence.
    ///
    /// **ERROR, not warn**: no venue legitimately sends a non-finite number, so one occurrence is a
    /// venue bug or a compromised socket, and both want an operator.
    ///
    /// `#[cold]` + `#[inline(never)]` keep this formatting off the per-message fold the
    /// `p99 < 10µs` gate measures.
    #[cold]
    #[inline(never)]
    pub(super) fn refuse_nonfinite(
        &mut self,
        lane: &str,
        symbol: &str,
        order_client_id: OrderIdKey,
    ) -> EventBusFold {
        self.events_dropped_number_not_finite += 1;
        tracing::error!(
            target: "vike_execution::oms",
            lane,
            venue = %self.venue,
            symbol,
            order_client_id = %self.registry.sessions().display(order_client_id),
            "REFUSED a venue event carrying a NON-FINITE number (NaN/inf) — no venue sends this; \
             the event was dropped so it cannot poison the ledger. Treat a nonzero \
             events_dropped_number_not_finite as a venue fault or a compromised feed, and \
             reconcile the venue."
        );
        EventBusFold::Dropped
    }
}
