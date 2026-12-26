//! [`OrderEmulationChase`]: the emulated pegged order. ONE parent order worked through ONE child limit that
//! follows the touch.
//!
//! [`crate::emulated`]'s contract holds here word for word (the seam only, one child owned by the id its place
//! returned and re-adopted after a restart, never re-sized, ended by a cancel and never by a market order, a
//! bar run refused in words).
//!
//! On every quote or book update the child is priced off its [`vike_model::OrderPegAnchor`] with the signed
//! offset, snapped to the price grid, and re-priced IN PLACE once that price is at least
//! `refresh_threshold` from the child's (`0` re-prices on every move: the emulated peg). A crossed or
//! one-sided touch holds the child where it is. The first child goes out on the first touch; a later
//! one only after the last one is dead with part of the parent left, so two children are never live.
//!
//! * **Refuses in words at the start, and places nothing** ([`OrderEmulationChase::refusal`]), when the terms
//!   cannot run ([`OrderEmulationChaseConfig::validate`]). On its first touch it takes the instrument's grid and
//!   minimums from the engine (`InstrumentTerms`, off the grid the pre-trade gate applies, on either
//!   engine) and refuses, still before any child, a child (the parent's size) under the instrument's
//!   minimum size or notional at its first price.
//! * **The grid** is the instrument's, and the ONE model rule puts a price on it (`vike_model::snap_limit`,
//!   decision 0269 row 27): a buy rounds down and a sell up, so snapping never makes a child more
//!   aggressive. With none the price goes out as computed for the venue's wire formatting to round.
//!   A later child for what is left of the parent that would be under the minimum is never sent: the
//!   chaser stops in words instead.
//! * **Progress** is the larger of the fills heard on `on_fill` and the position (`position(SymbolId::OWN)`),
//!   which the engine hands the law as the PARENT's own filled size, signed (the sum of its children's
//!   fills, never the account's position), so it starts at zero and fills made while the node was down
//!   still count (decision 0116). A child still resting once the parent is done is pulled.
//! * **It stops TYPED** ([`OrderEmulationChaseStop`], its words only at display: [`OrderEmulationChase::refusal`]):
//!   the parent done; the timeout run out (engine time from the first child); the child about to move past
//!   `max_chase` against its first price; what is left under the instrument's minimum; or the child ended without the
//!   chaser asking (a reject, a deny, a cancel, an expiry): it never fights an operator's cancel and never loops on a
//!   refusal. Whatever is left of the parent stays unfilled. A stop saved in words before it was typed reads as
//!   [`OrderEmulationChaseStop::SavedInWords`]: it stays stopped, its words dropped (the owner's Q1 of 2026-12-12).
//! * **A restart** restores the slot and the progress from `save_state` and marks the slot
//!   [`OrderEmulationChildSlot::restored`]: a restored live child is re-priced, never submitted again, and no NEW
//!   child goes out until the core names a child or the adoption deadline passes
//!   ([`OrderEmulationChase::adoption_deadline`], [`ADOPTION_DEADLINE_MS`] by default). A saved state
//!   that does not read ENDS it ([`OrderEmulationChaseStop::StateUnread`]); an ended chaser pulls, on its next hook,
//!   whatever its restored slot still names.

use serde::{Deserialize, Serialize};
use vike_marketdata::{Bar, L2Book, TickQuote};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    Fill, OrderBroker, OrderEvent, OrderEventKind, Strategy, StrategyState, SymbolId, cap_on_step,
};

use super::iceberg::OrderEmulationSliceError;
use super::{
    ADOPTION_DEADLINE_MS, BAR_RUN_REFUSAL, DONE_EPS, InstrumentTerms, OrderEmulationChaseConfig,
    OrderEmulationChildSlot, OrderEmulationEnded, OrderEmulationUnderMinimum,
};

/// The label every child is placed with: words for people, compared nowhere. It is
/// `vike_venues::OrderEmulationKind::Chase`'s word.
pub const LABEL: &str = "chase";

