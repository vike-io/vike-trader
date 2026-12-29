//! The EMULATED route of an order kind the venue does not hold (decision 0275): one parent order worked
//! through ONE plain child limit at a time.
//!
//! A `pegged` order and a limit with a visible size are ORDER KINDS. Where the venue's row holds one, it is
//! sent as itself; where it does not, `vike_venues::emulation_of` names the engine's route
//! (`vike_venues::OrderEmulationKind`) and the engine works the parent with the law here: [`chase::OrderEmulationChase`]
//! for a peg, [`iceberg::OrderEmulationIceberg`] for a visible size. The law is no strategy and is mounted by no
//! name; it is the engine's own, and the live core and the simulator run the same code. Each law is an
//! `impl<B: OrderBroker> Strategy<B>` only because that is the hook set an engine already drives (the market
//! hooks, the fills, the order events, `save_state` / `load_state`). This module holds what the two laws
//! share: their config types, the child slot and the instrument's terms. The anchor a child is priced from
//! is `vike_model::OrderPegAnchor`, the one a native pegged order names too. It also holds what both ENGINES
//! share about a parent: [`OrderEmulationLaw`], built from the order on its route, [`DONE_EPS`], the slack a
//! parent is judged done by, and [`modify_refusal`], the refusal a modify of one is refused in.
//!
//! # The contract the law keeps
//!
//! * **Children go through the order seam only**: [`OrderBroker::place`] of a plain limit, [`OrderBroker::modify`]
//!   of its price, [`OrderBroker::cancel`]. A child is a plain limit, so the engine's own limit law fills it on
//!   either engine, and the law invents no price. Its label is a fixed word of the law ([`chase::LABEL`],
//!   [`iceberg::LABEL`], each `vike_venues::OrderEmulationKind`'s word): words for people, compared nowhere.
//! * **The law owns its child by the id its place returned, and re-adopts it after a restart** (decision 0313,
//!   amending 0263's items 2 and 3). [`OrderEmulationChildSlot`] is the one fold: it keeps the child's
//!   `vike_model::OrderStrategyId`, `save_state` persists it, and only an event or a fill naming that id is the
//!   child's. A restored child comes back under its own id. The engine hands its law only its own parent's
//!   children's events and fills, each under the id that child's place returned, so after a restart a
//!   non-terminal event of a child the saved state does not hold (one placed after the last save) adopts it (the
//!   crash window between a place and the next save). A
//!   live child is re-priced or cancelled, never placed again beside itself. So `load_state` marks the slot
//!   [`OrderEmulationChildSlot::restored`]: it places no new child until the engine names one or the law's adoption
//!   deadline passes ([`ADOPTION_DEADLINE_MS`] unless the engine sets another: the core sets none it ever
//!   reaches, so it never gives a child up and never cancels one after a restart), and then it pulls the child it
//!   holds first and places on the next hook. A late pass that names the child given up hands it back.
//! * **A saved state that EXISTS and does not read ENDS the parent; a missing one is a fresh parent.**
//!   Starting again would forget what the law last did (its stop, its child's ids), so the law stops in
//!   words (its state's `state_restored`, logged at `error` with the parent's order client id) and, like every
//!   law that places nothing more, pulls on its next market hook whatever its restored slot still names.
//!   The engine then ends the parent once no child lives. A `null` document (none was saved) starts as new,
//!   so a law never saves none: a state that does not ENCODE is logged at `error` and saved as one that
//!   does not read (its state's `state_saved`), which ends the parent at the restart in the same words.
//!   Both are non-generic methods of the STATE types, so the serde compiles here once and never inside
//!   `impl<B: OrderBroker> Strategy<B>` in a crate that names the broker (vike-core).
//! * **A child is never re-sized.** A modify's size is the order's TOTAL, and the law may not know what
//!   filled while it was down, so a re-price moves the price alone.
//! * **It ends by cancelling its child, never by a market order.** What is left of the parent stays
//!   unfilled.
//! * **A book-following law refuses a bar run, typed.** It places nothing on a bar and, while it has
//!   seen a bar and never a quote or book, its `ended()` is [`RefusalOrderEmulation::BarRun`]: following the
//!   book off a bar would mean inventing the book. The iceberg rests at its own fixed price and needs no
//!   book.
//! * **The venue is the engine's to judge, not the law's.** `vike_venues::emulation_of` refuses
//!   `vike_venues::EMULATION_REFUSED_VENUES` before a parent is armed, so the law takes no venue.
//! * **The instrument's grid and minimums come from the engine** (`InstrumentTerms`, read on the first
//!   market hook off the grid the pre-trade gate applies), on either engine, so every price is snapped to
//!   the instrument's own grid and no child under its minimum size or notional is ever sent.
//!
//! No queue law is added here: a passive child fills by the engine's limit law, or by its queue model
//! where a run arms one. A hidden-size queue needs L3 (decision 0045).

