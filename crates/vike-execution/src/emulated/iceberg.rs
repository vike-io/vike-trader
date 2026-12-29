//! The emulated visible size: work a parent of `total` at ONE fixed price, showing at most `visible` at
//! once.
//!
//! The contract the module doc of `crates/vike-execution/src/emulated.rs` states, applied to slices:
//!
//! * **One child at a time** through [`OrderEmulationChildSlot`], owned by the id its place returned and
//!   labelled [`LABEL`]. Each child is a plain limit of `min(visible, remaining)` at the configured price, so
//!   the last slice is what is left and the engine's own limit law fills every slice. A remainder that would
//!   leave a last slice under the instrument's minimum rides on the slice before it instead.
//! * **A refill only on a market hook** (bar, quote, trade, book), never inside `on_fill` or
//!   `on_order_event`: live, a slice's last fill and its `Filled` event arrive in the same fold, and the next
//!   slice is sized off the position the hook reads once both are in.
//! * **Progress is the larger of the fills heard and the position**, which the engine hands the law as
//!   the PARENT's own filled size, signed (the sum of its children's fills, never the account's
//!   position), so it counts from zero: `on_fill` undercounts fills made while the node was down
//!   (decision 0116), and the
//!   larger of the two never over-executes the parent. The next slice and "done" read it; a child is
//!   freed only by its own size filling or its terminal event, never by the position alone (a
//!   position moved by someone else would then orphan a resting child).
//! * **Re-adopts its child after a restart**: `save_state` carries the slot (its child's id included), the
//!   start position, the fills heard and any stop; a restored child comes back under its own id, and a
//!   non-terminal event of a child the saved state predates adopts it ([`OrderEmulationChildSlot::on_order_event`]).
//!   `load_state` marks the slot [`OrderEmulationChildSlot::restored`], so no new slice goes out until the core names a child or the adoption
//!   deadline passes ([`OrderEmulationChildSlot::confirmed`], asked on every market hook;
//!   [`OrderEmulationIceberg::adoption_deadline`], [`ADOPTION_DEADLINE_MS`] by default). The START refusal is
//!   never saved: a restart judges the terms again, and a saved state cannot clear it. A saved state that
//!   does not read STOPS it; a stopped executor pulls, on its next market hook, whatever its restored slot
//!   still names.
//! * **Its stop is saved TYPED** ([`OrderEmulationIcebergStop`], journal format 41): the kind and its figures, rendered
//!   in words only at display, in the words it was saved in before. A stop saved in words before format 41 reads as
//!   [`OrderEmulationIcebergStop::SavedInWords`]: it stays stopped, its words dropped (the owner's Q1 of 2026-12-12),
//!   and a `Snapshot` holding a law's state is stamped by the journal (`vike_journal`'s format 44).
//! * **Runs on bars**: the price is fixed, so it needs no book and has no bar refusal.
//! * **Refuses at the start, typed, and places nothing** (an [`RefusalOrderEmulation`]), when the terms cannot run
//!   ([`OrderEmulationIcebergConfig::validate`]). On its first market hook it takes the instrument's grid and
//!   minimums from the engine (`InstrumentTerms`, off the grid the pre-trade gate applies, on either
//!   engine) and refuses, still before any slice, a visible slice under the instrument's minimum size
//!   or notional. The price is snapped PASSIVELY to the instrument's grid (a buy down, a sell up) by the
//!   ONE model rule (`vike_model::snap_limit`, decision 0269 row 27), so the wire gets a grid price and
//!   never a price more aggressive than typed.
//! * **Stops, never re-sends**, on a refused child (venue reject or risk-gate deny) or one pulled
//!   outside it (a cancel or expiry it did not send): re-sending a refused slice loops. Only the
//!   CURRENT child's events count, matched by its id ([`OrderEmulationChildSlot::on_order_event`]): a late event of
//!   an older slice neither frees nor stops the one resting now. [`OrderEmulationIceberg::cancel`] pulls the
//!   child and stops; what is left of the parent stays unfilled.

use serde::{Deserialize, Serialize};
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    Fill, OrderBroker, OrderEvent, OrderEventKind, Strategy, StrategyState, SymbolId,
};

