//! The HELD-FOR-RELEASE table: an order that carries a `vike_model::OrderRelease` is kept OFF the venue by
//! the core, in `CoreCold::held_releases`, until the release holds, and then sent. A time release, and a
//! CONDITIONAL order (a time release AND a price condition), are this one table: the venue sees a plain
//! order at the moment it may trade.
//!
//! * **Accept** (`lower_submit`). The order is judged as any other: its account, the ambiguity gate,
//!   the mint and its `MintedSubmit`, a stopped account, and the CAPABILITY PREFLIGHT (decision 0219's
//!   shape: a kind, a lifetime, a flag or a display size the venue cannot take is refused NOW, at
//!   accept, never at the release). Then it is HELD instead of sent: nothing reaches an engine registry,
//!   so the pre-trade gate judges it at the release, against the account as it is then, and so does its
//!   owning mount's LEVERAGE cap (`CoreThread::leverage_refusal_on`, at `CoreThread::release_due`,
//!   against the mount's book and its other resting orders then, itself left out; the drain does not judge
//!   such an order at accept, but from accept it counts among the mount's resting orders for every other
//!   verb the cap judges: ruling В5 of 2026-12-19). A refused release is dispatched as a journaled CANCEL of the held order
//!   instead (it ends `canceled before its release`, the mount hears it, the ring line names the cap), so
//!   the replay core, which runs no release timer, re-derives the same end.
//!   `arm_core_held_stop` is not asked for a held order: a reduce-only stop the row refuses is refused
//!   at accept, not armed early. A PAPER engine's order is held here too: the paper book persists
//!   nothing, and this table rides the `Snapshot`. ⚠ A LEG OF A LIST (an order that links others) is
//!   refused at accept instead (`CoreThread::refuse_linked_release`): held here it would be outside the
//!   contingency book, where its sibling's fill could neither cancel nor resize it and its list's end could
//!   not drop it.
//! * **A venue that holds a time release itself** (decision 0267's 2.6: a row listing the attribute
//!   word `release`, IB's `goodAfterTime`, on an engine told `native_time_release` by its account's
//!   backend): a release with NO price condition is not held here. `lower_submit` sends it at accept
//!   with its release ([`venue_holds_release`]: the request, the row and the engine's fact, which rides
//!   the `Snapshot`, so the replay core agrees), the pre-trade gate judges it then, and it is an ordinary
//!   resting order from there; vike runs no second check at its release moment. Every release with a
//!   price condition, and every release on a row without the word, is held here as below.
//! * **Release** (`TimerKind::Release`, at the drain-loop boundary, never per message). One timer per
//!   held order at its `at`. When it fires, every order whose release holds goes out in the order of
//!   its release time: its time has come and, for a conditional one, a FRESH price of its symbol on its
//!   own engine's board meets the condition (`CoreThread::release_price`, read at the timer: the side
//!   that has to reach the level, every rung capped at `PriceOnlyConfig::max_price_age`; a bar's close is aged from
//!   the instant it became the price, its bar's close at the width its series was filed with, not from the bar's open
//!   the rung is stamped with: `vike_execution::price_board::PriceBoard::classify_closed_bar`, so a feed of bars
//!   alone, of any width, releases at the first poll after a close that meets it). ⚠ **A stale or
//!   missing price never releases** (the rule: no trading without a price): the order waits and its
//!   HELD row says why (`OrderHeldView::waiting_says`, set when the reason changes, with one ring line when its
//!   [`HeldReleaseWaitCause`] does: a stale price's reason carries its age, which moves every poll). A
//!   condition that NAMES a venue (`OrderReleasePrice::venue`, decision 0267's 2.13: buy on one exchange once
//!   BTCUSDT on ANOTHER is at 100000) reads the same rule on the boards of that exchange's running
//!   engines (`CoreThread::release_price_on`: the first fresh one, any account of it), never on the
//!   order's own engine, and is never a venue's own release; with no account of that venue running it
//!   waits and says so. The venue is a price source only, never traded. A
//!   conditional order whose price does not meet it, waits for ONE poll timer every
//!   [`RELEASE_PRICE_POLL_MS`]: the fold reads no price for it, so a condition met between two polls is
//!   seen at the next. A release is
//!   dispatched as one `Command::OrderOn` of the held request (its `release` taken off, its order client id the
//!   one accepted) on its own engine, through `handle`: journaled write-ahead like any command, so the
//!   replay core re-applies it through the same `lower_submit` and needs no timer, no clock and no
//!   price. `apply_routed_order` reads an order client id this table holds, on a request with no release, as
//!   the release: it drops the entry, and `lower_submit` sends the order, or refuses it as expired when its
//!   `gtd` lifetime ended while it was held (the expiry wins). A `day` order is registered at its release, so
//!   its day counts from there (`created_ms`, the day sweep's anchor).
//! * **A history core** (`crate::history::CoreStepper`, a backtest's) arms no release timer and no poll: it works
//!   its held orders at every boundary of its run (`RARE_WORKS_ORDERS`, `run_loop.rs`'s `drive_worked_orders`), so an
//!   order is released at the first STEP at or after its time whose bar meets its condition, read by the core's own
//!   price law ([`CoreThread::release_price`]), and then fills by the market-order law from that step (the next
//!   bar's open). Released between two steps, its book would fill it at the open of the bar its release fell inside,
//!   a price from before the release; and a poll past the run's last step would re-arm for ever. One whose condition
//!   never holds stays held to the run's end.
//! * **The replay core** runs no release timer (`CoreConfig::release_timer` is false there): a timer
//!   would read a clock stamp per boundary and shift every stamp of the tail it refolds. Its table moves
//!   only through the journaled records, so its exit `Snapshot` is the restore's table.
//! * **Cancel, modify, mass-cancel.** A cancel of a held order client id ends it with no venue call: registered
//!   as the order the node accepted and held, then a terminal `OrderCanceled` its owning mount hears (a
//!   replay re-derives both from the journaled cancel). A mass-cancel or market exit ends the held orders
//!   in its scope the same way. A modify edits the held request in place, its prices through
//!   `vike_model::modified_prices`. A submit that REUSES a held order client id is refused with a ring line (the
//!   duplicate order client id refusal, `refuse_held_release_order_client_id`); only the journaled `OrderOn` of a release
//!   takes the entry out.
//! * **Said.** Every ring line here is a [`NoteCoreHeldRelease`] (`held_notes.rs`) but the reused id's refusal, a
//!   `vike_model::RefusalOrderClientId::HeldForRelease`: an id and typed params, no words.
//! * **Visible.** Each held order is published in the HELD list (`CoreSnapshot::held_exits`, after the
//!   held bracket exits) with its account and its `release`, which the doors show as HELD and when; never
//!   as a row of `orders`, so it is listed once. One `is_empty` per publish while nothing is held.
//! * **Restart.** The table rides every `Snapshot` (`Snapshot.held_releases`, additive). At assembly each entry
//!   gets its engine row and its timer back; a release that came while the node was down fires at the
//!   first boundary, all of them in release-time order, and an expiry that also passed wins. ⚠ An order that would
//!   OPEN on an account that owes its first reconcile pass is not released before that pass (decision 0246's
//!   amendment of 2026-12-20: `CoreThread::release_waits_first_pass`, no deadline of its own, its HELD row saying
//!   why); the wait stands from the assembly (`CoreConfig::first_pass_owed`), so the first boundary already meets it. The board
//!   is not snapped, so a conditional order waits for a price the restarted node reads. Its
//!   ownership line does not make it a restored order for the reconcile pass to judge: the venue holds
//!   no such order yet.
//!
//! `crates/vike-core/src/runtime/cold/apply.rs`'s `apply_routed_order` is the ONE door that takes an entry out
//! (`take_held_release`). `release_price` never reads the account mark slot. The strategy drain refuses a condition that
//! names a venue (the operator's doors alone send one). A venue's own time release is decided per ENGINE, because one
//! capability row can cover accounts that differ: each account reports its own `native_time_release` (when it is
//! false is its bridge's page), and an engine nobody told
//! holds here, since the fact arrives only from a gatewayhub that knows it
//! (`AdapterReply::Running::native_time_release`). ⚠ A journal whose base `Snapshot` predates the flag replays such a native
//! release as HELD: a one-time replay-check mismatch across the upgrade, never after it. A snap-only restore folds the tail
//! itself (`crates/vike-journal/src/fold/tail.rs`'s `live_held_releases`: a tail mass-cancel ends only ITS account's
//! held orders). ⚠ **ROLLBACK: an older build reads the `Snapshot` and drops `held_releases` in silence (the orders are
//! never sent), and refolds a crash tail's held order as one sent at once: before rolling back to an older build, list the
//! HELD orders that carry a release (`trade orders`) and cancel each one.** Tests: `runtime/tests/held_release.rs`,
//! `tests/journal/held_release_restart.rs`, `crates/vike-journal/src/fold/tail_tests.rs`.
//!
//! Nothing here is on the per-message fold: the submit hop gains one `Option` test and, off the strategy drain,
//! one test of the rare word (`RARE_RELEASING`) (and, for an order that carries a release, one capability-row
//! lookup).