use serde::{Deserialize, Serialize};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    ContractValue, Fill, Grid, OrderBroker, OrderEvent, OrderEventKind, OrderPeg, OrderPegAnchor,
    OrderPlacement, OrderRequest, OrderStrategyId, Strategy, StrategyState,
};
use vike_venues::OrderEmulationKind;

// The emulated peg: one child that follows the touch, over `OrderEmulationChaseConfig`, `OrderPegAnchor`,
// `OrderEmulationChildSlot` and `RefusalOrderEmulation::BarRun`.
pub mod chase;

// The emulated visible size: fixed-price slices of a parent, one child at a time.
pub mod iceberg;

vike_errors::error_enum! {
    /// Why the NODE ended an emulated parent with some of it unfilled (its end is `crate::EmulatedEnd::Canceled` with
    /// `vike_model::events::CancelCause::Node` and this error), with its catalog id: its owner decides on the cause, a
    /// screen renders these words ([`OrderEmulationLaw::ended`]). Typed all through: a law's refusal, the iceberg's stop
    /// and the chaser's stop, each carried. ⚠ A law returns it on every drive pass of the live core, so it is no wider
    /// than it was while `Stopped` held words, 40 bytes (the refusal-frame spec's R8; `emulated_tests.rs` pins it): the
    /// refusal and both stops ride in a `Box` (the iceberg's since a `vike_errors::KeptError` carries its producer),
    /// built only on the pass that ends the parent. The words did not move: each variant's literal is the one `Stopped` wrapped around the
    /// same words.
    #[derive(Debug, Clone, PartialEq)]
    pub enum OrderEmulationEnded with ids OrderEmulationEndedId {
        /// Its law refused to work it (its terms, the instrument's at its first market hook, a bar run), `why` typed. A
        /// journal an older build wrote holds this id with the words in place of `why`, which render alike.
        Stopped { why: Box<RefusalOrderEmulation> } => carries why,
            "execution.emulated.stopped": "emulated order stopped: {why}",
        /// Its iceberg stopped and no child lives, `stop` (typed, journal format 41) the news.
        IcebergStopped { stop: Box<iceberg::OrderEmulationIcebergStop> } => carries stop,
            "execution.emulated.iceberg_stopped": "emulated order stopped: {stop}",
        /// Its chaser stopped and no child lives, `stop` (typed, as its state saves it) the news.
        ChaseStopped { stop: Box<chase::OrderEmulationChaseStop> } => carries stop,
            "execution.emulated.chase_stopped": "emulated order stopped: {stop}",
    }
}

vike_errors::error_enum! {
    /// Why a law places nothing for its parent from the start, or on a bar run, with its catalog id: its terms
    /// ([`OrderEmulationChaseConfig::validate`], [`OrderEmulationIcebergConfig::validate`]), the instrument's terms on
    /// its first market hook, or a run that feeds a book-following law bars and no book. NEVER saved: every run judges
    /// them again. The node ends a parent refused so in [`OrderEmulationEnded::Stopped`]; the words are for display.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum RefusalOrderEmulation with ids RefusalOrderEmulationId {
        /// The side is neither 1 (buy) nor -1 (sell).
        Side { side: i32 } => "execution.emulated.refusal.side": "side {side} must be 1 (buy) or -1 (sell)",
        /// The parent's size is not a number above 0.
        Size { qty: f64 } => "execution.emulated.refusal.size": "size {qty} must be more than 0",
        /// A chaser's offset is not a number.
        Offset { offset: f64 } => "execution.emulated.refusal.offset": "offset {offset} is not a number",
        /// A chaser's refresh threshold is under 0, or not a number.
        RefreshThreshold { refresh_threshold: f64 } => "execution.emulated.refusal.refresh_threshold":
            "refresh_threshold {refresh_threshold} must be 0 or more",
        /// A chaser's max chase is not a number above 0.
        MaxChase { max_chase: f64 } => "execution.emulated.refusal.max_chase":
            "max_chase {max_chase} must be more than 0",
        /// A chaser's timeout is not above 0.
        TimeoutMs { timeout_ms: i64 } => "execution.emulated.refusal.timeout_ms":
            "timeout_ms {timeout_ms} must be more than 0",
        /// An iceberg's visible size is not above 0 and at most its total.
        Visible { visible: f64, total: f64 } => "execution.emulated.refusal.visible":
            "visible {visible} must be more than 0 and at most total {total}",
        /// An iceberg's price is not a number above 0.
        Price { price: f64 } => "execution.emulated.refusal.price": "price {price} must be more than 0",
        /// An iceberg's price snaps to nothing on the instrument's grid.
        PriceOffGrid { price: f64, snapped: f64, tick: f64 } => "execution.emulated.refusal.price_off_grid":
            "price {price} snaps to {snapped} on the price grid {tick}",
        /// An iceberg's visible slice is under the instrument's minimum.
        VisibleUnderMinimum { under: OrderEmulationUnderMinimum }
            => "execution.emulated.refusal.visible_under_minimum": "the visible slice cannot go out: {under}",
        /// A chaser's first child, the parent's size, is under the instrument's minimum at its first price.
        ChildUnderMinimum { under: OrderEmulationUnderMinimum }
            => "execution.emulated.refusal.child_under_minimum": "the child cannot go out: {under}",
        /// A book-following law was fed bars and never a quote or a book: following the book off a bar would mean
        /// inventing the book.
        BarRun => "execution.emulated.refusal.bar_run":
            "this execution algorithm follows the book, and a bar has no book: run it on a tick or L2 lane",
    }
}