use super::{
    ADOPTION_DEADLINE_MS, DONE_EPS, InstrumentTerms, OrderEmulationChildSlot, OrderEmulationEnded,
    OrderEmulationIcebergConfig, OrderEmulationUnderMinimum, RefusalOrderEmulation,
};

/// The label every slice is placed with: words for people, compared nowhere. It is
/// `vike_venues::OrderEmulationKind::Iceberg`'s word.
pub const LABEL: &str = "iceberg";

vike_errors::error_enum! {
    /// Why an iceberg places nothing more once it stopped or finished, with its catalog id: SAVED TYPED in its state
    /// (`Snapshot.emulated`'s law document, journal format 41) and rendered only at display, in the words its stop
    /// was saved in before. Its START refusal is none of these: it is never saved. A refused slice carries its event's
    /// error, typed ([`OrderEmulationSliceError`]), whose words a screen renders in the stop's hole. Its state saves
    /// it as its NUMBER (`vike_model::binary_coded_enum!`: a unit stop its place, any other `[place, figures]`; its
    /// name on a readable form) and reads the name a build before the numbers saved (`super::stop_saved`); a build
    /// before them does not read the number. The places are the journal's law rows' codes (`vike_journal`):
    /// 0 `Cancelled`, 1 `Done`, 2 `LeftUnderMinimum`, 3 `SliceRejected`, 4 `SliceDenied`, 5 `ChildPulled`,
    /// 6 `StateUnread`, 7 `SavedInWords`. ⚠ A place is the variant's place HERE and is the saved format for good:
    /// never renumbered, so a variant is only APPENDED (never inserted, moved, removed or given a `#[serde(alias)]`);
    /// `iceberg_tests.rs` pins each.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(remote = "Self", rename_all = "snake_case")]
    pub enum OrderEmulationIcebergStop with ids OrderEmulationIcebergStopId {
        /// Its owner cancelled it ([`OrderEmulationIceberg::cancel`]).
        Cancelled => "execution.emulated.iceberg.cancelled": "cancelled by its owner",
        /// The whole total has filled, by the fills heard or by the position.
        Done { total: f64 } => "execution.emulated.iceberg.done":
            "done: the whole total of {total} has filled",
        /// Fills from elsewhere left less than any slice can carry.
        LeftUnderMinimum { under: OrderEmulationUnderMinimum }
            => "execution.emulated.iceberg.left_under_minimum": "what is left cannot go out: {under}",
        /// The venue refused its slice, `error` its reject's error as the event carried it (id 0,
        /// [`vike_errors::ErrorCode::UNSTATED`], when its producer stated none).
        SliceRejected { error: OrderEmulationSliceError } => "execution.emulated.iceberg.slice_rejected":
            "the venue refused a slice: {error}",
        /// The risk gate refused its slice, `error` its deny's error as the event carried it.
        SliceDenied { error: OrderEmulationSliceError } => "execution.emulated.iceberg.slice_denied":
            "the risk gate refused a slice: {error}",
        /// Its child was cancelled or expired by a hand other than its own.
        ChildPulled => "execution.emulated.iceberg.child_pulled":
            "its child was pulled outside the executor",
        /// Its saved state did not read after a restart, `why` the decoder's words.
        StateUnread { why: String } => "execution.emulated.iceberg.state_unread":
            "its saved state did not read after a restart ({why}), so it places nothing more and ends",
        /// Its stop was saved in words, before journal format 41: it stays stopped, and the words were not kept.
        SavedInWords => "execution.emulated.iceberg.saved_in_words":
            "it stopped before journal format 41, and the words it stopped in were not kept",
    }
}

vike_model::binary_coded_enum!(OrderEmulationIcebergStop);

/// A refused slice's error as its event carried it (`OrderEventKind::Rejected`'s or `Denied`'s `error`), saved typed
/// and carried as the stop's `Error` param, so a screen renders its words in the stop's hole (`vike-errors-table`). This
/// crate links no table, so its `Display` writes its id alone, and the stop's `checked_error()` is `None`. Its words are
/// KEPT (`vike_errors::KeptError`, the `ErrorCode`'s bytes): a stopped iceberg holds its stop in the state every later
/// snapshot saves, past the bounded table its event's handle points into (`crates/vike-errors/src/interned.rs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OrderEmulationSliceError(
    #[serde(with = "vike_errors::code_serde")] pub vike_errors::KeptError,
);

