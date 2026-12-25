//! `apply_intent` — THE order-write lowering site: every OrderIntent from every origin (external
//! Command path, LiveBroker strategy drain, conditional FIRE, margin-call liquidation) is meant to
//! flow through here — mint → route → RiskGate (inside `submit_order`) → client — so order
//! submission has one gated, mint-consistent path. (A source-scan test in the control-boundary
//! tests enforces that no engine submit call lives outside this file and its `apply/` children.) `use super::*` re-exports
//! the parent fold module's imports.
//!
//! **An order is born at the core's clock, where the core sends it** (T2, PR #4651): an operator's at its entry
//! (`crates/vike-core/src/runtime/apply.rs`'s `enter_operator_order`, whose doc lists every site), a bar step's at the core's
//! clock, which is its bar's CLOSE (the stepper's moment close on history, the reading at the close live and never before
//! it; never a per-order sum: `crates/vike-core/src/runtime/strategy_drive.rs`'s `drain_step_buffered`). ⚠ That clock is
//! `core_clock`'s, the reading stamped once per message and per due timer, NEVER an engine's `now_ms`: every order a moment
//! lowers before its steps (a fired stop, the account checks') moves that to the bar's OPEN. A birth reads it (the
//! order events' and ends' deliveries, the hooks', the status and the cuts a bar step tells, at its close, a timer's arm, a
//! book's emulated step; its doc lists them and the ones that keep their own time by design: a tick's, an `on_fill`'s, a
//! fired order's, `on_start` at a moment's open, the mark and reference-quote hooks), or `core_clock_of` where an
//! engine's own event releases a child (an OTO's, an OUO's resize), and a sandboxed bar reply its hook's `now()`
//! (`MountReply::strategy_now`). ⚠ **Its one floor** (`seen_clock`): what a hook or an order event's delivery places is
//! never born before the close of the newest bar its mount was lent, so a live core whose source runs ahead of its clock
//! dates a midnight fold's order at or after midnight (a no-op on history). And a held release,
//! a released OTO child, an emulated child and a modify's replacement when each is sent. A paper book anchors a `day` on the
//! stamp; the core's own day sweep on `created_ms`, a replacement on its chain root's (`sweep_gtd_expiry`). ⚠ **A journal
//! whose FIRST `Snapshot` predates this PR replays with the new stamps, and the offline fence (the `replay_journal` bin,
//! `replay_offline`) reads `HashMismatch`** when the older build journaled after that `Snapshot` any of: an operator's
//! order (now stamped at its record's `now_ms`; the older build sent it unstamped), a held release, a released OTO or
//! order-list child, an emulated child, or a cancel-then-new replacement (each now stamped at its replayed clock; the
//! older build kept its parent's or original's stamp). A one-time replay-check mismatch across the upgrade, never for a
//! journal begun after it, as the native time release's: it lasts until the archive pass moves the older segments out
//! (`vike_journal`'s `prune_before_latest_snap`). Only a one-engine journal with no waker record reaches that check (its
//! core armed none of the risk clock, the stuck-order watchdog and a dead-man): a live core always arms the risk clock,
//! whose journaled waker ticks `replay_from` refuses first (`Unsupported`). A strategy's order carries its stamp in its
//! record and replays as written. The boot restore is
//! unaffected: it takes its base `Snapshot` as written (a paper book rests an unstamped order on
//! its `created_ms`, `vike_paper`'s `rest_journaled`), and a crash tail it refolds stamps those orders at their records'
//! clocks (`crates/vike-core/tests/journal/boot_restore/paper_book_orders.rs`'s `a_day_order_keeps_its_day_across_a_restart`).
//! No journal format step: it would keep the older build's stamping at five sites as a second law, gated per record, and
//! a reader exposes only the latest segment's version (`vike_journal::Journal::latest_segment_version`), for one offline
//! check.

use super::*;