vike_errors::error_enum! {
    /// Why a child of a size at a price is under the instrument's minimum (`InstrumentTerms::below_minimum`), in
    /// figures rendered only at display: a law saves it in its stop
    /// ([`iceberg::OrderEmulationIcebergStop::LeftUnderMinimum`], journal format 41, and the chaser's). Its state saves
    /// it as its NUMBER (`vike_model::binary_coded_enum!`, `[place, figures]`; its name on a readable form) and reads
    /// the name a build before the numbers saved (`vike_model::lease_codes::deserialize_binary_coded`); a build before
    /// them does not read the number. Places: 0 `Size`, 1 `Notional`. ⚠ A place is the variant's place HERE and is the
    /// saved format for good: a variant is only APPENDED (never inserted, moved, removed or given a `#[serde(alias)]`);
    /// `emulated_tests.rs` pins each.
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(remote = "Self", rename_all = "snake_case")]
    pub enum OrderEmulationUnderMinimum with ids OrderEmulationUnderMinimumId {
        /// The size is under the instrument's minimum size.
        Size { qty: f64, min_qty: f64 } => "execution.emulated.under_minimum.size":
            "a child of {qty} is under the instrument's minimum size {min_qty}",
        /// The contract's notional is under the instrument's minimum notional.
        Notional { qty: f64, price: f64, notional: f64, min_notional: f64 }
            => "execution.emulated.under_minimum.notional":
            "a child of {qty} at {price} is a notional of {notional}, under the instrument's \
             minimum {min_notional}",
    }
}

vike_model::binary_coded_enum!(OrderEmulationUnderMinimum);

/// The refusal both engines refuse a modify of an emulated parent in (decision 0275: a parent is never
/// modified), `order` naming it as its engine does: the live core by its order client id, the simulator
/// by its id. Its `Display` is the words, its `error_code()` what the strategy hears.
pub fn modify_refusal(order: &str) -> crate::execution_engine::RefusalExecutionOrder {
    crate::execution_engine::RefusalExecutionOrder::EmulatedModify { order: order.to_string() }
}

/// The instrument terms the law works to, resolved once per run on its first market hook from the
/// grid the engine's own pre-trade gate applies (the broker's `instrument_grid`): live, the venue's
/// instrument properties (the run profile's `[risk]` on paper); in a backtest, the instrument data's.
/// A `0` is a term the engine does not know, and nothing is judged against it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct InstrumentTerms {
    /// The grid every price is snapped to.
    pub(crate) tick: f64,
    /// The lot a size is read on before a minimum judges it (`vike_model::position_on_lot`), and the step of that
    /// judgement's float dust (`vike_model::cap_on_step`).
    pub(crate) lot: f64,
    pub(crate) min_qty: f64,
    pub(crate) min_notional: f64,
    /// What one unit is worth (the broker's `contract_value`, the default linear unit when the engine
    /// does not say): the notional the minimum is judged on is the gate's, `order_notional`.
    pub(crate) value: ContractValue,
}