impl vike_errors::AsParam for OrderEmulationSliceError {
    fn as_param(&self) -> vike_errors::ParamValue {
        vike_errors::ParamValue::error(self.0.code())
    }
}

impl std::fmt::Display for OrderEmulationSliceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error {:#018x}", self.0.id().0)
    }
}

/// `OrderEmulationIcebergState::stopped` as saved (`super::stop_saved`): its typed stop, by its number or its name,
/// or, saved before journal format 41, its words, read as [`OrderEmulationIcebergStop::SavedInWords`].
fn stop_or_words<'de, D: serde::Deserializer<'de>>(
    saved: D,
) -> Result<Option<OrderEmulationIcebergStop>, D::Error> {
    super::stop_saved(saved, OrderEmulationIcebergStop::SavedInWords)
}

/// The durable half, persisted through `save_state`, and journaled as a positional row (`vike_journal`'s law rows,
/// journal format 44), so its fields are public.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OrderEmulationIcebergState {
    #[serde(default)]
    pub slot: OrderEmulationChildSlot,
    /// `position(SymbolId::OWN)` when the executor first ran; the delta from it is filled parent.
    #[serde(default)]
    pub start_position: Option<f64>,
    /// Every fill size heard on `on_fill`.
    #[serde(default)]
    pub heard: f64,
    /// Why nothing more is placed once it stopped or finished. The START refusal is not here.
    #[serde(default, deserialize_with = "stop_or_words")]
    pub stopped: Option<OrderEmulationIcebergStop>,
}

impl OrderEmulationIcebergState {
    /// What the iceberg of parent `order_client_id` saves (its `save_state`, `OrderEmulationLaw::saved`): this
    /// state, or, when it does not encode, the stand-in that ends the parent at the restart (`super::state_unsaved`,
    /// logged). Non-generic and out of line: the serde compiles here, not in a crate that names the broker.
    #[inline(never)]
    pub(super) fn state_saved(&self, order_client_id: OrderIdKey) -> StrategyState {
        StrategyState::of(self)
            .unwrap_or_else(|why| super::state_unsaved(LABEL, order_client_id, &why))
    }

    /// The iceberg's state as a restart reads it (its `load_state`): `Ok(None)` when none was saved (the journal's
    /// `null`: a fresh parent), `Ok(Some)` when it reads, and `Err` with the decoder's words when a state exists and
    /// does not read, logged once (`super::state_unread`). Non-generic and out of line, as [`Self::state_saved`].
    #[inline(never)]
    fn state_restored(
        state: &StrategyState,
        order_client_id: OrderIdKey,
    ) -> Result<Option<Self>, String> {
        state
            .read::<Option<Self>>()
            .inspect_err(|why| super::state_unread(LABEL, order_client_id, why))
    }
}

/// Work `config.total` at `config.price` in slices of at most `config.visible`, one child at a time.
#[derive(Debug, Clone)]
pub struct OrderEmulationIceberg {
    /// The terms as typed; the price is snapped to the grid once the instrument's terms are known.
    pub(crate) config: OrderEmulationIcebergConfig,
    /// Engine milliseconds a restored slot waits for the engine to name its child
    /// ([`OrderEmulationChildSlot::confirmed`]).
    deadline_ms: i64,
    /// The terms refused, at construction or by the instrument's terms on the first market hook:
    /// judged again by every run and never saved.
    refused: Option<RefusalOrderEmulation>,
    /// The instrument's terms and the price snapped to their grid, read on the first market hook.
    armed: Option<(InstrumentTerms, f64)>,
    /// The parent's order client id, named by the log line of a restore that cannot read its state.
    pub(super) order_client_id: OrderIdKey,
    pub(super) st: OrderEmulationIcebergState,
}

impl OrderEmulationIceberg {
    /// Build the executor; terms it cannot run are held as its refusal ([`Self::ended`]), and it places nothing.
    pub fn new(config: OrderEmulationIcebergConfig) -> Self {
        let refused = config.validate().err();
        let deadline_ms = ADOPTION_DEADLINE_MS;
        // The position the engine hands the law is the parent's own filled size: it starts at zero.
        let st = OrderEmulationIcebergState {
            start_position: Some(0.0),
            ..OrderEmulationIcebergState::default()
        };
        Self { config, deadline_ms, refused, armed: None, order_client_id: OrderIdKey::EMPTY, st }
    }