mod combo;
mod conditional;
/// What an arm, a disarm and a core-held stop say in the recent-events ring (`conditional_notes.rs`'s module doc).
pub(crate) mod conditional_notes;
/// The OTO/OCO/OUO drive (`contingency.rs`'s module doc).
pub(crate) mod contingency;
/// What the OTO/OCO/OUO drive says in the recent-events ring (`contingency_notes.rs`'s module doc).
pub(crate) mod contingency_notes;
mod exit;
/// The modify of a resting order: native, or cancel-then-new (`modify.rs`'s module doc).
pub(crate) mod modify;
/// A history core's cancel and modify by the order's number (`numbered.rs`'s module doc).
mod numbered;
mod order_list;
mod routed;
mod submit;

/// Does this request's reserved contingency slots declare it a member of an OTO/OCO group? Plain
/// orders (the byte-identical path) answer `false` and are never entered into the contingency book.
/// The `build_bracket` lowering stamps `contingency_type = "OTO"` on the entry and
/// `parent_order_id`/`linked_order_ids` on the exits — any of the three marks a leg.
fn has_contingency_links(req: &OrderRequest) -> bool {
    req.parent_order_id.is_some()
        || !req.linked_order_ids.is_empty()
        || req.contingency_type.is_some()
}

/// Strip the OTO/OCO linkage from a request about to go to the VENUE. The core emulates OTO/OCO in
/// its own [`vike_execution::ContingencyBook`], so the venue — or an OCO-enforcing test client like the
/// paper exchange — must see a PLAIN order. Left intact, a client that also holds OTO children would
/// RE-hold a just-released exit (whose parent already filled and can never re-arm it there),
/// dead-locking the fill. No mounted venue enforces OCO/OTO natively today; a future native-OCO
/// venue would pass the linkage through here instead of stripping it.
fn strip_contingency_links(mut req: OrderRequest) -> OrderRequest {
    req.parent_order_id = None;
    req.linked_order_ids.clear();
    req.contingency_type = None;
    req.order_list_id = None;
    req
}