vike_errors::error_enum! {
    /// Why a chaser places nothing more once it stopped, with its catalog id: SAVED TYPED in its state (decision 0296's
    /// amendment of 2026-12-20; journal format 46) and rendered only at display, each with what of the parent filled
    /// (`filled` of `qty`). Its START refusal is none of these: it is never saved. Its state saves it as its NUMBER
    /// (`vike_model::binary_coded_enum!`: a unit stop its place, any other `[place, figures]`; its name on a readable
    /// form), like the iceberg's stop, and reads the name a build before the numbers saved (`super::stop_saved`); a
    /// build before them does not read the number. The places are the journal's law rows' codes (`vike_journal`):
    /// 0 `Done`, 1 `TimedOut`, 2 `PastMaxChase`, 3 `LeftUnderMinimum`, 4 `ChildRejected`, 5 `ChildDenied`,
    /// 6 `ChildPulled`, 7 `StateUnread`, 8 `SavedInWords`. ⚠ A place is the variant's place HERE and is the saved
    /// format for good: never renumbered, so a variant is only APPENDED (never inserted, moved, removed or given a
    /// `#[serde(alias)]`); `chase_tests.rs` pins each. A place there was measured once, when it was first tried
    /// (2026-12-20): about 2 instructions a bar on every simulator row of F0.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(remote = "Self", rename_all = "snake_case")]
    pub enum OrderEmulationChaseStop with ids OrderEmulationChaseStopId {
        /// The whole parent has filled.
        Done { filled: f64, qty: f64 } => "execution.emulated.chase.done":
            "the parent is done: {filled} of {qty} filled",
        /// The timeout ran out, `limit_ms` engine milliseconds after the first child.
        TimedOut { limit_ms: i64, filled: f64, qty: f64 } => "execution.emulated.chase.timed_out":
            "timed out {limit_ms} ms after the first child: {filled} of {qty} filled",
        /// The child would move to `price`, `against` past its `first` price, beyond `max_chase`.
        PastMaxChase { max: f64, price: f64, against: f64, first: f64, filled: f64, qty: f64 }
            => "execution.emulated.chase.past_max_chase":
            "past max_chase {max}: the child would move to {price}, {against} against its first price \
             {first}: {filled} of {qty} filled",
        /// What is left is under the instrument's minimum, so no next child goes out.
        LeftUnderMinimum { under: OrderEmulationUnderMinimum, filled: f64, qty: f64 }
            => "execution.emulated.chase.left_under_minimum":
            "what is left cannot go out: {under}: {filled} of {qty} filled",
        /// The venue refused its child, `error` its reject's error as the event carried it.
        ChildRejected { error: OrderEmulationSliceError, filled: f64, qty: f64 }
            => "execution.emulated.chase.child_rejected":
            "the venue refused its child: {error}: {filled} of {qty} filled",
        /// The risk gate refused its child, `error` its deny's error as the event carried it.
        ChildDenied { error: OrderEmulationSliceError, filled: f64, qty: f64 }
            => "execution.emulated.chase.child_denied":
            "the risk gate refused its child: {error}: {filled} of {qty} filled",
        /// Its child was cancelled or expired by a hand other than its own.
        ChildPulled { filled: f64, qty: f64 } => "execution.emulated.chase.child_pulled":
            "its child was pulled outside the chaser: {filled} of {qty} filled",
        /// Its saved state did not read after a restart, `why` the decoder's words.
        StateUnread { why: String } => "execution.emulated.chase.state_unread":
            "its saved state did not read after a restart ({why}), so it places nothing more and ends",
        /// Its stop was saved in words, before it was typed: it stays stopped, and the words were not kept.
        SavedInWords => "execution.emulated.chase.saved_in_words":
            "it stopped before its stop was typed, and the words it stopped in were not kept",
    }
}

vike_model::binary_coded_enum!(OrderEmulationChaseStop);

/// `OrderEmulationChaseState::ended` as saved (`super::stop_saved`): its typed stop, by its number or its name, or,
/// saved before it was typed, its words, read as [`OrderEmulationChaseStop::SavedInWords`].
fn stop_or_words<'de, D: serde::Deserializer<'de>>(
    saved: D,
) -> Result<Option<OrderEmulationChaseStop>, D::Error> {
    super::stop_saved(saved, OrderEmulationChaseStop::SavedInWords)
}