use super::*;
use vike_marketdata::Symbol;
use vike_model::Venue;

/// How often a conditional order whose time has come re-reads its price, in ms: the delay a price
/// condition met between two reads can add. One poll timer for the whole table, never per message.
pub(crate) const RELEASE_PRICE_POLL_MS: i64 = 1_000;

/// Why a held order whose time has come still waits: for its price ([`CoreThread::release_price`]'s answer,
/// beside its note) or for its account's first reconcile pass. A repeat is told apart by this cause, never by
/// the note: a stale price's note carries its live age, so comparing it would write one ring line per poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeldReleaseWaitCause {
    /// `venue`'s last `symbol` price is older than the bound (`price_board::MarkStatus::Stale`).
    PriceStale { venue: Venue, symbol: Symbol },
    /// No price of `symbol` on `venue` yet (`price_board::MarkStatus::Missing`).
    PriceMissing { venue: Venue, symbol: Symbol },
    /// The order's account `route_key` runs no engine on this node now.
    NoEngine { route_key: AccountRef, symbol: Symbol },
    /// The condition names the price venue `venue`, and no account of it runs on this node now.
    NoVenueAccount { venue: Venue, symbol: Symbol },
    /// Its time has come, it would open, and its account `route_key` owes its first reconcile pass
    /// (`CoreThread::release_waits_first_pass`).
    FirstPass { route_key: AccountRef },
}