/// The operator's entry stamp ([`CoreThread::enter_operator_order`]'s doc): each plain order and each batch leg the
/// sender handed in is born at the core's `now`. A bracket, an order list and a combo are stamped by their own
/// lowerings. A replay stamps an operator's journaled order with it where it reads the record
/// (`crates/vike-core/src/replay/refold.rs`'s `replay_tail`).
pub(crate) fn stamp_at_entry(intent: &mut OrderIntent, now: i64) {
    match intent {
        OrderIntent::Submit(req) => req.timestamp = now,
        OrderIntent::SubmitBatch(reqs) => reqs.iter_mut().for_each(|r| r.timestamp = now),
        _ => {}
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The ONE [`OrderIntent::MassCancel`] leg of a [`OrderIntent::MarketExit`], scoped exactly as
    /// the exit is (`None` ⇒ every engine + every conditional book; `Some(v)` ⇒ every engine OF
    /// THAT EXCHANGE that the exit's own route reaches + that venue's books).
    ///
    /// ⚠ The second half said "that engine", singular, and it was the defect rather than the
    /// description: the arm resolved ONE engine through `CoreThread::route_of`, so a venue-scoped
    /// exit on a two-account node cancelled the default account's book and left the second
    /// account's resting orders live — free to fill straight after the flatten legs and put the
    /// operator back in. The arm fans over [`Self::exit_scope_engines`] now.
    ///
    /// `account` is the EXIT's own, carried onto the leg so the cancel narrows exactly as the exit
    /// does — including the core-held protection the `MassCancel` arm clears (held bracket exits,
    /// armed conditionals), which a leg carrying `None` would clear for every account of the venue
    /// even under a route that names one engine. The exit has already resolved (or refused) the
    /// account before this leg is built, so the leg's own resolution cannot refuse.
    pub(crate) fn market_exit_mass_cancel(
        venue: Option<vike_model::Venue>,
        account: Option<&vike_model::accounts::account_keys::AccountLabel>,
    ) -> OrderIntent {
        OrderIntent::MassCancel { venue, symbol: None, account: account.cloned() }
    }

    /// The FLATTEN legs of a [`OrderIntent::MarketExit`]: ONE [`OrderIntent::Flatten`] per non-flat
    /// position, PAIRED WITH THE ENGINE INDEX IT WAS READ FROM, walked engine by engine (primary
    /// first, then extras in registration order) and, within an engine, in the `Account`
    /// `positions` IndexMap's own insertion order. `Flatten` itself re-resolves the size and
    /// submits a `reduce_only` MARKET for `|position|` at apply time.
    ///
    /// ⚠ **THE INDEX IS HALF THE LEG, and it used to die on the line that built one.** A
    /// `Flatten` names a venue and a symbol and nothing else, so two accounts of one exchange
    /// holding a position in one symbol produced BYTE-IDENTICAL intents — and downstream
    /// `CoreThread::engine_index_for_sole_account_of` resolves a venue to that venue's DEFAULT
    /// account. Both legs landed on the default book: it was flattened twice (its own size
    /// re-resolved each time, so the second leg REVERSED it), and the second account was never
    /// flattened at all. The caller lowers each leg with
    /// [`super::EngineRoute::Engine`], so the order acts on the book the position was read out of.
    ///
    /// `route` is the exit's own route and it scopes the WALK through
    /// [`Self::exit_scope_engines`]: an unscoped exit reads every engine, a venue-scoped one
    /// reads every engine of that exchange, and an exit a labelled mount issued against its own
    /// venue reads that mount's engine alone — a strategy's exit has no business closing another
    /// account's position.
    ///
    /// This function READS ONLY (`&self`) — it mints nothing, sends nothing, and touches no
    /// engine. That is what makes the compound verb replay-deterministic without a journal record
    /// of its own: a replay that folded the same record prefix holds the same positions, so this
    /// returns the same intent list in the same order, so the same order client ids are minted downstream.
    ///
    /// **Called AFTER the mass-cancel has been applied**, never before — see the
    /// [`OrderIntent::MarketExit`] arm of [`Self::apply_intent`] for why (the mass-cancel's own
    /// `pump_client` can fold a fill that OPENS a position on a symbol that was flat a moment
    /// earlier; a list snapshotted before the cancel would have no leg for it and the exit would
    /// leave that position on).
    ///
    /// SCOPE NOTE (hedge mode): only `PositionSide::Both` legs are expanded, because
    /// `Engine::position_size_of` — the size `Flatten` resolves through — is read at
    /// `(venue, symbol, PositionSide::Both)`. A hedge-mode LONG/SHORT leg would expand into a `Flatten` that
    /// resolves 0.0 and no-ops, so it is skipped here rather than emitted as a dead intent. Those
    /// venues need per-leg closing intents, which the primitive vocabulary does not carry yet.
    pub(crate) fn market_exit_flatten_legs(
        &self,
        route: EngineRoute,
        venue: Option<vike_model::Venue>,
    ) -> Vec<(usize, OrderIntent)> {
        let mut out = Vec::new();
        for index in self.exit_scope_engines(route, venue) {
            let engine_venue = self.engine(index).venue;
            if venue.is_some_and(|v| engine_venue != v) {
                continue;
            }
            for ((key, side), pos) in self.engine(index).account.positions.iter() {
                if *side != vike_model::events::PositionSide::Both
                    || key.venue != engine_venue
                    || pos.size == 0.0
                {
                    continue;
                }
                out.push((
                    index,
                    // the key's venue is this engine's own (filtered above)
                    OrderIntent::Flatten { venue: engine_venue, symbol: key.symbol, account: None },
                ));
            }
        }
        out
    }

    /// PURE expansion of the compound [`OrderIntent::MarketExit`] ("get me out") into the existing
    /// primitive intents, in deterministic order: the mass-cancel leg
    /// ([`Self::market_exit_mass_cancel`]) followed by the flatten legs
    /// ([`Self::market_exit_flatten_legs`]) *as of right now*.
    ///
    /// INSPECTION/TEST HELPER ONLY. The live arm does NOT apply this list wholesale — it applies
    /// the mass-cancel, then RE-derives the flatten legs from the post-cancel state (see the
    /// `MarketExit` arm). Snapshotting the whole plan up front would miss a position opened by a
    /// fill the mass-cancel's own pump folded.
    ///
    /// Expands the EXTERNAL command path ([`EngineRoute::Payload`]) — the operator's panic button,
    /// which is what the replay-determinism comparison folds — and drops each leg's engine index,
    /// because the property it exists to show is that two cores mint the same INTENT LIST. Which
    /// book each leg lands on is [`Self::market_exit_flatten_legs`]'s own assertion.
    #[cfg(test)]
    pub(crate) fn expand_market_exit(&self, venue: Option<vike_model::Venue>) -> Vec<OrderIntent> {
        let mut out = vec![Self::market_exit_mass_cancel(venue, None)];
        out.extend(
            self.market_exit_flatten_legs(EngineRoute::Payload, venue).into_iter().map(|(_, i)| i),
        );
        out
    }

    /// Lower one [`OrderIntent`] onto the engine apply surface. `now` stamps the target engine's
    /// clock. Returns order client ids of orders SUBMITTED by this intent (see module + call sites).
    ///
    /// Says nothing about WHY any cancel this intent lowers is being issued, so those cancels reach
    /// the venue as [`OrderCancelIntent::Unspecified`] — the flatten-safe value, which no venue may hold
    /// back. That is the right answer for the EXTERNAL command path (a DOM click, a tradehub
    /// ticket, a CLI verb): the operator's intent is genuinely unknown here, and guessing "routine"
    /// on their behalf could shed a cancel they meant as an exit. A caller that DOES know uses
    /// [`Self::apply_intent_with_cancel_intent`].
    pub(crate) fn apply_intent(&mut self, intent: OrderIntent, now: i64) -> Vec<OrderClientId> {
        self.apply_intent_with_cancel_intent(intent, now, OrderCancelIntent::Unspecified)
    }

    /// An operator's order where it enters the core, `dispatch`'s `Command::Order` arm, before
    /// [`Self::apply_intent`] lowers it: stamped, then a cancel the registry cannot act on is said out loud
    /// ([`Self::report_unheld_cancel`]).
    ///
    /// **THE ORDER'S BIRTH IS THE CORE'S CLOCK** (T2, the coordinator's rulings of 2026-12-21 and 2026-12-22): an
    /// order a sender hands the core is stamped the core's `now` here, whatever its sender wrote in whatever unit, and
    /// a paper book anchors a `day` order on that stamp (`vike_paper`'s `day_anchor_of`). This door is the one a
    /// sender's value arrives through. Every other order the core sends was stamped `now` where the core built it: a
    /// strategy's by its drain (`CoreThread::drain_submission`; a bar step's at the core's clock, its bar's close,
    /// `CoreThread::drain_step_buffered`), a fire's and a flatten's by their builders, a bracket, an order list and a
    /// combo by their lowerings, a held order again at its release ([`Self::apply_routed_order`]), a held OTO child at
    /// its parent's fill (`drive_contingency_on_fill`), an emulated order's child at its placement
    /// (`apply_emulated_step`) and a modify's replacement at its placement (`place_replacement`; its day stays its
    /// chain's, `sweep_gtd_expiry`). The journal holds the order as its sender handed it (the write-ahead runs before
    /// this arm), so a replay stamps an operator's record at the record's stamp where it reads it, the live core's
    /// `now` here, and the replay core skips this stamp: a strategy's, a fire's or a flatten's record it re-applies
    /// through this door keeps the stamp its builder wrote, and a release, a released child, an emulated child and a
    /// replacement are stamped at the replayed clock, deterministically, as the live core stamped them.
    ///
    /// Out of line, the one call the arm made before the stamp (the report's): inlined into `apply_intent`, the stamp
    /// moved `dispatch`'s code and the path of every order of the bars it folds (F0 2026-12-22, `core-msg`: 1
    /// instruction an order). Answers the clock it stamped with (`CoreThread::core_clock`), the arm's lowering time.
    #[inline(never)]
    pub(crate) fn enter_operator_order(&mut self, intent: &mut OrderIntent) -> i64 {
        let now = self.core_clock();
        if !self.hot.config.replay_core {
            stamp_at_entry(intent, now);
        }
        self.report_unheld_cancel(intent);
        now
    }

    /// [`Self::apply_intent_with_cancel_intent`] routed by the PAYLOAD's venue — the external
    /// command path, and the only routing an operator ticket, a DOM click or a CLI verb can carry.
    pub(crate) fn apply_intent_with_cancel_intent(
        &mut self,
        intent: OrderIntent,
        now: i64,
        cancel_intent: OrderCancelIntent,
    ) -> Vec<OrderClientId> {
        self.apply_intent_routed(intent, now, cancel_intent, EngineRoute::Payload)
    }

    /// **[`Command::OrderOn`], the arm of a journal REPLAY**: lower `order.intent` through the same
    /// [`Self::apply_intent_routed`] a mount's intent, a conditional's fire and a margin call's release
    /// reach, onto the engine `order.route_key` names — [`EngineRoute::Engine`], which defers to the
    /// payload for an intent on another exchange exactly as the mount's own route does
    /// ([`Self::routed_engine`]). A key no engine carries is a refusal NOTE and nothing is applied: a
    /// replay that cannot place a record says so and the restore reads the numbers it has (it must not
    /// guess an engine).
    ///
    /// Only `refold_records` sends it, so it is `#[cold]` and out of line: the `Command` match in
    /// `dispatch` stays the shape it had. The cancel is `Unspecified`, the value the external path
    /// uses, and no operator-cancel note is made (a replayed cancel is not an operator's).
    ///
    /// On the REPLAY core alone (`CoreConfig::replay_core`), a key that names no engine but one of its
    /// MOUNTS (its mount id) lowers the intent as that mount's ([`Self::apply_strategy_intent`],
    /// `EngineRoute::Mount`): the replay of a v2 journal's strategy record, so the replay core mints the
    /// strategy's labels exactly as the live core did (decision 0270; `crates/vike-core/src/replay/refold.rs`'s
    /// `replay_tail`). A live core refuses such a key like any other it holds no engine for.
    ///
    /// Also on the replay core alone, a key that names the OLD order of a modify in flight is the journal's
    /// record of that modify's replacement (its `MintedSubmit` naming what it `replaces`): it is placed here,
    /// at the record's stamp and the record's size, through the modify's own path
    /// ([`Self::place_journaled_replacement`]).
    #[cold]
    #[inline(never)]
    pub(crate) fn apply_routed_order(&mut self, order: vike_execution::RoutedOrder) {
        let vike_execution::RoutedOrder { route_key, mut intent } = order;
        // every order this door lowers is born at the core clock (`CoreThread::core_clock`)
        let now = self.core_clock();
        // the record's word looked up once where it enters (no insert: a word no order carries names no modify's)
        if self.hot.config.replay_core
            && !self.cold.modifies.is_empty()
            && let OrderIntent::Submit(req) = &intent
            && self
                .key_lookup(&route_key)
                .is_some_and(|old| self.place_journaled_replacement(old, now, req.qty))
        {
            return;
        }
        // The word is read ONCE, here, where the record enters: an account's key names its engine; a mount id
        // or any other word names none (`vike_execution::RoutedOrder` says why the field is text).
        let engine = AccountRef::from_word(&route_key)
            .ok()
            .and_then(|key| self.engine_index_for_route_key(key));
        if engine.is_none()
            && self.hot.config.replay_core
            && let Some(slot) = self.hot.mount_ids.position_of(&route_key)
            && self.hot.mounts[slot].is_some()
        {
            self.apply_strategy_intent(intent, now, slot);
            return;
        }
        match engine {
            Some(engine_index) => {
                // A held order's RELEASE (`held_release.rs`) comes through this door alone: its entry
                // leaves the table here, and `lower_submit` reads the flag back. It is born again here, at
                // the core's `now`: it reaches the venue with no release left, and its `day` counts from here.
                if let OrderIntent::Submit(req) = &mut intent {
                    let releasing = self.take_held_release(req);
                    set_rare_flag(&mut self.rare, RARE_RELEASING, releasing);
                    if releasing {
                        req.timestamp = now;
                    }
                }
                self.apply_intent_routed(
                    intent,
                    now,
                    OrderCancelIntent::Unspecified,
                    EngineRoute::Engine(engine_index),
                );
                self.rare &= !RARE_RELEASING;
            }
            None => {
                let route_key = route_key.to_string();
                self.say_note(&NoteCoreOrder::OrderOnNoEngine { route_key });
            }
        }
    }
}

#[path = "tests/apply.rs"]
#[cfg(test)]
mod apply_tests;