/// What survives a restart: everything but this run's own observations of the feed. Journaled as a positional row
/// (`vike_journal`'s law rows, journal format 44), so its fields are public.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrderEmulationChaseState {
    pub slot: OrderEmulationChildSlot,
    /// Fills heard on `on_fill`, summed.
    pub heard: f64,
    /// `position(SymbolId::OWN)` the progress counts from: zero, the parent's own filled size before its
    /// first child (`OrderEmulationChase::new`).
    pub start_position: Option<f64>,
    /// The first child's price, which max chase is measured from.
    pub first_price: Option<f64>,
    /// Engine milliseconds of the first child, which the timeout is measured from.
    pub started_ms: Option<i64>,
    /// Why it stopped, typed; `None` while it works.
    #[serde(deserialize_with = "stop_or_words")]
    pub ended: Option<OrderEmulationChaseStop>,
}

impl OrderEmulationChaseState {
    /// What the chaser of parent `order_client_id` saves (its `save_state`, `OrderEmulationLaw::saved`): this
    /// state, or, when it does not encode, the stand-in that ends the parent at the restart (`super::state_unsaved`,
    /// logged). Non-generic and out of line: the serde compiles here, not in a crate that names the broker.
    #[inline(never)]
    pub(super) fn state_saved(&self, order_client_id: OrderIdKey) -> StrategyState {
        StrategyState::of(self)
            .unwrap_or_else(|why| super::state_unsaved(LABEL, order_client_id, &why))
    }

    /// The chaser's state as a restart reads it (its `load_state`): `Ok(None)` when none was saved (the journal's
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

/// A limit chaser over [`OrderEmulationChaseConfig`]: one child that follows the touch (module doc).
#[derive(Debug, Clone)]
pub struct OrderEmulationChase {
    config: OrderEmulationChaseConfig,
    /// Engine milliseconds a restored slot waits for the engine to name its child
    /// ([`OrderEmulationChildSlot::confirmed`]).
    deadline_ms: i64,
    /// The start refusal, from the terms or the instrument's terms on the first touch; never saved, so
    /// a restart judges them again.
    refused: Option<String>,
    /// The instrument's terms, read on the first touch.
    terms: Option<InstrumentTerms>,
    /// The parent's order client id, named by the log line of a restore that cannot read its state.
    pub(super) order_client_id: OrderIdKey,
    pub(super) p: OrderEmulationChaseState,
    saw_bar: bool,
    saw_book: bool,
}

impl OrderEmulationChase {
    /// Build the chaser. Terms it cannot run are held as its [`Self::refusal`], and it places nothing.
    pub fn new(config: OrderEmulationChaseConfig) -> Self {
        let refused = config.validate().err();
        let p = OrderEmulationChaseState {
            start_position: Some(0.0),
            ..OrderEmulationChaseState::default()
        };
        let deadline_ms = ADOPTION_DEADLINE_MS;
        Self {
            config,
            deadline_ms,
            refused,
            terms: None,
            order_client_id: OrderIdKey::EMPTY,
            p,
            saw_bar: false,
            saw_book: false,
        }
    }

    /// The parent this chaser works, for its log lines (`OrderEmulationLaw::of` names it).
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

    /// Why this chaser places nothing (more), in words: refused at the start, stopped since or done, or, while
    /// this run has fed bars and never a quote or a book, [`BAR_RUN_REFUSAL`]. `None` while it works.
    pub fn refusal(&self) -> Option<String> {
        self.refused
            .clone()
            .or_else(|| self.p.ended.as_ref().map(ToString::to_string))
            .or_else(|| (self.saw_bar && !self.saw_book).then(|| BAR_RUN_REFUSAL.to_string()))
    }

    /// Why the node ends the parent once no child lives ([`super::OrderEmulationLaw::ended`]), in the words of its stop
    /// ([`OrderEmulationChaseStop`], typed in its state), its start refusal or its bar-run refusal. `None` while it works.
    pub fn ended(&self) -> Option<OrderEmulationEnded> {
        if let Some(why) = &self.refused {
            return Some(OrderEmulationEnded::Stopped { why: why.clone() });
        }
        if let Some(stop) = &self.p.ended {
            return Some(OrderEmulationEnded::Stopped { why: stop.to_string() });
        }
        (self.saw_bar && !self.saw_book)
            .then(|| OrderEmulationEnded::Stopped { why: BAR_RUN_REFUSAL.to_string() })
    }