    /// The parent this executor works, for its log lines (`OrderEmulationLaw::of` names it).
    pub fn for_order(mut self, order_client_id: OrderIdKey) -> Self {
        self.order_client_id = order_client_id;
        self
    }

    /// How long a restored slot waits for the engine to name its child before it gives it up and
    /// cancels it by its id ([`ADOPTION_DEADLINE_MS`] by default). The live core passes `i64::MAX`: it
    /// never gives a child up, so a restart never cancels one.
    pub fn adoption_deadline(mut self, ms: i64) -> Self {
        self.deadline_ms = ms;
        self
    }

    /// Why this executor places nothing more, typed, and why the node ends the parent once no child lives
    /// ([`super::OrderEmulationLaw::ended`]): refused at the start ([`OrderEmulationEnded::Stopped`]), or stopped
    /// since or done ([`OrderEmulationEnded::IcebergStopped`]). `None` while it works.
    pub fn ended(&self) -> Option<OrderEmulationEnded> {
        match (self.refused, &self.st.stopped) {
            (Some(why), _) => Some(OrderEmulationEnded::Stopped { why: Box::new(why) }),
            (None, stop) => stop
                .clone()
                .map(|stop| OrderEmulationEnded::IcebergStopped { stop: Box::new(stop) }),
        }
    }

    /// Pull the resting child and stop; what is left of the parent stays unfilled.
    pub fn cancel<B: OrderBroker>(&mut self, broker: &mut B) {
        self.st.slot.cancel(broker);
        self.stop(OrderEmulationIcebergStop::Cancelled);
    }

    /// The instrument's terms on `broker` and the price snapped to their grid, or the start refusal
    /// they make: a price that snaps to nothing, a visible slice under the minimum. Every
    /// later slice is at least the visible one or rides on it.
    fn arm<B: OrderBroker>(
        &self,
        broker: &B,
    ) -> Result<(InstrumentTerms, f64), RefusalOrderEmulation> {
        let terms = InstrumentTerms::resolve(broker);
        let px = vike_model::snap_limit(self.config.side, self.config.price, Some(terms.tick));
        if px <= 0.0 {
            let (price, tick) = (self.config.price, terms.tick);
            return Err(RefusalOrderEmulation::PriceOffGrid { price, snapped: px, tick });
        }
        match terms.below_minimum(self.config.visible, px, self.config.visible) {
            Some(under) => Err(RefusalOrderEmulation::VisibleUnderMinimum { under }),
            None => Ok((terms, px)),
        }
    }

    /// Record the first reason to stop; a later one never overwrites it.
    fn stop(&mut self, why: OrderEmulationIcebergStop) {
        self.st.stopped = self.st.stopped.take().or(Some(why));
    }

    /// The filled part of the parent at position `pos`, in `[0, total]`.
    fn filled(&self, pos: f64) -> f64 {
        let start = self.st.start_position.unwrap_or(pos);
        (f64::from(self.config.side) * (pos - start))
            .max(self.st.heard)
            .clamp(0.0, self.config.total)
    }