/// Why a held order waits, as its change detector and its note.
pub(crate) type HeldReleaseWait = (HeldReleaseWaitCause, NoteCoreHeldWait);

impl<C: ExecutionClient> CoreThread<C> {
    /// Hold `req` (minted, journaled, preflighted on engine `engine_index`) until its release; the caller has
    /// checked `req.release` is `Some`.
    ///
    /// How often: once per accepted order that carries a release its venue does not hold itself
    /// (`cold/submit.rs`'s `submit_held_release`), in a backtest and live; never for an order with no release.
    pub(in crate::runtime) fn hold_for_release(
        &mut self,
        engine_index: usize,
        order: OrderCoreId,
        req: OrderRequest,
    ) {
        let at = req.release.map_or(i64::MIN, |r| r.at);
        if self.keeps_recent()
            && let Some(r) = req.release
        {
            let order = self.name_of_key(req.order_client_id);
            let note = match r.price {
                None => NoteCoreHeldRelease::Held { order, at },
                Some(c) => {
                    let (symbol, side, level) = (c.symbol, c.side, c.level);
                    match c.venue {
                        None => NoteCoreHeldRelease::HeldOnPrice { order, at, symbol, side, level },
                        Some(venue) => NoteCoreHeldRelease::HeldOnVenuePrice {
                            order,
                            at,
                            symbol,
                            venue,
                            side,
                            level,
                        },
                    }
                }
            };
            self.say_held_release(&note);
        }
        let route_key = self.account_key(engine_index);
        self.cold.held_releases.with(&mut self.rare, |s| {
            s.insert(order, vike_journal::OrderHeldRelease { route_key, request: req })
        });
        self.arm_release_timer(at);
    }