impl InstrumentTerms {
    /// The terms on `broker`'s grid for the mounted symbol: the grid is always the instrument's.
    pub(crate) fn resolve<B: OrderBroker>(broker: &B) -> Self {
        let grid = broker.instrument_grid(vike_model::SymbolId::OWN);
        let term = |pick: fn(&Grid) -> Option<f64>| {
            grid.as_ref().and_then(pick).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0)
        };
        Self {
            tick: term(|g| g.tick_size),
            lot: term(|g| g.lot_size),
            min_qty: term(|g| g.min_qty),
            min_notional: term(|g| g.min_notional),
            value: broker.contract_value(vike_model::SymbolId::OWN).unwrap_or_default(),
        }
    }

    /// Why a child of `qty` at `price` is under the instrument's minimum size or notional; `None` when it
    /// clears both. The notional is the contract's ([`ContractValue::order_notional`], the pre-trade gate's
    /// number): `qty · price · u` on a linear contract, the dollars `qty · u` on an inverse one, whose minimum a
    /// price-times-quantity figure overstated by the price.
    ///
    /// The size is read on its lot first (`vike_model::position_on_lot`), and each minimum is a floor that admits the
    /// float dust of its judgement and no real lot (`vike_model::cap_on_step`, decision 0346): a billionth of a lot, or
    /// the ulps of `scale`, what the size was cut from. A remainder carries its parent's dust, so the iceberg passes its
    /// total and the chaser its parent's size; a size checked as stated passes itself.
    ///
    /// How often: once per child a law is about to place, and once per iceberg slice for its remainder.
    pub(crate) fn below_minimum(
        &self,
        qty: f64,
        price: f64,
        scale: f64,
    ) -> Option<OrderEmulationUnderMinimum> {
        let qty = vike_model::position_on_lot(qty, Some(self.lot));
        if self.min_qty > vike_model::cap_on_step(qty, scale, self.lot) {
            return Some(OrderEmulationUnderMinimum::Size { qty, min_qty: self.min_qty });
        }
        let notional = self.value.order_notional(qty, price);
        let (worth, lot_worth) =
            (self.value.order_notional(scale, price), self.value.order_notional(self.lot, price));
        (self.min_notional > vike_model::cap_on_step(notional, worth, lot_worth)).then_some(
            OrderEmulationUnderMinimum::Notional {
                qty,
                price,
                notional,
                min_notional: self.min_notional,
            },
        )
    }
}

/// A limit chaser's terms: work `qty` on `side` with one child priced off `anchor` and `offset`. An
/// emulated pegged order is `refresh_threshold: 0.0, max_chase: None, timeout_ms: None`: a peg carries no
/// field for the other three (decision 0275).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrderEmulationChaseConfig {
    /// +1 buy / -1 sell.
    pub side: i32,
    /// The parent's whole size.
    pub qty: f64,
    pub anchor: OrderPegAnchor,
    /// Price units, signed as in [`OrderPegAnchor::price`].
    pub offset: f64,
    /// Re-price only when the anchored price is at least this far from the child's; `0` re-prices on every
    /// move, which is the emulated peg.
    pub refresh_threshold: f64,
    /// How far the child may move AGAINST the parent from its first price (a buy up, a sell down); past it
    /// the chaser cancels its child and stops. `None`: no bound.
    pub max_chase: Option<f64>,
    /// Engine milliseconds from the first placement after which the chaser cancels its child and stops.
    /// `None`: no limit.
    pub timeout_ms: Option<i64>,
}

impl OrderEmulationChaseConfig {
    /// The terms refused, typed, or `Ok` when they can run.
    pub fn validate(&self) -> Result<(), RefusalOrderEmulation> {
        parent_refusal(self.side, self.qty)?;
        if !self.offset.is_finite() {
            return Err(RefusalOrderEmulation::Offset { offset: self.offset });
        }
        if !(self.refresh_threshold.is_finite() && self.refresh_threshold >= 0.0) {
            let refresh_threshold = self.refresh_threshold;
            return Err(RefusalOrderEmulation::RefreshThreshold { refresh_threshold });
        }
        if let Some(max_chase) = self.max_chase.filter(|m| !(m.is_finite() && *m > 0.0)) {
            return Err(RefusalOrderEmulation::MaxChase { max_chase });
        }
        if let Some(timeout_ms) = self.timeout_ms.filter(|t| *t <= 0) {
            return Err(RefusalOrderEmulation::TimeoutMs { timeout_ms });
        }
        Ok(())
    }
}

/// An iceberg executor's terms: work `total` on `side` at `price`, showing at most `visible` at once and
/// resting the next slice after each slice fills.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrderEmulationIcebergConfig {
    /// +1 buy / -1 sell.
    pub side: i32,
    /// The parent's whole size.
    pub total: f64,
    /// The size of each slice; the last slice is what remains.
    pub visible: f64,
    /// The limit price every slice rests at.
    pub price: f64,
}

impl OrderEmulationIcebergConfig {
    /// The terms refused, typed, or `Ok` when they can run.
    pub fn validate(&self) -> Result<(), RefusalOrderEmulation> {
        parent_refusal(self.side, self.total)?;
        if !(self.visible.is_finite() && self.visible > 0.0 && self.visible <= self.total) {
            return Err(RefusalOrderEmulation::Visible {
                visible: self.visible,
                total: self.total,
            });
        }
        if !(self.price.is_finite() && self.price > 0.0) {
            return Err(RefusalOrderEmulation::Price { price: self.price });
        }
        Ok(())
    }
}

