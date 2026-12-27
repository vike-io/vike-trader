//! An order no engine can take as named: several engines, the minted space, an account's refusals, an explicit id.
//!
//! **`lower_submit` REFUSES an operator's explicit order client id its routed engine holds ANSWERED or FINISHED** (decision 0207; the door's refusal
//! from the published snapshot is `crates/vike-tradehub/CLAUDE.md`'s pre-minted-id bullet, and this is the backstop for the window its
//! coalesced publish leaves). `crates/vike-core/src/runtime/refusals/unroutable.rs`'s `answered_order_client_id_status` is ONE registry probe (`status_of`) on the routed
//! engine, asked only when the submit brought its own order client id (`lower_submit`'s `minted` bool skips it for every strategy order, fired stop,
//! flatten; a bracket's legs never reach `lower_submit`); every status but `INITIALIZED` and `SUBMITTED` refuses, through `refuse_held_order_client_id`: a WARN and a ring line
//! and NOTHING else (an `OrderRejected` under the order client id would be applied to the HELD order, and a registry write is the defect), and it
//! sits before the core-held stop's arm, the stopped-account refusal and the capability preflight, whose synthesized rejects `insert` under the
//! order client id. ⚠ **An id a CORE-HELD store holds is refused whatever its state** (decision 0207's amendment of 2026-11-26):
//! `crates/vike-core/src/runtime/apply/modify.rs`'s `core_holds_key` (`held_orders`, `contingency`, `held_releases`, `emulated.working`,
//! `emulated.cond_engine`, the spent operator ids, and the core's own arm-id row `{session}a`, `is_core_arm_key`; NOT `restored_orders`,
//! which a replay core never holds) is the ONE predicate `refuse_explicit_order_client_id` and `order_key_in_use` ask, by the id's KEY: inline it
//! reads the stores' bits of `rare` (`core_holds_any`) and the key's row (`is_core_arm_key`), the lookups are the `#[cold]` `core_holds_keyed`, and
//! `crates/vike-core/src/runtime/cold/order_list.rs`'s `refuse_order_id_in_use` is the one `#[cold]` sentence naming the holder; the
//! matrix is `runtime/tests/apply/held_store_order_client_id.rs`. ⚠ A replay core frees an arm where the live core did
//! (`crates/vike-core/src/replay/refold.rs`'s `replay_tail`: a fire and a core-decided `OrderEmulationDisarmed` replay as a
//! `DisarmConditional`), but it re-applies no re-arm: the ids that would differ are covered by the spent ids and the arm-id form, which a
//! replay reproduces. An UNANSWERED registry order is the in-flight retry and passes: ⚠ `run_submit_hop`'s probe answers nothing, so its one order client id stays `INITIALIZED` and the
//! harness runs unchanged, and a probe that DID answer would be refused at the second sample (the liveness guard trips). Refusing every
//! held id cannot coexist with that harness at all (the registry never evicts, so cycling K order client ids reuses a held one at lap two), which is
//! why the exemption exists. An id the core itself refused is spent too (`synthesize_capability_reject` registers it `REJECTED`: a
//! corrected order needs a new id). `runtime/tests/apply/held_order_client_id.rs` holds the status matrix as an exhaustive `match`. The probe is on the submit lane (`submit-hop-*` read it; the three gated variants send no submit).

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// **A verb that names an order by its text alone, when two engines hold an order under that text** (one id on
    /// two accounts, decision 0207's point 5 and its amendment of 2026-11-28): refused in words and nothing sent,
    /// `true`. The text names neither order; the account is named by a verb that takes one
    /// (`mass-cancel <book> <symbol>`). Asked first by each arm of `apply_intent_routed` the table may answer for,
    /// on the intent whole; WHICH verbs name orders so is `OrderIntent::order_client_ids_named_by_text`'s table, the
    /// one the tradehub's door reads too (a cancel batch is refused whole). A core of one engine asks nothing; one of several probes each engine's
    /// registry once per id (per verb, never per message). Deterministic: it reads the replayed registries.
    ///
    /// `#[inline]` is the one-engine test alone: the probe is out of line, so the dispatch every order takes grows by
    /// one compare.
    #[inline]
    pub(crate) fn refuse_order_on_several_engines(&mut self, intent: &OrderIntent) -> bool {
        !self.hot.extra_engines.is_empty() && self.refuse_order_named_on_several_engines(intent)
    }

    /// [`Self::refuse_order_on_several_engines`] on a core of several engines.
    #[inline(never)]
    fn refuse_order_named_on_several_engines(&mut self, intent: &OrderIntent) -> bool {
        let Some((verb, ids)) = intent.order_client_ids_named_by_text() else { return false };
        let Some(&shared) = ids.iter().find(|&&key| self.engines_holding_key(key).nth(1).is_some())
        else {
            return false;
        };
        self.say_order_on_several_engines(verb, shared);
        true
    }

    /// [`Self::refuse_order_on_several_engines`]'s words: a WARN and a ring line, nothing else. A dead-man trip says
    /// them too, of an opening order it leaves out of its batch (`cold/mount_policy.rs`'s `cancel_engine_opening`).
    ///
    /// How often: once per refused verb, and once per order a dead-man trip leaves out; never per bar, quote or fill.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_order_on_several_engines(&mut self, verb: &'static str, key: OrderIdKey) {
        let books = vike_errors::List::texts(
            self.engines_holding_key(key).map(|i| self.engine(i).route_key.word()),
        );
        let order = self.name_of_key(key);
        let refusal = vike_model::RefusalOrderClientId::OnSeveralAccounts { verb, order, books };
        tracing::warn!(target: "vike_core::core", verb, "{refusal}");
        self.say_note(&refusal);
    }

    /// **A verb that brings an order client id of the id space this core mints its own orders in, which no order of
    /// the node holds** (decision 0207's amendment of 2026-11-28, point 3): refused whole in words and nothing sent,
    /// `true`. The generator may mint that very text for one of its own orders later, which would take the explicit
    /// order's number and replace its registry record. WHICH verbs bring ids is
    /// `OrderIntent::order_client_ids_brought`'s table, the one the tradehub's door reads too; asked first by each arm
    /// of `apply_intent_routed` the table may answer for, on the intent whole (a submit's, inside `lower_submit`), never
    /// inside `order_key_in_use` (the modify successor `R<n>` is of this space and takes the mint path), and not for a
    /// held order's own release (`releasing`: its id is the core's own mint).
    ///
    /// An id an order of the node holds already (any engine's registry, any status; a store the core holds orders in;
    /// the late-retry memory) is the holder rules' business, asked by each verb's lowering in its holder's words
    /// (`refuse_explicit_order_client_id`, `order_key_in_use`): a mint can no longer reach it, so it collides with no
    /// later order. Deterministic: a test of the key on the resumed session's space and the replayed stores.
    ///
    /// Out of line: it is asked only of a verb that may bring an id, and of a submit only once `lower_submit` has
    /// told an explicit id from a minted one (a minted order's hop asks nothing).
    #[inline(never)]
    pub(crate) fn refuse_minted_space_ids(&mut self, intent: &OrderIntent) -> bool {
        let Some((verb, ids)) =
            intent.order_client_ids_brought(self.hot.engine.registry.sessions())
        else {
            return false;
        };
        // the space and the holder rules asked of the key; only the id refused is rendered, for its words
        let Some(&ours) = ids.iter().find(|&&key| {
            self.key_in_minted_space(key)
                && self.engines_holding_key(key).next().is_none()
                && !self.core_holds_key(key)
                && !self.cold.recent_order_client_ids.contains_key(key)
        }) else {
            return false;
        };
        self.say_minted_space_id(verb, self.name_of_key(ours));
        true
    }

    /// **Whether `key` is of the id space this core mints its own orders in**
    /// (`vike_model::orders::client_id::OrderSessions::in_space` on the generator's space, numbers only): a v2 id of the
    /// core's own sources (`S`, `E`) under the session's tag, a v1 id of the session's prefix and a decimal. A session
    /// not of the generator's shape (said at assembly) asks the text rule instead, cold.
    #[inline]
    pub(crate) fn key_in_minted_space(&self, key: OrderIdKey) -> bool {
        match self.hot.order_client_id_gen.space() {
            Some(space) => self.hot.engine.registry.sessions().in_space(key, space),
            None => self.in_minted_space_text(key),
        }
    }

    /// [`Self::key_in_minted_space`] of a session not of the generator's shape: a FOREIGN key's text (its sender's), by
    /// the text rule; such a session's ids are foreign keys (a test's `sess1234`), so a key of ours is none of them.
    // shortcut: an off-shape session whose ids happen to split as ours (a 7-hex `deadbee`'s `deadbee12`) is not
    // matched; no generator mints one, upgrade to a rule over the key's parts if one ever does.
    #[cold]
    #[inline(never)]
    fn in_minted_space_text(&self, key: OrderIdKey) -> bool {
        !key.is_ours()
            && vike_model::orders::client_id::order_client_id_in_session_space(
                self.name_of_key(key).as_str(),
                self.hot.order_client_id_gen.session_str(),
            )
    }

    /// [`Self::key_in_minted_space`] of a text, parsed into the core's table: a test's premise.
    #[cfg(test)]
    pub(crate) fn in_minted_space(&self, order_client_id: &str) -> bool {
        self.key_in_minted_space(self.key_of_name(order_client_id))
    }

    /// [`Self::refuse_minted_space_ids`]'s words: a WARN and a ring line, nothing else (no event, no registry write).
    #[cold]
    #[inline(never)]
    fn say_minted_space_id(&mut self, verb: &'static str, order: OrderClientId) {
        let refusal = vike_model::RefusalOrderClientId::OfThisNodesSpace { verb, order };
        tracing::warn!(target: "vike_core::core", verb, "{refusal}");
        self.say_note(&refusal);
    }

    /// **THE ONE place an ambiguous command is refused** (a linked group's lowering through its words,
    /// [`Self::ambiguous_refusal`]), so no refusal can be written without the candidates and every one of them reads
    /// the same.
    ///
    /// Said TWICE on purpose, to the two surfaces that reach different people: `tracing::error!`
    /// for the JSON log an operator greps after the fact, and [`Self::say_note`] for the snapshot's
    /// recent-events ring, by id (a screen renders the words: the desktop, and `vike-trader`'s one-shot and its
    /// REPL), which is the only one the person who just clicked the button is looking at. Off the
    /// per-message fold: this is an order-lowering path.
    pub(crate) fn refuse_ambiguous(
        &mut self,
        verb: &'static str,
        venue: vike_model::Venue,
        candidates: &[String],
    ) {
        let refusal = Self::ambiguous_refusal(verb, venue, candidates);
        self.say_note(&refusal);
    }

    /// [`Self::refuse_ambiguous`]'s refusal, said to the log and returned for the ring: a LINKED GROUP's lowering notes
    /// it with its typed twin instead ([`Self::note_group_unminted`]).
    pub(crate) fn ambiguous_refusal(
        verb: &'static str,
        venue: vike_model::Venue,
        candidates: &[String],
    ) -> vike_model::RefusalOrderAccount {
        let refusal = vike_model::accounts::account_ambiguity::refusal(verb, venue, candidates);
        tracing::error!(
            target: "vike_core::core",
            venue = %venue,
            accounts = candidates.len(),
            "{refusal}"
        );
        refusal
    }

    /// **THE ONE place a command naming an UNHELD account is refused** (a linked group's lowering through its words,
    /// [`Self::unheld_account_refusal`]), the sibling of
    /// [`Self::refuse_ambiguous`] and said to the same two surfaces for the same reason: the JSON
    /// log an operator greps after the fact, and the recent-events ring the GUI, the Telegram
    /// channel and `vike-trader` render.
    ///
    /// ⚠ The operator-facing answer to this mistake is the node's EDGE refusing the ticket before
    /// the Ack — see `vike_model::accounts::account_ambiguity::unheld_account_refusal`, which argues why this
    /// text lists no candidates. What lands here is the core's own record that it declined to
    /// invent a destination, for the callers the edge does not sit in front of.
    ///
    /// Off the per-message fold: an order-lowering path, like its sibling.
    pub(crate) fn refuse_unheld_account(
        &mut self,
        verb: &'static str,
        venue: vike_model::Venue,
        account: &vike_model::accounts::account_keys::AccountLabel,
    ) {
        let (refusal, _) = self.unheld_account_refusal(verb, venue, account);
        self.say_note(&refusal);
    }

    /// [`Self::refuse_unheld_account`]'s refusal, said to the log and returned for the ring, with its group twin: a
    /// LINKED GROUP's lowering notes both ([`Self::note_group_unminted`]).
    pub(crate) fn unheld_account_refusal(
        &self,
        verb: &'static str,
        venue: vike_model::Venue,
        account: &vike_model::accounts::account_keys::AccountLabel,
    ) -> (vike_model::RefusalOrderAccount, vike_model::RefusalOrderGroup) {
        // An account the composition root knows and does NOT run (decision 0156) carries its reason
        // in `CoreConfig::not_running`; the refusal names it. One linear scan of a list sized by the
        // node's accounts, on a refusal — never the fold. The account is compared as its typed key.
        let key = AccountRef { venue, label: *account };
        let reason = self
            .hot
            .config
            .not_running
            .iter()
            .find(|nr| nr.account_key() == Some(key))
            .map(|nr| nr.reason.as_str());
        let refusal = vike_model::accounts::account_ambiguity::unheld_account_refusal(
            verb, venue, account, reason,
        );
        tracing::error!(
            target: "vike_core::core",
            venue = %venue,
            account = %account,
            "{refusal}"
        );
        let account = account.to_string();
        let group = match reason {
            Some(reason) => vike_model::RefusalOrderGroup::AccountNotRunning {
                account,
                reason: reason.to_string(),
            },
            None => vike_model::RefusalOrderGroup::AccountNotHeld { account },
        };
        (refusal, group)
    }

    /// **A verb that may open, naming NO account, for a venue whose DEFAULT account the node does not run** (decision
    /// 0156; the owner's A2 of 2026-11-29): refused by name as an account no engine runs ([`Self::refuse_unheld_account`]),
    /// `true`, before anything is minted. No engine resolves such a payload, and the lowering's `unwrap_or(0)` would hand
    /// it to ENGINE ZERO, another account's book or another exchange's. WHICH verbs open on one book is
    /// `OrderIntent::account_address`'s table (`OneBook`), the one the tradehub's door reads too (`not_running_refusal`);
    /// asked by each arm of `apply_intent_routed` the table names, on the intent whole. `lower_submit` asks the same of
    /// its own request (the submit hop's own spelling, which this leaves as it was). One `is_empty` on every node whose
    /// accounts all run.
    #[inline]
    pub(crate) fn refuse_default_not_running(
        &mut self,
        intent: &OrderIntent,
        route: EngineRoute,
    ) -> bool {
        !self.hot.config.not_running.is_empty()
            && self.refuse_default_not_running_listed(intent, route)
    }

    /// [`Self::refuse_default_not_running`] on a node that lists an account it does not run.
    #[cold]
    #[inline(never)]
    fn refuse_default_not_running_listed(
        &mut self,
        intent: &OrderIntent,
        route: EngineRoute,
    ) -> bool {
        let vike_model::OrderIntentAccount::OneBook { verb, venue, account: None } =
            intent.account_address()
        else {
            return false;
        };
        let default = vike_model::accounts::account_keys::AccountLabel::Default;
        let key = AccountRef { venue, label: default };
        if self.route_of_venue(route, venue).is_some()
            || !self.hot.config.not_running.iter().any(|nr| nr.account_key() == Some(key))
        {
            return false;
        }
        // A bracket's or an order list's refusal is noted with its typed twin (`note_group_unminted`).
        let group = match intent {
            OrderIntent::Bracket(spec) => Some((vike_model::OrderGroupKind::Bracket, spec.venue)),
            OrderIntent::OrderList(spec) => {
                Some((vike_model::OrderGroupKind::OrderList, spec.venue))
            }
            _ => None,
        };
        match group {
            None => self.refuse_unheld_account(verb, venue, &default),
            Some((kind, typed)) => {
                let (line, refusal) = self.unheld_account_refusal(verb, venue, &default);
                self.note_group_unminted(&line, kind, typed, refusal);
            }
        }
        true
    }

    /// **The refusal a verb on the STOPPED engine `engine_index` is refused by** (decision 0169;
    /// `OrderIntent::on_stopped_account` says which verbs): its typed denial (`AccountNotRunning` for the placeholder of
    /// an account that did not start, decision 0305's ruling 3, `AccountStopped` for every other) and the drain's own
    /// refusal for it (`account_refusal`), the one the submit tail's `refuse_for_stopped_account` says too.
    #[cold]
    #[inline(never)]
    pub(crate) fn stopped_account_refusal(
        &self,
        engine_index: usize,
    ) -> (vike_model::RefusalOrderDenial, RefusalCoreOrder) {
        let account = self.account_key(engine_index);
        if self.is_placeholder(engine_index) {
            (vike_model::RefusalOrderDenial::AccountNotRunning, self.not_running_refusal(account))
        } else {
            (
                vike_model::RefusalOrderDenial::AccountStopped,
                RefusalCoreOrder::AccountStopped { account },
            )
        }
    }

    /// **THE ONE place a command naming an account and NO venue is refused** — the third sibling,
    /// said to the same two surfaces. Reachable only by the risk-REDUCING verbs whose venue is
    /// optional (`MassCancel`, `MarketExit`), where the arm the frame would otherwise reach is the
    /// global one — see `vike_model::accounts::account_ambiguity::account_without_venue_refusal`.
    ///
    /// Off the per-message fold: an operator-command path, like its siblings.
    pub(crate) fn refuse_venueless_account(
        &mut self,
        verb: &'static str,
        account: &vike_model::accounts::account_keys::AccountLabel,
    ) {
        let refusal =
            vike_model::accounts::account_ambiguity::account_without_venue_refusal(verb, account);
        tracing::error!(target: "vike_core::core", account = %account, "{refusal}");
        self.say_note(&refusal);
    }

    /// **The status of the order engine `engine_index` holds under `order_client_id`, when the venue has ANSWERED it or
    /// it is FINISHED**; `None` for a free id and for an order still unanswered (`INITIALIZED`,
    /// `SUBMITTED`). The one question `lower_submit` asks of an operator's explicit order client id (decision 0207).
    ///
    /// The unanswered set is the in-flight RETRY, not a reuse: the first send is on its way, the
    /// gatewayhub's per-account dedup drops the repeat, and the venue's answer lands on the entry the
    /// retry wrote. Every other status is the case the registry's `insert` would turn into a lost
    /// order: an answered live order replaced by an `INITIALIZED` entry nobody will answer (the stuck-order
    /// watchdog then rejects it locally while the venue still holds the original), or a finished order's
    /// id given to a command the dedup swallows.
    ///
    /// ONE registry probe (a hash and a bucket), on the routed engine only: the adapters' dedup is per
    /// account, so the same id on another account's engine is another order. Only a submit that brought
    /// its own order client id asks (`lower_submit`'s `minted` branch skips it), which is why this is the whole
    /// cost on the measured submit hop and nothing on a strategy's. `#[inline]` so the probe is the
    /// only call it adds to `lower_submit`.
    /// Asked by the id's KEY (its request's: the door keyed it), no text.
    #[inline]
    pub(crate) fn answered_order_client_id_status(
        &self,
        engine_index: usize,
        key: OrderIdKey,
    ) -> Option<vike_model::OrderStatus> {
        use vike_model::OrderStatus::{Initialized, Submitted};
        // `status_of`: the orders held (a history core keeps no freed id; one of its minted space is refused at the
        // verb's entry, `refuse_minted_space_ids`)
        self.engine(engine_index)
            .registry
            .status_of(&key)
            .filter(|status| !matches!(status, Initialized | Submitted))
    }

    /// **THE ONE place an explicit order client id the engine holds is refused** ([`Self::answered_order_client_id_status`]
    /// says which statuses): said to the JSON log and to the recent-events ring, exactly as the
    /// account refusals above, and NOTHING else. No event is published and no registry entry is
    /// written: an `OrderRejected` or `OrderDenied` under this order client id would be applied to the HELD order
    /// (the id is its key), and the order this command asked for does not exist.
    ///
    /// The words are the door's (`crates/vike-tradehub/src/server/refusal.rs`'s `order_client_id_reuse_refusal`),
    /// which this core cannot name (the edge sits above it); the door speaks first from the published
    /// snapshot and this speaks for the window that snapshot leaves, or for a caller the door does not
    /// sit in front of.
    /// Deterministic: it reads the replayed registry, so a replay of the journaled `Command` refuses the
    /// same command the live run did.
    ///
    /// `#[cold]` + `#[inline(never)]`: reached from `lower_submit` only on a refusal, and its
    /// `format!`/`warn!` must not grow the function the submit hop measures. The id's text is rendered from its `key`
    /// here, for the words alone.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse_held_order_client_id(
        &mut self,
        key: OrderIdKey,
        status: vike_model::OrderStatus,
    ) {
        let terminal = status.is_terminal();
        let (order, status) = (self.name_of_key(key), status.as_str());
        let refusal = if terminal {
            vike_model::RefusalOrderClientId::UsedByEndedOrder { order, status }
        } else {
            vike_model::RefusalOrderClientId::UsedByLiveOrder { order, status }
        };
        tracing::warn!(target: "vike_core::core", status, "{refusal}");
        self.say_note(&refusal);
    }

    /// **Refuse an EXPLICIT order client id this node already holds or remembers, in words; `true` when it did.** The
    /// one question `lower_submit` (a single submit, a core-held stop BEFORE it is armed) and `lower_submit_batch`
    /// ask of a caller's own id, in this order:
    ///
    /// 1. the routed engine holds it ANSWERED or FINISHED ([`Self::answered_order_client_id_status`], decision 0207);
    /// 2. it was used by an order before this node's last restart, within 24 h (the late-retry memory,
    ///    `CoreCold::recent_order_client_ids`, decision 0270's D7: the registry is empty at boot, so without it a
    ///    retry of an ended order's id after a restart places a SECOND order);
    /// 3. a store the core holds orders in itself carries it, WHATEVER its state ([`Self::core_holds_key`]: a held
    ///    bracket exit or its contingency link, an order held for its release, a working emulated parent, an arm by
    ///    its arm id or its operator's id; decision 0207's amendment of 2026-11-26): none of them is an order the
    ///    venue may still be answering, so the in-flight exemption is not theirs. The words name the holder
    ///    (`refuse_order_id_in_use`, the one sentence `order_key_in_use`'s verbs say too).
    ///
    /// `releasing` (the held order's own release) asks only the first: the held order's id is in the
    /// memory when it was minted before a restart, and its release is the order, not a reuse. An
    /// unanswered order (`INITIALIZED`, `SUBMITTED`) passes: the in-flight retry. `#[inline]`: on the
    /// measured submit hop the whole cost is the registry probe, the empty memory's `contains` and one
    /// `is_empty` per core-held store. Every question is asked by the id's KEY (the request's), nothing parsed.
    #[inline]
    pub(crate) fn refuse_explicit_order_client_id(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        releasing: bool,
    ) -> bool {
        if let Some(status) = self.answered_order_client_id_status(engine_index, key) {
            self.refuse_held_order_client_id(key, status);
        } else if releasing {
            return false;
        } else if self.cold.recent_order_client_ids.contains_key(key) || self.core_holds_key(key) {
            self.refuse_order_id_in_use(engine_index, key);
        } else {
            return false;
        }
        true
    }

    /// **An explicit order client id the late-retry memory holds is refused** (decision 0270's D7), in the sentence
    /// every door says: a WARN and a ring line, nothing else (no event, no registry write: the order it
    /// names is not this process's). Deterministic: the memory is boot's and never written while the
    /// process runs.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse_recent_order_client_id(&mut self, order_client_id: &OrderClientId) {
        let refusal =
            vike_model::RefusalOrderClientId::UsedBeforeRestart { order: order_client_id.clone() };
        tracing::warn!(target: "vike_core::core", "{refusal}");
        self.say_note(&refusal);
    }
}