    /// **Refuse `req`, a leg of a list (it links other orders), that the core would hold for its release**: held, it
    /// would sit in no registry and outside the contingency book, where its list cannot reach it (an OCO sibling's fill
    /// would not cancel it, an OUO sibling's would not resize it, its list's end would not drop it; its release would be
    /// judged apart from its group). A terminal reject, never sent (`RefusalCoreOrder::ListLegTakesNoRelease`), its
    /// owner told, which a replay of the journaled submit re-derives.
    ///
    /// How often: once per order that carries both a release and a contingency link; no door sends one today.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse_linked_release(
        &mut self,
        engine_index: usize,
        req: &OrderRequest,
        now: i64,
        slot: Option<OrderCoreId>,
    ) {
        let refusal = crate::runtime::refusals::RefusalCoreOrder::ListLegTakesNoRelease;
        let words = refusal.to_string();
        let error = refusal.checked_error();
        self.synthesize_capability_reject_as(engine_index, req, (&words, error), now, slot);
    }

    /// The number of THE order named `order_client_id` when it is held for its release, for a test that knows the name:
    /// the core asks by key ([`Self::held_release_of_key`]).
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn held_release_number(
        &self,
        order_client_id: &OrderClientId,
    ) -> Option<OrderCoreId> {
        if self.rare & RARE_HELD_RELEASES == 0 {
            return None;
        }
        self.number_of_name(None, order_client_id)
            .filter(|&n| self.cold.held_releases.contains_key(n))
    }

    /// The number of THE order keyed `key` when it is held for its release (a modify's, a replayed release's
    /// request).
    ///
    /// How often: once per modify verb ([`Self::modify_held_release`]) and once per look of the rare arms that
    /// ask where an order lies (a reused id's refusal, `core_holds_key`'s lookups, a replayed `OrderOn` submit, a
    /// mount policy's cancel sweep, a rebalance's child, the cold order-event arms); one bit read while no order is
    /// held for its release.
    pub(crate) fn held_release_of_key(&self, key: OrderIdKey) -> Option<OrderCoreId> {
        if self.rare & RARE_HELD_RELEASES == 0 {
            return None;
        }
        self.number_of_key(None, key).filter(|&n| self.cold.held_releases.contains_key(n))
    }

    /// The held release of THE order named `order_client_id` ([`Self::held_release_number`]), for a test.
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn held_release_named(
        &self,
        order_client_id: &OrderClientId,
    ) -> Option<&vike_journal::OrderHeldRelease> {
        self.cold.held_releases.get(self.held_release_number(order_client_id)?)
    }

    /// Whether `req` (preflighted on the route `routed`) goes to its venue NOW with its release instead of
    /// being held here: [`venue_holds_release`] on the routed engine's capability row AND that engine's
    /// own per-account fact (`Engine::native_time_release`: one ibkr row covers the socket,
    /// which holds a release, and the Client Portal, which does not). One row lookup.
    ///
    /// How often: once per submit that carries a release (`lower_submit`, the drain's
    /// `held_until_release_of`); never for an order with no release.
    pub(crate) fn release_held_by_venue(&self, routed: Option<usize>, req: &OrderRequest) -> bool {
        let native = self.engine(routed.unwrap_or(0)).native_time_release();
        let capabilities = self.capabilities_venue(routed, req.venue).row();
        venue_holds_release(&capabilities, native, req)
    }

    /// Arm a [`TimerKind::Release`] at `at` (a past one fires at the next boundary), unless this is
    /// the replay core. A HISTORY core arms no timer: it works its held orders at every boundary of its run
    /// (`RARE_WORKS_ORDERS`, `run_loop.rs`'s `drive_worked_orders`), so each is judged at the steps the run takes, on
    /// their bars: a timer would release one between two steps, where its book fills it at the open of the bar its
    /// release fell inside, a price from before it, and a price poll would re-arm one past the run's last step for ever.
    ///
    /// How often: once per order held, once per price poll armed and once per held order at assembly.
    fn arm_release_timer(&mut self, at: i64) {
        if self.cold.history_rejections.is_some() {
            self.rare |= RARE_WORKS_ORDERS;
        } else if self.hot.config.release_timer {
            self.cold.timers.with(&mut self.rare, |t| t.insert(at, TimerKind::Release));
        }
    }

    /// The release half, asked by `apply_routed_order` alone (the one door a release comes through,
    /// journaled as a `Command::OrderOn`): whether `req` IS the release of an order this table holds (its
    /// order client id, no release left on it), dropping the entry when it is. A plain submit reusing a held order client id is
    /// refused by `lower_submit` instead, so it never releases the held order early.
    ///
    /// How often: once per `Command::OrderOn` submit (`apply_routed_order`: a journal replay's order or a
    /// release), never per strategy order; one bit read while no order is held.
    pub(crate) fn take_held_release(&mut self, req: &OrderRequest) -> bool {
        if self.rare & RARE_HELD_RELEASES == 0
            || req.release.is_some()
            || req.order_client_id.is_empty()
        {
            return false;
        }
        self.take_held_release_of(req)
    }

    /// [`Self::take_held_release`] while an order is held: out of line, so the submit that asks names no cold field.
    ///
    /// How often: once per `Command::OrderOn` submit while an order is held for its release.
    #[cold]
    #[inline(never)]
    fn take_held_release_of(&mut self, req: &OrderRequest) -> bool {
        // the release `release_due` sends names its order by number; a replayed one by its order client id
        let held = match self.cold.release_sending {
            Some(n) if self.cold.held_releases.contains_key(n) => Some(n),
            _ => self.held_release_of_key(req.order_client_id),
        };
        held.is_some_and(|n| {
            self.cold.held_releases.with(&mut self.rare, |s| s.shift_remove(n)).is_some()
        })
    }

    /// Refuse a submit that REUSES the order client id of an order held for its release: a WARN and a ring line
    /// (`vike_model::RefusalOrderClientId::HeldForRelease`, [`Self::say_note`]) and nothing else, as
    /// `refuse_held_order_client_id` refuses an answered order client id (an `OrderRejected` under the order client id
    /// would be the held order's). Deterministic: a replay of the journaled submit refuses it too.
    ///
    /// How often: once per submit refused for reusing the id of an order held for its release.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse_held_release_order_client_id(&mut self, order_client_id: &OrderClientId) {
        let refusal =
            vike_model::RefusalOrderClientId::HeldForRelease { order: order_client_id.clone() };
        tracing::warn!(target: "vike_core::core", order_client_id = %order_client_id, "{refusal}");
        self.say_note(&refusal);
    }

    /// The engine a held entry is released onto, by its route key (`None`: no engine carries it).
    ///
    /// How often: once per held order per look of the release timer, a cancel, a mass-cancel's scope or the
    /// assembly.
    fn held_release_engine_index(&self, h: &vike_journal::OrderHeldRelease) -> Option<usize> {
        self.engine_index_for_route_key(h.route_key)
    }

    /// The FRESH price a held order's condition `c` reads on engine `engine_index`'s board at `now`, or why there
    /// is none: its cause and its note. The side that has to reach the level (the bid for above, the ask for below; a
    /// venue mark ranks first and a last trade or a bar close follow, as the resolver ranks them), every
    /// rung capped at the risk clock's age bound (`PriceOnlyConfig::max_price_age`), or at [`MAX_PRICE_AGE`]
    /// itself on a core that configures no `price_only` (the paper rehearsal cores): the one constant the
    /// live root sets that bound from, so every live core judges a release alike. A stale or missing price never
    /// releases. A bar's close is aged from the instant it became the price, at the narrowest width `key`'s series
    /// were filed with ([`Self::bar_close_width`], `PriceBoard::classify_closed_bar`), not from the bar's open the
    /// board stamps it with, so a live feed of 1m or 1h bars alone reads a close fresh for the bound after its bar
    /// closed. The one reader of a release's price, for the order's own venue and for a venue a condition
    /// names. A HISTORY core reads by its own price law instead (`CoreConfig::price_config`, every backtest's: no
    /// window): its clock is its bars', a step's boundary reads the close of the bar just folded (which the board stamps
    /// at the bar's open, so the live bound would hold every bar wider than it), and the bound is a live feed's, which
    /// can stop.
    ///
    /// How often: once per waiting conditional order per poll of the release timer (per engine of a named price
    /// venue); on a history core once per such order per boundary of its run.
    pub(crate) fn release_price(
        &self,
        engine_index: usize,
        c: vike_model::OrderReleasePrice,
        now: i64,
    ) -> Result<f64, HeldReleaseWait> {
        let engine = self.engine(engine_index);
        let max_age =
            self.hot.config.price_only.as_ref().map_or(MAX_PRICE_AGE, |po| po.max_price_age);
        let (venue, symbol) = (engine.venue, c.symbol);
        let above = c.side == vike_model::OrderReleasePriceSide::Above;
        let key = vike_model::InstrumentKey { venue, symbol };
        let status = if self.cold.history_rejections.is_some() {
            engine.price_board.classify(key, above, now, &self.hot.config.price_config)
        } else {
            let config = super::risk::bounded_config(self.hot.config.price_config, max_age);
            engine.price_board.classify_closed_bar(
                key,
                above,
                now,
                &config,
                self.bar_close_width(key),
            )
        };
        match status {
            vike_execution::price_board::MarkStatus::Fresh { price: px, .. } => Ok(px),
            vike_execution::price_board::MarkStatus::Stale { age_ms, .. } => Err((
                HeldReleaseWaitCause::PriceStale { venue, symbol },
                NoteCoreHeldWait::PriceStale {
                    venue,
                    symbol,
                    age_s: age_ms / 1000,
                    max_s: max_age.as_secs(),
                },
            )),
            vike_execution::price_board::MarkStatus::Missing => Err((
                HeldReleaseWaitCause::PriceMissing { venue, symbol },
                NoteCoreHeldWait::PriceMissing { symbol, venue },
            )),
        }
    }

    /// A condition that names its PRICE VENUE `venue` (decision 0267's 2.13): the first running engine of
    /// that exchange (any account of it: a venue price belongs to every account, `mirror_venue_price`) whose
    /// board reads a FRESH price by [`Self::release_price`], else why none does: the first engine's reason, or
    /// that no account of the venue runs here. The venue is a price source only, never traded.
    ///
    /// How often: once per waiting order whose condition names a price venue, per poll of the release timer.
    fn release_price_on(
        &self,
        venue: vike_model::Venue,
        c: vike_model::OrderReleasePrice,
        now: i64,
    ) -> Result<f64, HeldReleaseWait> {
        let mut first = None;
        for i in (0..=self.hot.extra_engines.len()).filter(|&i| self.engine(i).venue == venue) {
            if self.is_retired(i) {
                continue;
            }
            match self.release_price(i, c, now) {
                Ok(px) => return Ok(px),
                Err(why) => {
                    first.get_or_insert(why);
                }
            }
        }
        let symbol = c.symbol;
        Err(first.unwrap_or((
            HeldReleaseWaitCause::NoVenueAccount { venue, symbol },
            NoteCoreHeldWait::NoVenueAccount { venue, symbol },
        )))
    }

    /// [`TimerKind::Release`]: send every held order whose release holds at `now`, in release-time
    /// order (a tie keeps the held order), each through `handle` as its own journaled `OrderOn`. A
    /// conditional one whose FRESH price does not meet its condition yet, or that has no fresh price
    /// ([`Self::release_price`]), keeps one poll timer armed; the second case is said on its HELD row, its
    /// reason as it reads now, and in one ring line when its cause changes.
    ///
    /// How often: once per fired [`TimerKind::Release`] (a held order's release time, then one poll every
    /// [`RELEASE_PRICE_POLL_MS`] while one waits), at the drain-loop boundary, live; on a history core once per
    /// boundary of its run while an order is held for its release (`drive_worked_orders`, no timer); never on a core
    /// that holds no order for its release.
    pub(crate) fn release_due(&mut self, now: i64) {
        let mut due: Vec<(i64, OrderCoreId)> = Vec::new();
        let mut waiting = false;
        // The waiting reasons that change at this poll (`None`: nothing to say any more).
        let mut said: Vec<(OrderCoreId, Option<HeldReleaseWait>)> = Vec::new();
        for (order, h) in self.cold.held_releases.iter() {
            let Some(r) = h.request.release else { continue };
            if r.at > now {
                continue; // its own timer is armed
            }
            if !self.cold.takes.is_empty() && self.close_parked(order) {
                waiting = true; // parked by a flatten's close still out (`cold/closes.rs`): asked again once it ends
                continue;
            }
            let read = r.price.map(|c| match (c.venue, self.held_release_engine_index(h)) {
                (Some(v), _) => self.release_price_on(v, c, now),
                (None, Some(i)) => self.release_price(i, c, now),
                (None, None) => Err((
                    HeldReleaseWaitCause::NoEngine { route_key: h.route_key, symbol: c.symbol },
                    NoteCoreHeldWait::NoEngine { account: h.route_key, symbol: c.symbol },
                )),
            });
            let px = read.as_ref().and_then(|p| p.as_ref().ok().copied());
            let holds = r.holds(now, |_| px);
            let first_pass = holds && self.release_waits_first_pass(h);
            if holds && !first_pass {
                due.push((r.at, order));
                continue;
            }
            waiting = true;
            let why = if first_pass {
                let account = h.route_key;
                let cause = HeldReleaseWaitCause::FirstPass { route_key: account };
                Some((cause, NoteCoreHeldWait::FirstPass { account }))
            } else {
                read.and_then(Result::err)
            };
            if self.cold.release_waiting.get(order).map(|(wait, _)| wait) != why.as_ref() {
                said.push((order, why));
            }
        }
        for (order, why) in said {
            self.hot.dirty = true;
            match why {
                Some((cause, wait)) => {
                    // The row reads the reason as it is now; the ring hears a new cause only.
                    if self
                        .cold
                        .release_waiting
                        .get(order)
                        .is_none_or(|((was, _), _)| *was != cause)
                    {
                        let (order, wait) = (self.name_of_number(order), wait.clone());
                        self.say_held_release(&NoteCoreHeldRelease::StillHeld { order, wait });
                    }
                    // The row's twin, made once per change of the note, so a publish copies a refcount.
                    let says = Arc::new(vike_errors::KeptError::from(wait.error_code()));
                    self.cold.release_waiting.insert(order, ((cause, wait), says));
                }
                None => {
                    self.cold.release_waiting.shift_remove(order);
                }
            }
        }
        due.sort_by_key(|(at, _)| *at);
        for (_, order) in due {
            self.cold.release_waiting.shift_remove(order);
            let Some(h) = self.cold.held_releases.get(order) else { continue };
            let route_key = h.route_key;
            let mut req = h.request.clone();
            let order_client_id = self.name_of_key(req.order_client_id);
            req.release = None;
            // A mount's held order meets its LEVERAGE cap now, against the mount's book as it stands with its
            // other resting orders, itself left out (it counted among them while held: the owner's В5 of
            // 2026-12-19; the simulator's `release_held` judges it so). A refusal ENDS it through a journaled
            // cancel, which a replay re-applies, and the ring says why.
            let owner = self.hot.orders.mount(order);
            let refusal = owner.zip(self.held_release_engine_index(h)).and_then(|(m, e)| {
                let terms = (req.price, req.trigger_price);
                let discretion = req.attributes.and_then(|a| a.discretionary_amount);
                let leg = vike_risk::MountLeverageLeg {
                    side: req.side,
                    quantity: req.qty,
                    price: vike_risk::mount_leverage_price(req.side, terms, discretion),
                    ..Default::default()
                };
                let legs = [leg];
                let at = vike_model::InstrumentKey { venue: req.venue, symbol: req.symbol };
                self.leverage_refusal_on(m, (1, &|_: usize| (e, at, (0, 1))), &legs, &[order])
            });
            let intent = match refusal {
                Some(refusal) => {
                    let note = NoteCoreHeldRelease::NotReleasedLeverage {
                        order: order_client_id.clone(),
                        refusal,
                    };
                    self.say_held_release(&note);
                    OrderIntent::Cancel(self.key_of_leg(order))
                }
                None => OrderIntent::Submit(Box::new(req)),
            };
            let routed = vike_execution::RoutedOrder {
                route_key: vike_execution::RoutedOrderRoute::Account(route_key),
                intent,
            };
            // `take_held_release` finds the order it sends by its number
            self.cold.release_sending = Some(order);
            let _ = self.handle(Ingest::Command(Command::OrderOn(Box::new(routed))));
            self.cold.release_sending = None;
            if self.cold.held_releases.contains_key(order) {
                // `apply_routed_order` found no engine for the key, and the replay core finds none
                // either: the order stays held (asked again at the next release), never dropped unsaid.
                let (order, account) = (order_client_id, route_key);
                self.say_held_release(&NoteCoreHeldRelease::NotReleasedNoEngine { order, account });
            }
        }
        if waiting && self.cold.release_poll_due.is_none_or(|t| t <= now) {
            let at = now.saturating_add(RELEASE_PRICE_POLL_MS);
            self.cold.release_poll_due = Some(at);
            self.arm_release_timer(at);
        }
    }

    /// **Whether held order `h`, its release due, waits for its account's first reconcile pass** (decision 0246's
    /// amendment of 2026-12-20): it would OPEN ([`CoreThread::closes_in_wait`]) while that pass is owed, so no limit has
    /// seen the orders the venue still holds. It waits with no deadline of its own (its `gtd` still ends it), its HELD
    /// row saying why, and the first poll after the pass releases it, judged by the cap and the gate on the full book.
    /// One bit read while no account waits.
    ///
    /// How often: once per held order whose release holds, per fired release timer.
    fn release_waits_first_pass(&self, h: &vike_journal::OrderHeldRelease) -> bool {
        self.rare & RARE_FIRST_PASS_OWED != 0 && self.held_opens_in_wait(h)
    }

    /// [`Self::release_waits_first_pass`]'s judgement, out of line.
    ///
    /// How often: once per held order whose release holds while an account owes its first reconcile pass.
    #[cold]
    #[inline(never)]
    fn held_opens_in_wait(&self, h: &vike_journal::OrderHeldRelease) -> bool {
        let Some(i) = self.held_release_engine_index(h) else { return false };
        let r = &h.request;
        self.first_pass_owed(i)
            && !self.closes_in_wait(i, r.symbol, (r.side, r.qty, r.reduce_only), &r.order_client_id)
    }

    /// Cancel the HELD order numbered `order` (the one `order_location` found), with no venue call. The order ENDS where
    /// its owner hears it ([`Self::end_held_release`]).
    ///
    /// How often: once per cancel of an order held for its release (`OrderLocation::HeldRelease`).
    pub(crate) fn cancel_held_release(&mut self, order: OrderCoreId) {
        self.end_held_release(order, false);
    }

    /// Drop the held order numbered `order` and END it: registered on its engine as the order the node accepted
    /// and held, then a terminal `OrderCanceled`, through the lane a venue's cancel takes (the owning
    /// mount's lifecycle, the order list), and one ring line, which names a `mass_cancel`. A replay re-derives both from the
    /// journaled cancel it re-applies. An order whose account runs no engine is only said. A held
    /// bracket exit keeps its own shape (`cancel_held`: no event). `false` iff `order` was not held.
    ///
    /// How often: once per held order a cancel or a mass-cancel ends.
    fn end_held_release(&mut self, order: OrderCoreId, mass_cancel: bool) -> bool {
        let Some(h) = self.cold.held_releases.with(&mut self.rare, |s| s.shift_remove(order))
        else {
            return false;
        };
        self.cold.release_waiting.shift_remove(order);
        let key = h.request.order_client_id;
        let Some(engine_index) = self.held_release_engine_index(&h) else {
            let (order, account) = (self.name_of_key(key), h.route_key);
            self.say_held_release(&if mass_cancel {
                NoteCoreHeldRelease::EndedMassCancelNoEngine { order, account }
            } else {
                NoteCoreHeldRelease::EndedNoEngine { order, account }
            });
            return true;
        };
        let now = self.engine(engine_index).now_ms;
        let mut mo = vike_model::OrderRecord::new(h.request);
        mo.status = vike_model::OrderStatus::Accepted; // accepted by the node, which held it
        mo.created_ms = Some(now);
        self.engine_mut(engine_index).registry.insert_full_as(key, mo, Some(order));
        if self.keeps_recent() {
            let order = self.name_of_key(key);
            self.say_held_release(&if mass_cancel {
                NoteCoreHeldRelease::EndedMassCancel { order }
            } else {
                NoteCoreHeldRelease::Ended { order }
            });
        }
        self.publish_synthesized(
            engine_index,
            Event::OrderCanceled(vike_model::events::OrderCanceled {
                order_client_id: key,
                // the cause says it (`CancelCause::ReleaseRefused`); the words are the note's
                timestamp: now,
                error: None,
                // both callers end it before its release: a cancel by key, a mass-cancel
                cause: vike_model::events::CancelCause::ReleaseRefused,
                filled_qty: None,
            }),
            None,
        );
        true
    }

    /// Modify a HELD order in place (it is not at a venue): the quantity, and the prices where
    /// `vike_model::modified_prices` lands them on its kind. The pre-trade gate judges the new terms at
    /// the release. Returns `true` iff the order keyed `key` was held.
    ///
    /// How often: once per modify verb that names no held leg (`hot/routed.rs`'s `Modify` arm), in a backtest
    /// and live: one bit read while no order is held for its release.
    pub(crate) fn modify_held_release(
        &mut self,
        key: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
    ) -> bool {
        // An adjustable stop's price is never changed (`ADJUSTABLE_MODIFY_REASON`, the words every book
        // refuses it in, which `NoteCoreHeldRelease::ModifyRefusedAdjustable` carries); its size moves, here as in place.
        let Some(order) = self.held_release_of_key(key) else { return false };
        let adjustable_on = self
            .cold
            .held_releases
            .get(order)
            .filter(|h| h.request.adjust.is_some())
            .map(|h| h.request.venue);
        if let (true, Some(venue)) =
            (new_price.is_some() || new_trigger_price.is_some(), adjustable_on)
        {
            let order = self.name_of_key(key);
            self.say_held_release(&NoteCoreHeldRelease::ModifyRefusedAdjustable { order });
            // a held order is in no registry, so no fold carries the refusal: told here (decision 0305)
            let refusal =
                vike_execution::execution_engine::RefusalExecutionOrder::AdjustableModify { venue };
            let kind = vike_model::OrderEventKind::ModifyRejected {
                error: vike_errors::NestedError::new(refusal.error_code()),
            };
            self.tell_modify_refused(key, kind);
            return true;
        }
        // Judged by the trading status of its engine (door spec §9 item 2): refused, it keeps its terms.
        let Some(h) = self.cold.held_releases.get(order) else { return false };
        let r = &h.request;
        let terms = (r.symbol, r.side, new_qty.unwrap_or(r.qty), r.reduce_only);
        if let Some(engine_index) = self.held_release_engine_index(h)
            && self.held_modify_refused(key, engine_index, terms)
        {
            return true;
        }
        let Some(h) = self.cold.held_releases.get_mut(order) else { return false };
        let req = &mut h.request;
        if let Some(q) = new_qty {
            req.qty = q;
        }
        let (price, trigger) =
            vike_model::modified_prices(&req.order_type, new_price, new_trigger_price);
        if let Some(p) = price {
            req.price = Some(p);
        }
        if let Some(t) = trigger {
            req.trigger_price = Some(t);
        }
        let order = self.name_of_key(key);
        self.say_held_release(&NoteCoreHeldRelease::Modified { order });
        true
    }

    /// Drop every held order in a `(venue, symbol)` scope (`None` = any), narrowed to the orders of
    /// `engines` when the payload named an account — the mass-cancel twin of
    /// [`Self::cancel_held_release`], scoped as `clear_held_scope` scopes the held bracket exits (`owner`: a mount's own
    /// mass-cancel, only the orders that mount minted).
    ///
    /// How often: once per mass-cancel or market exit (`cold/exit.rs`), in a backtest and live: one `is_empty`
    /// while no order is held for its release.
    pub(crate) fn clear_held_releases(
        &mut self,
        venue: Option<vike_model::Venue>,
        symbol: Option<vike_marketdata::Symbol>,
        engines: Option<&[usize]>,
        owner: Option<usize>,
    ) {
        if self.cold.held_releases.is_empty() {
            return;
        }
        let doomed: Vec<OrderCoreId> = self
            .cold
            .held_releases
            .iter()
            .filter(|(c, h)| {
                venue.is_none_or(|v| h.request.venue == v)
                    && symbol.is_none_or(|s| h.request.symbol == s)
                    && engines.is_none_or(|set| {
                        self.held_release_engine_index(h).is_some_and(|i| set.contains(&i))
                    })
                    && owner.is_none_or(|m| self.hot.orders.mount(*c) == Some(m))
            })
            .map(|(c, _)| c)
            .collect();
        for c in doomed {
            self.end_held_release(c, true);
        }
    }

    /// The held orders as rows of the published HELD list (`CoreSnapshot::held_exits`, beside the held
    /// bracket exits): each with its account and its release, which the doors show as HELD and when.
    /// Called from `publish` only while something is held.
    ///
    /// How often: once per snapshot publish while an order is held for its release.
    pub(crate) fn held_release_views(&self) -> Vec<vike_execution::OrderHeldView> {
        self.cold
            .held_releases
            .iter()
            .map(|(order, h)| {
                let r = &h.request;
                let waits = self.cold.release_waiting.get(order);
                vike_execution::OrderHeldView {
                    // `Copy`s of the request's typed names: nothing rendered (the snapshot carries the table).
                    order_client_id: r.order_client_id,
                    venue: vike_model::Named::Known(r.venue),
                    symbol: r.symbol,
                    side: r.side,
                    qty: r.qty,
                    order_type: r.order_type.clone(),
                    price: r.price,
                    trigger_price: r.trigger_price,
                    parent_order_id: None,
                    account: label_on_venue(h.route_key, r.venue).filter(|l| !l.is_default()),
                    release: r.release,
                    waiting_says: waits.map(|(_, says)| Arc::clone(says)),
                    // Its terms: `Copy`s of an `Option` each, no allocation.
                    attributes: r.attributes,
                    trail_percent: r.trail_percent,
                    adjust: r.adjust,
                    display_quantity: r.display_quantity,
                    reduce_only: r.reduce_only,
                    mount: self.order_live_mount(order),
                }
            })
            .collect()
    }

    /// Assembly: give each restored held order its engine row and its timer back. A release that came
    /// while the node was down fires at the first boundary (in release-time order, `release_due`).
    ///
    /// How often: once per core, at assembly; its work only after a restart that restored a held order.
    pub(in crate::runtime) fn rehold_restored_releases(&mut self) {
        if self.cold.held_releases.is_empty() {
            return;
        }
        // Published at the first idle moment, so the held rows are listed before any message arrives.
        self.hot.dirty = true;
        let entries: Vec<(OrderClientId, OrderIdKey, Option<usize>, i64)> = self
            .cold
            .held_releases
            .iter()
            .map(|(_, h)| {
                (
                    self.name_of_key(h.request.order_client_id),
                    h.request.order_client_id,
                    self.held_release_engine_index(h),
                    h.request.release.map_or(0, |r| r.at),
                )
            })
            .collect();
        for &(_, key, engine_index, at) in &entries {
            if let Some(i) = engine_index
                && self.order_client_id_row_needed(i)
            {
                self.set_row_of_key(key, i);
            }
            self.arm_release_timer(at);
        }
        let orders = vike_errors::List::texts(entries.iter().map(|(c, ..)| c));
        self.say_held_release(&NoteCoreHeldRelease::Restored { count: entries.len(), orders });
    }
}