/// Log once, at `error` with the parent's order client id, that law `law`'s saved state does not read after a
/// restart (`why`: the decoder's words): the one copy of that line, which each law's `state_restored`
/// (`chase::OrderEmulationChaseState::state_restored`, `iceberg::OrderEmulationIcebergState::state_restored`) says.
/// The law then reduces its authority (decision 0013) instead of working the parent again from a state it does not
/// have, and stops typed, its `StateUnread` holding those words.
#[cold]
#[inline(never)]
fn state_unread(law: &str, order_client_id: OrderIdKey, why: &str) {
    tracing::error!(
        ?order_client_id,
        law,
        "emulated order {order_client_id:?} ({law}): its saved state does not read after a restart \
         ({why}); it places nothing more, pulls its child and ends"
    );
}

/// What a law saves in place of a state that does not encode (`why`), logged once at `error` with the parent's
/// order client id: [`STATE_UNSAVED`], the one copy each law's `state_saved` falls back to. That one EXISTS and
/// reads as no law's state, so a restart ends the parent and cancels its child (`state_restored`); saving nothing
/// would leave the journal's `null`, a fresh parent that works its whole size again beside the live child.
#[cold]
#[inline(never)]
fn state_unsaved(law: &str, order_client_id: OrderIdKey, why: &str) -> StrategyState {
    tracing::error!(
        ?order_client_id,
        law,
        "emulated order {order_client_id:?} ({law}): its state does not save ({why}); a restart \
         ends it and cancels its child instead of working it again"
    );
    StrategyState::from_json_value(&serde_json::Value::from(STATE_UNSAVED))
}

/// The state [`state_unsaved`] saves in place of one that does not encode: a word, which no law's state reads as.
const STATE_UNSAVED: &str = "this emulated order's state did not save";

/// **A law's saved STOP as its state reads it** (`T`, a stop its state saves as its number:
/// `vike_model::binary_coded_enum!`): its place, or `[place, figures]`; its name, or `{name: figures}`, as a build
/// before the numbers saved it; or, for the free words a stop was saved in before it was typed, `words` (it stays
/// stopped, its words dropped: the owner's Q1 of 2026-12-12). A place this build does not declare, and a named stop it
/// does not, do not read, and the state with them: the law's `state_restored` then ends the parent. Not serde's
/// `untagged`: that buffers the value, and a buffered reader calls itself human-readable, which reads no place.
fn stop_saved<'de, T, D>(saved: D, words: T) -> Result<Option<T>, D::Error>
where
    T: vike_model::lease_codes::LeaseCodedRead<'de>,
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, IntoDeserializer, Visitor, value};
    use vike_model::lease_codes::deserialize_binary_coded;

    struct Saved<T>(T);

    impl<'de, T: vike_model::lease_codes::LeaseCodedRead<'de>> Visitor<'de> for Saved<T> {
        type Value = Option<T>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a law's stop: its place, its name, or the words it was saved in")
        }
        fn visit_none<E: de::Error>(self) -> Result<Option<T>, E> {
            Ok(None)
        }
        fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Option<T>, D::Error> {
            d.deserialize_any(self)
        }
        fn visit_u64<E: de::Error>(self, place: u64) -> Result<Option<T>, E> {
            deserialize_binary_coded(place.into_deserializer()).map(Some)
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<Option<T>, A::Error> {
            deserialize_binary_coded(value::SeqAccessDeserializer::new(seq)).map(Some)
        }
        fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Option<T>, A::Error> {
            T::derived_deserialize(value::MapAccessDeserializer::new(map)).map(Some)
        }
        // a unit stop's name, or words: text that names no unit stop was saved before the stop was typed
        fn visit_str<E: de::Error>(self, name: &str) -> Result<Option<T>, E> {
            let named =
                T::derived_deserialize(IntoDeserializer::<value::Error>::into_deserializer(name));
            Ok(Some(named.unwrap_or(self.0)))
        }
    }

    saved.deserialize_option(Saved(words))
}

/// The side and size every parent needs.
fn parent_refusal(side: i32, qty: f64) -> Result<(), RefusalOrderEmulation> {
    if side != 1 && side != -1 {
        return Err(RefusalOrderEmulation::Side { side });
    }
    if !(qty.is_finite() && qty > 0.0) {
        return Err(RefusalOrderEmulation::Size { qty });
    }
    Ok(())
}

/// Relative slack when a filled size is judged against its whole size: the ONE slack both engines end a
/// parent by (the live core's book and the simulator's), and the one every law here judges a child or a
/// slice by (chase's progress, iceberg's remainder, a slot's child). An ABSOLUTE quantity tolerance is
/// another rule (`crate::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE`).
pub const DONE_EPS: f64 = 1e-9;