    /// The one placing step, run on every market hook.
    fn work<B: OrderBroker>(&mut self, broker: &mut B) {
        let pos = broker.position(SymbolId::OWN);
        // Zero from `new`; only a saved state that predates the field leaves it unset.
        self.st.start_position = Some(self.st.start_position.unwrap_or(pos));
        if self.refused.is_some() || self.st.stopped.is_some() {
            // Places nothing more, so keeps no child: a no-op unless a restart left the slot holding one.
            self.st.slot.cancel(broker);
            return;
        }
        let (terms, px) = match self.armed {
            Some(armed) => armed,
            None => match self.arm(broker) {
                Ok(armed) => *self.armed.insert(armed),
                Err(why) => {
                    self.refused = Some(why);
                    return;
                }
            },
        };
        let remaining = self.config.total - self.filled(pos);
        if remaining <= self.config.total * DONE_EPS {
            // Done by the position while a child still rests (its fills were never heard): pull it,
            // a no-op on a child that has already filled. The slot sends nothing when it holds none.
            self.st.slot.cancel(broker);
            self.stop(OrderEmulationIcebergStop::Done { total: self.config.total });
            return;
        }
        // Restored: no new slice until the core names a child or the deadline pulls the one held.
        if !self.st.slot.confirmed(broker, self.deadline_ms) || self.st.slot.live {
            return;
        }
        let (mut qty, total) = (self.config.visible.min(remaining), self.config.total);
        // A remainder under the minimum would be a last slice the venue refuses: it rides on this one. Read on its lot,
        // a dust rest is no slice; each is judged on the total it was cut from.
        let rest = vike_model::position_on_lot(remaining - qty, Some(terms.lot));
        if rest > total * DONE_EPS && terms.below_minimum(rest, px, total).is_some() {
            qty = remaining;
        }
        // Fills from elsewhere can leave a remainder no slice can carry.
        if let Some(under) = terms.below_minimum(qty, px, total) {
            self.stop(OrderEmulationIcebergStop::LeftUnderMinimum { under });
            return;
        }
        self.st.slot.place(broker, LABEL, self.config.side, qty, px);
    }
}

impl<B: OrderBroker> Strategy<B> for OrderEmulationIceberg {
    fn on_bar(&mut self, broker: &mut B, _bar: &Bar) {
        self.work(broker);
    }

    fn on_tick_quote(&mut self, broker: &mut B, _q: &TickQuote) {
        self.work(broker);
    }

    fn on_tick_trade(&mut self, broker: &mut B, _t: &TickTrade) {
        self.work(broker);
    }

    fn on_l2_book(&mut self, broker: &mut B, _book: &L2Book) {
        self.work(broker);
    }

    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.st.heard += fill.size;
        self.st.slot.on_fill(fill);
    }

    fn on_order_event(&mut self, _broker: &mut B, event: &OrderEvent) {
        let was_live = self.st.slot.live;
        if !self.st.slot.on_order_event(event) {
            return;
        }
        // The slot took the event as its own child's (by its id), so it ends that child alone.
        let why = match &event.kind {
            // an iceberg sends no modify; a refused one would leave the slice as it was
            OrderEventKind::Accepted
            | OrderEventKind::Filled
            | OrderEventKind::ModifyDenied { .. }
            | OrderEventKind::ModifyRejected { .. } => return,
            // A late terminal for a child the slot had already let go (our cancel, the deadline's).
            _ if !was_live => return,
            // the event carries its refusal typed and no words (SPEC_NO_TEXT §2.1): the stop keeps its error as it is
            OrderEventKind::Rejected { error, .. } => OrderEmulationIcebergStop::SliceRejected {
                error: OrderEmulationSliceError(error.written().into()),
            },
            OrderEventKind::Denied { error, .. } => OrderEmulationIcebergStop::SliceDenied {
                error: OrderEmulationSliceError(error.written().into()),
            },
            OrderEventKind::Canceled { .. } | OrderEventKind::Expired => {
                OrderEmulationIcebergStop::ChildPulled
            }
        };
        self.stop(why);
    }

    fn save_state(&self) -> Option<vike_model::StrategyState> {
        Some(self.st.state_saved(self.order_client_id))
    }

    /// A missing payload keeps the fresh state; one that does not read STOPS the executor (the module
    /// doc of `crates/vike-execution/src/emulated.rs`), so the next hook pulls the child its slot holds and
    /// places nothing. Either way this is a restart, so the slot awaits its child's adoption
    /// ([`OrderEmulationChildSlot::restored`]); the start refusal is not in the payload. A payload that does
    /// not read is refused in the words it stops with.
    fn load_state(
        &mut self,
        state: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        let read = OrderEmulationIcebergState::state_restored(state, self.order_client_id);
        let refused = match read {
            Ok(Some(saved)) => {
                self.st = saved;
                None
            }
            Ok(None) => None,
            Err(why) => {
                let stop = OrderEmulationIcebergStop::StateUnread { why };
                let words = stop.to_string();
                self.stop(stop);
                Some(words)
            }
        };
        self.st.slot.restored();
        refused.map_or(Ok(()), |why| Err(vike_model::StrategyStateRefusal::new(why)))
    }
}

#[path = "iceberg_tests.rs"]
#[cfg(test)]
mod iceberg_tests;