/// **Whether the VENUE holds `req`'s release itself** (decision 0267's 2.6, the owner's answer A, "it has
/// to be under IBKR control"): the row `capabilities` lists the attribute word `release` (IB's `goodAfterTime` on
/// the socket backend), the engine's account backend says it holds one (`native`, the engine's
/// `native_time_release` fact: the row alone would send a Client Portal account's release, which shares
/// ibkr's row, to a bridge that refuses it), and the release states NO price condition. Then the core
/// does not hold the order:
/// `lower_submit` sends it at once with its release, the pre-trade gate judges it at accept, and it rests
/// at the venue as any order does (a cancel, a mass-cancel and a HALT reach it there; a restart never
/// cancels it). A price condition is always held here, on its own venue or another one. It reads the
/// request, the capability table and the engine's fact (which `EngineSnapshot::native_time_release`
/// carries), so the replay core, which re-applies the submit through `lower_submit`, decides the same.
///
/// How often: once per submit that carries a release ([`CoreThread::release_held_by_venue`]).
pub(crate) fn venue_holds_release(
    capabilities: &vike_venues::VenueCapabilities,
    native: bool,
    req: &OrderRequest,
) -> bool {
    native
        && req.release.is_some_and(|r| r.price.is_none())
        && capabilities.order_attributes.contains(vike_venues::OrderAttribute::Release)
}