/// **The law that works one parent**, built from the order itself: a [`chase::OrderEmulationChase`] for a
/// [`OrderEmulationKind::Chase`] route (the request's peg, `Best` at `0` when it names none), an
/// [`iceberg::OrderEmulationIceberg`] for [`OrderEmulationKind::Iceberg`] (the request's visible size and price,
/// `0` when absent, which its own terms then refuse). The live core and the simulator both build it
/// here, so a knob added to a config reaches both engines or neither.
pub enum OrderEmulationLaw {
    Chase(Box<chase::OrderEmulationChase>),
    Iceberg(Box<iceberg::OrderEmulationIceberg>),
}

impl OrderEmulationLaw {
    /// The law of `req` on `route`, giving a restored child up after `deadline_ms` of engine time
    /// (`OrderEmulationChase::adoption_deadline`): the live core passes `i64::MAX` (never, so a restart never
    /// cancels a child) unless its book knows no child lives; the simulator passes
    /// [`ADOPTION_DEADLINE_MS`], each law's default.
    #[must_use]
    pub fn of(req: &OrderRequest, route: OrderEmulationKind, deadline_ms: i64) -> Self {
        match route {
            OrderEmulationKind::Chase => {
                let peg = req.peg.unwrap_or(OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 });
                let config = OrderEmulationChaseConfig {
                    side: req.side,
                    qty: req.qty,
                    anchor: peg.anchor,
                    offset: peg.offset,
                    refresh_threshold: 0.0,
                    max_chase: None,
                    timeout_ms: None,
                };
                OrderEmulationLaw::Chase(Box::new(
                    chase::OrderEmulationChase::new(config)
                        .adoption_deadline(deadline_ms)
                        .for_order(req.order_client_id),
                ))
            }
            OrderEmulationKind::Iceberg => {
                let config = OrderEmulationIcebergConfig {
                    side: req.side,
                    total: req.qty,
                    visible: req.display_quantity.unwrap_or(0.0),
                    price: req.price.unwrap_or(0.0),
                };
                OrderEmulationLaw::Iceberg(Box::new(
                    iceberg::OrderEmulationIceberg::new(config)
                        .adoption_deadline(deadline_ms)
                        .for_order(req.order_client_id),
                ))
            }
        }
    }

    /// The fixed label its children are placed with ([`chase::LABEL`], [`iceberg::LABEL`]): words for people.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            OrderEmulationLaw::Chase(_) => chase::LABEL,
            OrderEmulationLaw::Iceberg(_) => iceberg::LABEL,
        }
    }

    /// The route it works.
    #[must_use]
    pub fn route(&self) -> OrderEmulationKind {
        match self {
            OrderEmulationLaw::Chase(_) => OrderEmulationKind::Chase,
            OrderEmulationLaw::Iceberg(_) => OrderEmulationKind::Iceberg,
        }
    }

    /// Why it places nothing (more), typed, or `None` while it works: what the node ends its parent with once no child
    /// lives, and, before any hook, what refuses the parent at its start. The law's refusal, its iceberg's stop or its
    /// chaser's stop, each carried ([`OrderEmulationEnded`]).
    #[must_use]
    pub fn ended(&self) -> Option<OrderEmulationEnded> {
        match self {
            OrderEmulationLaw::Chase(l) => l.ended(),
            OrderEmulationLaw::Iceberg(l) => l.ended(),
        }
    }

    /// The hooks an engine drives it through, on the engine's own broker `B`.
    pub fn hooks<B: OrderBroker>(&mut self) -> &mut dyn Strategy<B> {
        match self {
            OrderEmulationLaw::Chase(l) => l.as_mut(),
            OrderEmulationLaw::Iceberg(l) => l.as_mut(),
        }
    }

    /// Its `save_state` (the slot and its progress) as the JSON document the journal keeps. A law always
    /// saves one (its state's `state_saved`: a state that does not encode is saved as `STATE_UNSAVED`), so the
    /// `Null` a fresh parent restores from is never written for a working law. The state is msgpack with field
    /// names (`vike_model::StrategyState`), our types as their numbers (its stop's place, an error param's code),
    /// and the document is those bytes as JSON: the journal's codec reads it into the law's typed row
    /// (`vike_journal`'s format 44), and the core restores the law from it. No broker: the save names none, so the
    /// core's generic code builds no serde of its own for it.
    #[must_use]
    pub fn saved(&self) -> serde_json::Value {
        match self {
            OrderEmulationLaw::Chase(l) => l.p.state_saved(l.order_client_id),
            OrderEmulationLaw::Iceberg(l) => l.st.state_saved(l.order_client_id),
        }
        .to_json_value()
        .unwrap_or(serde_json::Value::Null)
    }
}