    /// How much of the parent has filled: see the module doc's "Progress".
    fn progress<B: OrderBroker>(&self, broker: &B) -> f64 {
        let moved = self
            .p
            .start_position
            .map_or(0.0, |s| f64::from(self.config.side) * (broker.position(SymbolId::OWN) - s));
        self.p.heard.max(moved)
    }

    fn done<B: OrderBroker>(&self, broker: &B) -> bool {
        self.progress(broker) >= self.config.qty * (1.0 - DONE_EPS)
    }

    /// Stop: pull the child, then keep the stop `stop` makes of what filled (`filled` of `qty`).
    fn finish<B: OrderBroker>(
        &mut self,
        broker: &mut B,
        stop: impl FnOnce(f64, f64) -> OrderEmulationChaseStop,
    ) {
        self.p.slot.cancel(broker);
        self.p.ended = Some(stop(self.progress(broker), self.config.qty));
    }

    /// End on the timeout; `true` once the chaser places nothing more, now or before.
    fn clock<B: OrderBroker>(&mut self, broker: &mut B) -> bool {
        if self.refused.is_some() || self.p.ended.is_some() {
            // Places nothing more, so keeps no child: a no-op unless a restart left the slot holding one.
            self.p.slot.cancel(broker);
            return true;
        }
        if let (Some(t0), Some(limit)) = (self.p.started_ms, self.config.timeout_ms)
            && broker.now() - t0 >= limit
        {
            self.finish(broker, |filled, qty| OrderEmulationChaseStop::TimedOut {
                limit_ms: limit,
                filled,
                qty,
            });
            return true;
        }
        false
    }

    fn on_touch<B: OrderBroker>(&mut self, broker: &mut B, bid: f64, ask: f64) {
        self.saw_book = true;
        if self.clock(broker) {
            return;
        }
        if self.done(broker) {
            return self
                .finish(broker, |filled, qty| OrderEmulationChaseStop::Done { filled, qty });
        }
        let terms = *self.terms.get_or_insert_with(|| InstrumentTerms::resolve(broker));
        let may_place = self.p.slot.confirmed(broker, self.deadline_ms);
        let side = self.config.side;
        let Some(px) = self
            .config
            .anchor
            .price(side, bid, ask, self.config.offset)
            .map(|px| vike_model::snap_limit(side, px, Some(terms.tick)))
            .filter(|px| *px > 0.0)
        else {
            return; // a crossed, one-sided or unpriceable touch holds the child where it is
        };
        let (live, current_price) = (self.p.slot.live, self.p.slot.price);
        if !live && !may_place {
            return; // restored, and the core has not yet named a child the saved state may miss
        }
        let moves = match current_price {
            // the threshold is a floor the distance reaches within the float dust of the two prices
            Some(current) if live => {
                let scale = px.abs().max(current.abs());
                let reach = cap_on_step((px - current).abs(), scale, terms.tick);
                current != px && reach >= self.config.refresh_threshold
            }
            // Free (a child goes out), or adopted at a price nobody knows.
            _ => true,
        };
        if !moves {
            return;
        }
        if let (Some(first), Some(max)) = (self.p.first_price, self.config.max_chase) {
            let against = f64::from(side) * (px - first);
            if against > cap_on_step(max, px.abs().max(first.abs()), terms.tick) {
                return self.finish(broker, |filled, qty| OrderEmulationChaseStop::PastMaxChase {
                    max,
                    price: px,
                    against,
                    first,
                    filled,
                    qty,
                });
            }
        }
        let rest = self.config.qty - self.progress(broker);
        // A new child under the instrument's minimum is never sent: before the first one that is a
        // start refusal, after it the chaser stops with the rest unfilled.
        if !live && let Some(under) = terms.below_minimum(rest, px) {
            if self.p.first_price.is_none() {
                self.refused = Some(format!("the child cannot go out: {under}"));
            } else {
                self.finish(broker, |filled, qty| OrderEmulationChaseStop::LeftUnderMinimum {
                    under,
                    filled,
                    qty,
                });
            }
            return;
        }
        self.p.start_position.get_or_insert(broker.position(SymbolId::OWN));
        self.p.first_price.get_or_insert(px);
        self.p.started_ms.get_or_insert(broker.now());
        if live {
            self.p.slot.reprice(broker, px);
        } else {
            self.p.slot.place(broker, LABEL, side, rest, px);
        }
    }
}

impl<B: OrderBroker> Strategy<B> for OrderEmulationChase {
    fn on_bar(&mut self, broker: &mut B, _bar: &Bar) {
        self.saw_bar = true;
        self.clock(broker);
    }

