//! COLD: the order-write lowering's doors, which no backtest path runs: an operator's order where it enters the core
//! (`enter_operator_order`, `stamp_at_entry`) and is lowered by the payload's venue (`apply_intent`,
//! `apply_intent_with_cancel_intent`), a journal replay's routed record and a held order's release
//! (`apply_routed_order`), and the panic button's legs (`market_exit_mass_cancel`, `market_exit_flatten_legs`). A
//! strategy's order is lowered by `apply_strategy_intent` through the same `apply_intent_routed`. The two
//! contingency-link strippers a linked leg and a replacement ask before they go out (`strip_contingency_links`,
//! `strip_contingency_links_in_place`) are here too. The role's contract and its `apply/` root pages:
//! `crates/vike-core/src/runtime/apply.rs`.

use super::*;

/// The operator's entry stamp ([`CoreThread::enter_operator_order`]'s doc): each plain order and each batch leg the
/// sender handed in is born at the core's `now`. A bracket, an order list and a combo are stamped by their own
/// lowerings. A replay stamps an operator's journaled order with it where it reads the record
/// (`crates/vike-core/src/replay/refold.rs`'s `replay_tail`).
///
/// How often: once per operator's order at its entry ([`CoreThread::enter_operator_order`]) and once per
/// operator's record a replay re-applies (`replay_tail`); a strategy's order never.
pub(crate) fn stamp_at_entry(intent: &mut OrderIntent, now: i64) {
    match intent {
        OrderIntent::Submit(req) => req.timestamp = now,
        OrderIntent::SubmitBatch(reqs) => reqs.iter_mut().for_each(|r| r.timestamp = now),
        _ => {}
    }
}

/// Strip the OTO/OCO linkage from a request about to go to the VENUE. The core emulates OTO/OCO in
/// its own [`vike_execution::ContingencyBook`], so the venue — or an OCO-enforcing test client like the
/// paper exchange — must see a PLAIN order. Left intact, a client that also holds OTO children would
/// RE-hold a just-released exit (whose parent already filled and can never re-arm it there),
/// dead-locking the fill. No mounted venue enforces OCO/OTO natively today; a future native-OCO
/// venue would pass the linkage through here instead of stripping it.
///
/// How often: once per cancel-then-new modify begun (`begin_replace`) and per linked leg a lone lowering sends live
/// (`submit_linked_leg`); never for a plain order.
pub(in crate::runtime) fn strip_contingency_links(mut req: OrderRequest) -> OrderRequest {
    strip_contingency_links_in_place(&mut req);
    req
}