/// How long a slot restored by `load_state` waits for the engine to name its child, in engine
/// milliseconds from the first market hook after the restart: 60 seconds, the maker's own window for
/// a restored quote (`vike_market_making`'s `RESTORED_QUOTE_VERIFY_MS`). Until an order event names a
/// child or this passes, the slot places no new child ([`OrderEmulationChildSlot::restored`]). The DEFAULT of each
/// law's `adoption_deadline`; the live core passes `i64::MAX`, so a restart never gives a child up.
pub const ADOPTION_DEADLINE_MS: i64 = 60_000;

/// The ONE resting child a law owns, by the id its place returned (decision 0313). Serde so a law's
/// `save_state` carries it, the id included.
///
/// **An event or a fill is the slot's only when it names the slot's child by its id**
/// ([`OrderEvent::order_strategy_id`], [`Fill::order_strategy_id`]): the slot learns the id at the place
/// ([`OrderBroker::place`] returns it), so a late event or fill of an older child names another id and neither
/// frees nor ends the current one. The engine hands its law only its own parent's children's events and fills,
/// each under the id that child's place returned; the one id the slot takes without having placed it is a child
/// the engine names after a restart ([`OrderEmulationChildSlot::on_order_event`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OrderEmulationChildSlot {
    /// A child rests: placed here, restored by `load_state`, or adopted.
    #[serde(default)]
    pub live: bool,
    /// The child's limit price as last sent; `None` while free and after an adoption until re-priced.
    #[serde(default)]
    pub price: Option<f64>,
    /// The child's size as placed; `None` while free and for an adopted child, whose size is unknown.
    #[serde(default)]
    pub qty: Option<f64>,
    /// How much of the live child has filled, as heard on `on_fill`.
    #[serde(default)]
    pub filled: f64,
    /// The live child's id: the one its place returned, or the one an adopting event named. `None` while free,
    /// and for a child a state saved before the id restores, until the engine names it.
    #[serde(default)]
    child: Option<OrderStrategyId>,
    /// Restored by `load_state` and not yet named by the engine ([`OrderEmulationChildSlot::restored`]). Never
    /// saved: it is this run's own doubt about what the saved state says.
    #[serde(skip)]
    awaiting: bool,
    /// Engine milliseconds of the first market hook that found the slot awaiting.
    #[serde(skip)]
    awaiting_since: Option<i64>,
    /// The deadline gave a RESTORED child up ([`OrderEmulationChildSlot::confirmed`]) with nobody having named it,
    /// so its fate is unknown: a late pass may still name it. Never saved.
    #[serde(skip)]
    released: bool,
}

impl OrderEmulationChildSlot {
    /// The slot a saved state names, with none of this run's own doubt: what its serde reads back, and what a journal
    /// row of a law's state reads back (`vike_journal`'s law rows, journal format 44).
    #[must_use]
    pub fn saved(
        live: bool,
        price: Option<f64>,
        qty: Option<f64>,
        filled: f64,
        child: Option<OrderStrategyId>,
    ) -> Self {
        Self { live, price, qty, filled, child, ..Self::default() }
    }

    /// The live child's id, as saved: `None` while free, and for a child a state saved before the id restores.
    #[must_use]
    pub fn child(&self) -> Option<OrderStrategyId> {
        self.child
    }

    /// Mark the slot as restored from saved state, live or free. The saved state may be stale in
    /// both directions: a child it records may have died while the daemon was down, and a child placed
    /// after the last save is one it does not record. So until an order event names a child
    /// ([`OrderEmulationChildSlot::on_order_event`]: its own, or one to adopt) or the deadline
    /// [`OrderEmulationChildSlot::confirmed`] is given passes (pull the child it holds, then free),
    /// [`OrderEmulationChildSlot::place`] sends nothing. A restored live child may still be re-priced in the
    /// meantime.
    pub fn restored(&mut self) {
        self.awaiting = true;
        self.awaiting_since = None;
    }

    /// Whether a NEW child may be placed now; a law calls it on every market hook. While the slot
    /// awaits adoption the first call starts the clock and `deadline_ms` of engine time later
    /// ([`ADOPTION_DEADLINE_MS`] is the default) the slot gives up: it cancels the child it holds, by
    /// its id, so no new child can stand beside it, and frees itself. It still answers `false` on that
    /// hook, so the cancel goes out before any new child: the next hook places. A late event of the
    /// child given up still adopts it ([`OrderEmulationChildSlot::on_order_event`]).
    pub fn confirmed<B: OrderBroker>(&mut self, broker: &mut B, deadline_ms: i64) -> bool {
        if !self.awaiting {
            return true;
        }
        let now = broker.now();
        if now - *self.awaiting_since.get_or_insert(now) < deadline_ms {
            return false;
        }
        if let Some(child) = self.child {
            broker.cancel(child);
        }
        self.free();
        self.released = true;
        false
    }