    fn on_tick_quote(&mut self, broker: &mut B, q: &TickQuote) {
        self.on_touch(broker, q.bid, q.ask);
    }

    fn on_l2_book(&mut self, broker: &mut B, book: &L2Book) {
        let bid = book.best_bid().map_or(f64::NAN, |l| l.price);
        let ask = book.best_ask().map_or(f64::NAN, |l| l.price);
        self.on_touch(broker, bid, ask);
    }

    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        self.p.slot.on_fill(fill);
        self.p.heard += fill.size;
        if self.refused.is_none() && self.p.ended.is_none() && self.done(broker) {
            self.finish(broker, |filled, qty| OrderEmulationChaseStop::Done { filled, qty });
        }
    }

    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        let was_live = self.p.slot.live;
        if !self.p.slot.on_order_event(event) || self.refused.is_some() || self.p.ended.is_some() {
            return;
        }
        match &event.kind {
            // A sign of life or an adoption; the next touch re-prices it. A refused re-price left the child at its
            // old price: the slot forgot the price it sent (`OrderEmulationChildSlot::on_order_event`), so the next
            // touch sends its target again (decision 0305's defect 1).
            OrderEventKind::Accepted
            | OrderEventKind::ModifyDenied { .. }
            | OrderEventKind::ModifyRejected { .. } => {}
            // Done, or a remainder the next touch rests a new child for.
            OrderEventKind::Filled => {
                if self.done(broker) {
                    self.finish(broker, |filled, qty| OrderEmulationChaseStop::Done {
                        filled,
                        qty,
                    });
                }
            }
            // the event carries its refusal typed and no words (SPEC_NO_TEXT §2.1): the stop keeps its error as it is
            OrderEventKind::Rejected { error, .. } if was_live => {
                let error = OrderEmulationSliceError(error.written().into());
                self.finish(broker, |filled, qty| OrderEmulationChaseStop::ChildRejected {
                    error,
                    filled,
                    qty,
                });
            }
            OrderEventKind::Denied { error, .. } if was_live => {
                let error = OrderEmulationSliceError(error.written().into());
                self.finish(broker, |filled, qty| OrderEmulationChaseStop::ChildDenied {
                    error,
                    filled,
                    qty,
                });
            }
            // any other end it did not ask for: a cancel or an expiry by another hand
            _ if was_live => {
                self.finish(broker, |filled, qty| OrderEmulationChaseStop::ChildPulled {
                    filled,
                    qty,
                });
            }
            // A late terminal for a child the slot had already let go.
            _ => {}
        }
    }

    fn save_state(&self) -> Option<vike_model::StrategyState> {
        Some(self.p.state_saved(self.order_client_id))
    }

    /// A missing payload keeps the fresh progress; one that does not read ENDS the chaser (the module
    /// doc of `crates/vike-execution/src/emulated.rs`), so the next hook pulls the child its slot holds and
    /// places nothing. Either way this is a restart, so the slot awaits its child's adoption
    /// ([`OrderEmulationChildSlot::restored`]). A payload that does not read is refused in the words it ends with
    /// ([`OrderEmulationChaseStop::StateUnread`]'s).
    fn load_state(
        &mut self,
        state: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        let refused = match OrderEmulationChaseState::state_restored(state, self.order_client_id) {
            Ok(Some(p)) => {
                self.p = p;
                None
            }
            Ok(None) => None,
            Err(why) => {
                let stop = OrderEmulationChaseStop::StateUnread { why };
                let words = stop.to_string();
                self.p.ended = Some(stop);
                Some(words)
            }
        };
        self.p.slot.restored();
        refused.map_or(Ok(()), |why| Err(vike_model::StrategyStateRefusal::new(why)))
    }
}

#[path = "chase_tests.rs"]
#[cfg(test)]
mod chase_tests;