/// [`strip_contingency_links`] of a request where it lies: nothing of it is moved.
///
/// How often: once per leg of a linked group sent live (`place_linked_group`), per released OTO child
/// (`submit_resolved`) and per [`strip_contingency_links`]; never for a plain order.
pub(in crate::runtime) fn strip_contingency_links_in_place(req: &mut OrderRequest) {
    req.parent_order_id = None;
    req.linked_order_ids.clear();
    req.contingency_type = None;
    req.order_list_id = None;
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The ONE [`OrderIntent::MassCancel`] leg of a [`OrderIntent::MarketExit`], scoped exactly as
    /// the exit is (`None` ⇒ every engine + every conditional book; `Some(v)` ⇒ every engine OF
    /// THAT EXCHANGE that the exit's own route reaches + that venue's books).
    ///
    /// ⚠ "That exchange" is EVERY engine of it the route reaches, never one engine resolved for it: the arm fans over
    /// [`Self::exit_scope_engines`], since a venue-scoped exit on a two-account node that cancelled only the default
    /// account's book would leave the second account's resting orders live — free to fill straight after the flatten
    /// legs and put the operator back in.
    ///
    /// `account` is the EXIT's own, carried onto the leg so the cancel narrows exactly as the exit
    /// does — including the core-held protection the `MassCancel` arm clears (held bracket exits,
    /// armed conditionals), which a leg carrying `None` would clear for every account of the venue
    /// even under a route that names one engine. The exit has already resolved (or refused) the
    /// account before this leg is built, so the leg's own resolution cannot refuse.
    ///
    /// How often: once per `MarketExit` (the panic button, a mount's exit), and once per test expansion
    /// (`expand_market_exit`); never on the backtest path.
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
    /// ⚠ **THE INDEX IS HALF THE LEG.** A
    /// `Flatten` names a venue and a symbol and nothing else, so two accounts of one exchange
    /// holding a position in one symbol produce BYTE-IDENTICAL intents — and downstream
    /// `CoreThread::engine_index_for_sole_account_of` resolves a venue to that venue's DEFAULT
    /// account. Both legs would land on the default book: flattened twice (its own size
    /// re-resolved each time, so the second leg REVERSES it), and the second account never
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
    /// `Engine::position_size_of_key` — the size `Flatten` resolves through — is read at
    /// `(venue, symbol, PositionSide::Both)`. A hedge-mode LONG/SHORT leg would expand into a `Flatten` that
    /// resolves 0.0 and no-ops, so it is skipped here rather than emitted as a dead intent. Those
    /// venues need per-leg closing intents, which the primitive vocabulary does not carry yet.
    ///
    /// How often: once per `MarketExit`, after its mass-cancel; never on the backtest path.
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
    ///
    /// How often: never outside a test.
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
    ///
    /// How often: once per operator's order (`dispatch`'s `Command::Order` arm) and once per unmount that cancels its
    /// orders; a strategy's order is lowered by `apply_strategy_intent`, never here.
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
    ///
    /// The per-owner closing law judged the order before it came here (`hot/run_loop.rs`'s [`Self::handle`], through
    /// `cold/closing_only.rs`'s [`Self::operator_order_judged`]): a refused one never reaches `dispatch`.
    ///
    /// How often: once per operator's order, at `dispatch`'s `Command::Order` arm; never on the backtest path.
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
    ///
    /// How often: once per operator's order (through [`Self::apply_intent`]) and once per order a safety sweep
    /// lowers (the liveness dead-man, a mount's policy, the risk clock, the stuck-order watchdog); never on the
    /// backtest path.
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
    /// reach, onto the engine of the account `order.route_key` names — [`EngineRoute::Engine`], which defers to the
    /// payload for an intent on another exchange exactly as the mount's own route does
    /// ([`Self::routed_engine`]). A route no engine carries is a refusal NOTE and nothing is applied: a
    /// replay that cannot place a record says so and the restore reads the numbers it has (it must not
    /// guess an engine).
    ///
    /// Only `refold_records` (a replayed record) and `release_due` (a held order's release) send it, so it is
    /// `#[cold]` and out of line: the `Command` match in `dispatch` does not grow by it. The cancel is
    /// `Unspecified`, the value the external path
    /// uses, and no operator-cancel note is made (a replayed cancel is not an operator's).
    ///
    /// The route is TYPED by its sender (`vike_execution::RoutedOrderRoute`): the replay host says which of the three a
    /// record names, so nothing here reads a word. On the REPLAY core alone (`CoreConfig::replay_core`):
    /// - a MOUNT's route lowers the intent as that mount's ([`Self::apply_strategy_intent`], `EngineRoute::Mount`):
    ///   the replay of a v2 journal's strategy record, so the replay core mints the strategy's labels exactly as the
    ///   live core did (decision 0270; `crates/vike-core/src/replay/refold.rs`'s `replay_tail`). A live core refuses
    ///   it as it refuses an account it holds no engine for;
    /// - the route of a modify's REPLACEMENT names the OLD order of a modify in flight by its key (the journal's
    ///   `MintedSubmit` naming what it `replaces`): it is placed here, at the record's stamp and the record's size,
    ///   through the modify's own path ([`Self::place_journaled_replacement`]).
    ///
    /// How often: once per `Command::OrderOn`: a journal replay's order record, or a held order's release.
    #[cold]
    #[inline(never)]
    pub(crate) fn apply_routed_order(&mut self, order: vike_execution::RoutedOrder) {
        use vike_execution::RoutedOrderRoute;
        let vike_execution::RoutedOrder { route_key, mut intent } = order;
        // every order this door lowers is born at the core clock (`CoreThread::core_clock`)
        let now = self.core_clock();
        let replay = self.hot.config.replay_core;
        let engine = match route_key {
            RoutedOrderRoute::Account(key) => self.engine_index_for_route_key(key),
            RoutedOrderRoute::Replaces(old) => {
                if replay
                    && !self.cold.modifies.is_empty()
                    && let OrderIntent::Submit(req) = &intent
                    && self.place_journaled_replacement(old, now, req.qty)
                {
                    return;
                }
                None
            }
            RoutedOrderRoute::Mount(id) => {
                if replay
                    && let Some(slot) = self.hot.mount_ids.position(id)
                    && self.hot.mounts[slot].is_some()
                {
                    self.apply_strategy_intent(intent, now, slot);
                    return;
                }
                None
            }
        };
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
                // the route's word, rendered for the note (a replaced order's by the core's table)
                let route_key = match route_key {
                    RoutedOrderRoute::Account(key) => key.word(),
                    RoutedOrderRoute::Mount(id) => id.name().to_owned(),
                    RoutedOrderRoute::Replaces(old) => self.name_of_key(old).as_str().to_owned(),
                };
                self.say_note(&NoteCoreOrder::OrderOnNoEngine { route_key });
            }
        }
    }
}