    /// Let the child go.
    fn free(&mut self) {
        *self = Self::default();
    }

    /// Rest a NEW child labelled `label` and keep the id its place returns. Sends nothing and returns
    /// `false` while a child is live or the slot awaits adoption.
    pub fn place<B: OrderBroker>(
        &mut self,
        broker: &mut B,
        label: &str,
        side: i32,
        qty: f64,
        price: f64,
    ) -> bool {
        if self.live || self.awaiting {
            return false;
        }
        let child = broker.place(
            vike_model::SymbolId::OWN,
            label,
            side,
            qty,
            OrderPlacement::Limit { price },
            false,
        );
        *self = Self {
            live: true,
            price: Some(price),
            qty: Some(qty),
            child: Some(child),
            ..Self::default()
        };
        true
    }

    /// Move the live child to `price` in place, its size untouched. Nothing is sent while free, when
    /// the price is the one last sent, or for a restored child whose id the engine has not named yet.
    pub fn reprice<B: OrderBroker>(&mut self, broker: &mut B, price: f64) {
        let Some(child) = self.child.filter(|_| self.live) else { return };
        if self.price == Some(price) {
            return;
        }
        broker.modify(child, None, Some(price), None);
        self.price = Some(price);
    }

    /// Pull the child the slot holds, live or restored, by its id; the slot is free at once. A restored
    /// slot keeps awaiting: every law that pulls its child places nothing more, so a child the engine
    /// names after this (one the saved state did not hold) is adopted and pulled on the law's next hook.
    pub fn cancel<B: OrderBroker>(&mut self, broker: &mut B) {
        if let Some(child) = self.child {
            broker.cancel(child);
        }
        let (awaiting, awaiting_since) = (self.awaiting, self.awaiting_since);
        *self = Self { awaiting, awaiting_since, ..Self::default() };
    }

    /// Count a fill of the live child (one naming its id); the slot frees once the placed size has filled.
    /// A fill of any other order is not the child's, and an adopted child (size unknown) is freed only by its
    /// terminal event.
    pub fn on_fill(&mut self, fill: &Fill) {
        if !self.live || self.child.is_none() || fill.order_strategy_id != self.child {
            return;
        }
        self.filled += fill.size;
        // A relative tolerance, so partial fills that sum to the size in floats free the slot.
        if self.qty.is_some_and(|q| self.filled >= q * (1.0 - DONE_EPS)) {
            self.free();
        }
    }

    /// Fold one order event; `true` when it is the slot's: it names the slot's child by its id. A
    /// terminal event frees the slot; a refused re-price forgets the price sent.
    ///
    /// After a restart the engine's word is the authority, for a child the slot does not hold (one
    /// placed after the last save). While the slot awaits adoption, or once the deadline gave a restored
    /// child up and the slot is still free, a NON-terminal event of such a child ADOPTS it (live, price
    /// and size unknown until the law re-prices it; the one given up comes back so too), so nothing is
    /// placed beside it. While a slot that holds NO child awaits, a terminal event of such a child is the
    /// engine's word that it ended: the slot awaits no more. A slot holding its own child waits for that
    /// child's word. Either way the slot awaits no more once an event is its own.
    pub fn on_order_event(&mut self, event: &OrderEvent) -> bool {
        let Some(id) = event.order_strategy_id else { return false };
        let terminal = event.kind.is_terminal();
        let own = self.child == Some(id);
        let adopted = !own && !terminal && (self.awaiting || (self.released && !self.live));
        let missed_end = !own && terminal && self.awaiting && self.child.is_none();
        if !own && !adopted && !missed_end {
            return false;
        }
        if terminal {
            self.free();
        } else if adopted {
            // A child the slot holds no price or size for.
            *self = Self { live: true, child: Some(id), ..Self::default() };
        } else {
            (self.awaiting, self.awaiting_since, self.released) = (false, None, false);
            if matches!(
                event.kind,
                OrderEventKind::ModifyDenied { .. } | OrderEventKind::ModifyRejected { .. }
            ) {
                // A refused re-price did not move the child (decision 0305's defect 1): the price the slot sent is
                // not the one resting, so it forgets it and the next `reprice` sends its target again.
                self.price = None;
            }
        }
        true
    }
}

// These unit tests drive `vike_model::strategy::OrderBrokerMock`, so they say what the law ASKS for; what an engine does
// with it is the engines' own suites.
#[path = "emulated_tests.rs"]
#[cfg(test)]
mod emulated_tests;
