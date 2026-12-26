//! `lower_order_list`: the [`OrderIntent::OrderList`] arm of `apply_intent_routed` (wave 4 of the
//! order kinds). A list (an OCO pair, an OTO chain, an OUO group, a ladder: `vike_model::OrderList`)
//! names ONE venue, ONE symbol and ONE account, so every leg lands on one engine by construction
//! (decision 0254: every leg of a group on one account). It is lowered as `lower_bracket` lowers a
//! bracket:
//!
//! 1. the spec's account resolves first, an ambiguous venue is refused, and a list whose links the
//!    contingency book could not resolve, or whose legs name only some of their order ids
//!    (`vike_model::build_order_list`'s words), is refused, all BEFORE an order client id is minted, so no sequence
//!    gap is left;
//! 2. one order client id per leg, minted, or the ones the legs name (a client's retry-safe list: an id this node
//!    already holds refuses the list WHOLE, nothing sent, in a single submit's words for a reused id),
//!    each leg journaled as a `MintedSubmit` (the write-ahead record carries the spec, and that frame
//!    raised the journal to `vike_journal`'s order-list format, so a build that cannot read it refuses
//!    the journal: ruling 1 of wave 4);
//! 3. the ATOMIC preflight (decision 0219): every leg is judged before any is sent, each by
//!    `vike_venues::preflight_order_at` and then the list whole by `vike_venues::order_list_refusal` (an
//!    exit the row cannot rest reduce-only, an OUO leg the venue cannot resize, a venue whose exits must
//!    cover a whole position). One refused leg refuses EVERY leg, each a terminal reject in words, and
//!    nothing is sent. A stated `paper` engine is not asked the list question, as `preflight_order_at`
//!    does not ask it the reduce-only kinds (decision 0201: its book holds and resizes the exits itself);
//! 4. what passes is placed as a bracket is (`place_linked_group`): every leg's links in the
//!    `ContingencyBook`, every leg with an unfilled parent HELD off the venue, the rest sent plain.
//!
//! Cold: one command, never the per-message fold. The fills it causes are driven by
//! `apply/contingency.rs` (an OUO leg's fill resizes its siblings through the modify of `apply/modify.rs`).
//!
//! **An order list's DOUBLE FILL is judged at the drain-loop boundary, never on the fold** (decision 0264, wave 4 of the order kinds).
//! A linked leg the fill drive sent a cancel to is watched in `CoreCold::contingency_races` (core-local, never snapped: a restart
//! reads the venue), and `run_loop.rs` calls `note_contingency_races` once per drained batch, beside `drive_modifies`, behind one
//! test of its bit of the core's `rare` word (`RARE_CONTINGENCY_RACES`) while none waits. Keep it there: a check per folded event would put a registry walk on the latency-gated path. The
//! rest of the list's life is cold too: `cold/order_list.rs`'s `lower_order_list` is one command, and `apply/contingency.rs` drives
//! the book per FILL, by that fill's own quantity (`ingest.rs`'s `ContingencyDrive`), an OUO leg's fill resizing its siblings through
//! `apply/modify.rs`. Suite: `runtime/tests/apply/order_list.rs`.
//! ⚠ **An OTO parent that ENDS after a partial fill arms its held children for the filled part** (decision 0264's OTO bullet,
//! amended 2026-12-21: the full size only on a full fill). Each
//! child goes at child size × min(filled, parent size) / parent size, so a bracket's exits cover exactly what filled; a parent that filled nothing
//! drops them as before (`crates/vike-core/src/runtime/apply/contingency.rs`'s `drive_contingency_on_terminal`, reading the
//! engine's filled quantity after the fold, summed over the leg's modify chain by `OrderRecord::replaces`: no new state). Every fold site reaches it through the one classifier
//! (`hot/ingest.rs`'s `contingency_terminal`, `Ended`). Suite: `runtime/tests/apply/bracket_contingency.rs`.

use super::*;
use vike_model::orders::client_id::{OrderClientIdLabels, OrderClientIdLegRole, OrderIdKey};
use vike_model::{OrderGroupKind, OrderGroupVerdict, RefusalOrderGroup};

impl<C: ExecutionClient> CoreThread<C> {
    /// Lower one order list (this module's doc). Returns every leg's order client id once they are minted, refused
    /// or placed, and nothing when it refused before the mint.
    ///
    /// How often: once per `OrderList` intent (a strategy's group, OCO or ladder, an operator's list), in a backtest
    /// and live.
    pub(in crate::runtime) fn lower_order_list(
        &mut self,
        spec: vike_model::OrderList,
        now: i64,
        route: EngineRoute,
    ) -> Vec<OrderClientId> {
        let route = match spec.account.as_ref() {
            None => route,
            Some(account) => {
                match self.route_for_payload_account(route, spec.venue.word(), account) {
                    Some(resolved) => resolved,
                    None => {
                        let (line, refusal) =
                            self.unheld_account_refusal("order list", spec.venue, account);
                        self.note_group_unminted(
                            &line,
                            OrderGroupKind::OrderList,
                            spec.venue,
                            refusal,
                        );
                        self.pump_client();
                        return Vec::new();
                    }
                }
            }
        };
        if let Some(candidates) = self.ambiguous_accounts(route, spec.venue) {
            let line = Self::ambiguous_refusal("order list", spec.venue, &candidates);
            let refusal = RefusalOrderGroup::AccountAmbiguous { accounts: candidates };
            self.note_group_unminted(&line, OrderGroupKind::OrderList, spec.venue, refusal);
            self.pump_client();
            return Vec::new();
        }
        // Validate before the mint: the list's own words for links the book could not resolve, or for
        // legs that name only some of their order ids.
        // the legs' keys the probe builds with: the keys the legs name (parsed once, where they came in), or none yet
        let named = spec.client_order_client_ids(self.hot.engine.registry.sessions());
        let probe: Vec<OrderIdKey> = match &named {
            Ok(Some(named)) => named.clone(),
            _ => vec![OrderIdKey::EMPTY; spec.legs.len()],
        };
        let routed = self.route_of_venue(route, spec.venue);
        let engine_index = routed.unwrap_or(0);
        let sessions = self.hot.engine.registry.sessions();
        if let Err(why) =
            named.clone().and_then(|_| vike_model::build_order_list(&spec, &probe, sessions))
        {
            let verdict = OrderGroupVerdict::RefusedWhole {
                refusal: RefusalOrderGroup::BrokenList { rule: why.to_string() },
            };
            let (venue, symbol) = (spec.venue, spec.symbol);
            let line = NoteCoreOrder::ListRefused { venue, symbol, refusal: why };
            self.note_group(&line, OrderGroupKind::OrderList, verdict, spec.venue, Vec::new());
            self.pump_client();
            return Vec::new();
        }
        // each leg's key (its request's, or its mint's: decision 0317), filed beside the leg's facts where it is numbered
        let mut keys: Vec<OrderIdKey> = probe;
        let order_client_ids: Vec<OrderClientId> = match named {
            // A list that names its legs' ids is a client's retry-safe list: one id this node already
            // holds refuses it WHOLE, nothing sent, as a single submit's reused id is refused.
            Ok(Some(named)) => {
                // asked by the keys the legs name; their texts rendered for the list's words and its reply
                if let Some(&reused) =
                    named.iter().find(|&&key| self.order_key_in_use(engine_index, key))
                {
                    let legs = named.iter().map(|&key| self.name_of_key(key)).collect();
                    self.refuse_order_list_order_client_id(engine_index, &spec, reused, legs);
                    self.pump_client();
                    return Vec::new();
                }
                named.into_iter().map(|key| self.name_of_key(key)).collect()
            }
            // ONE stem for the list on the routed engine's plan (decision 0270), each leg the stem plus its
            // intent and its `OrderClientIdLegRole`; a list with more than 35 legs of one role takes one plain id per leg.
            // A v1 session mints each leg whole, in leg order, as before.
            _ => match OrderClientIdLegRole::of(&spec.legs) {
                Some(roles) => {
                    let (stem, row) = self.mint_stem(route, engine_index);
                    let legs: Vec<(OrderClientId, OrderIdKey)> = spec
                        .legs
                        .iter()
                        .zip(roles)
                        .map(|(leg, role)| {
                            let intent = self.order_client_id_intent(
                                engine_index,
                                leg.side,
                                leg.reduce_only,
                                &spec.symbol,
                            );
                            self.mint_leg(engine_index, &stem, (intent, role), row)
                        })
                        .collect();
                    keys = legs.iter().map(|(_, key)| *key).collect();
                    legs.into_iter().map(|(id, _)| id).collect()
                }
                None => {
                    let (src, strat) = self.order_client_id_who(route);
                    let legs: Vec<(OrderClientId, OrderIdKey)> = spec
                        .legs
                        .iter()
                        .map(|leg| {
                            let intent = self.order_client_id_intent(
                                engine_index,
                                leg.side,
                                leg.reduce_only,
                                &spec.symbol,
                            );
                            let labels = OrderClientIdLabels::new(src, strat, intent);
                            self.mint_plain(engine_index, (src, strat), labels)
                        })
                        .collect();
                    keys = legs.iter().map(|(_, key)| *key).collect();
                    legs.into_iter().map(|(id, _)| id).collect()
                }
            },
        };
        // `lower_bracket`'s rule: a held leg is released long after the caller that knew the account.
        // Each leg numbered as the single-submit arm numbers it (`number_lowered`), its row included; a leg the
        // sender named passed `order_key_in_use` above, so no registry holds it either.
        let group: Vec<(OrderIdKey, OrderCoreId)> = order_client_ids
            .iter()
            .zip(&keys)
            .map(|(c, &key)| (key, self.number_keyed(c, key, engine_index)))
            .collect();
        // the legs' ids as the list returns and says them: rendered once from their keys where their mint drew no text
        // (a live core's)
        let order_client_ids: Vec<OrderClientId> =
            order_client_ids.into_iter().zip(&keys).map(|(c, &key)| self.named(c, key)).collect();
        let mut orders =
            vike_model::build_order_list(&spec, &keys, self.hot.engine.registry.sessions())
                .expect("the probe above built this list");
        for o in orders.iter_mut() {
            o.timestamp = now;
        }
        let rk = self.journal_route_key(engine_index, spec.venue);
        if let Some(journal) = self.cold.journal.get_mut() {
            for o in &orders {
                journal.append_minted_submit(now, o, rk).expect("journal append");
                self.cold.journaled_since_snap += 1;
            }
        }
        self.engine_mut(engine_index).now_ms = now;
        if self.is_retired(engine_index) {
            for o in &orders {
                self.refuse_for_stopped_account(engine_index, o, now);
            }
            self.pump_client();
            return order_client_ids;
        }
        let tier = self.engine(engine_index).stated_tier();
        let refusal = {
            let capabilities_venue = self.capabilities_venue(routed, spec.venue);
            let leg = orders.iter().enumerate().find_map(|(i, o)| {
                capabilities_venue.preflight(o, tier).err().map(|d| {
                    let (reason, error) = (d.to_string(), d.checked_error());
                    (Some(i), reason, error, ListRefusal::Leg(d))
                })
            });
            leg.or_else(|| {
                if tier == Some(vike_model::AccountTier::Paper) {
                    return None;
                }
                capabilities_venue.order_list_refusal(&orders).map(|r| {
                    let reason = r.to_string();
                    let error = crate::runtime::refusals::RefusalCoreOrder::ListCannotHold {
                        reason: reason.clone(),
                    }
                    .checked_error();
                    (None, reason, error, ListRefusal::Venue(r))
                })
            })
            .map(|(i, r, error, why)| (i, r, error, why, capabilities_venue.venue()))
        };
        if let Some((culprit, reason, culprit_error, why, venue)) = refusal {
            // the culprit leg by its place in the list, else the venue's refusal of the list whole
            let refusal = match culprit {
                Some(leg) => RefusalOrderGroup::LegRefused {
                    leg: u32::try_from(leg).unwrap_or(u32::MAX),
                    reason: reason.clone(),
                },
                None => RefusalOrderGroup::ListRefused { reason: reason.clone() },
            };
            // A leg its own preflight refused carries the reason and its siblings name it; a list the
            // venue refuses whole carries the list's words on every leg.
            let sibling = culprit.map(|ci| {
                let sibling = crate::runtime::refusals::RefusalCoreOrder::ListSibling {
                    culprit: self.name_of_key(orders[ci].order_client_id),
                    leg: ci,
                    venue,
                };
                (sibling.to_string(), sibling.checked_error())
            });
            for (i, o) in orders.iter().enumerate() {
                let refused = match &sibling {
                    Some((s, error)) if culprit != Some(i) => (s.as_str(), *error),
                    _ => (reason.as_str(), culprit_error),
                };
                self.synthesize_capability_reject(engine_index, o, refused, now);
            }
            let (legs, symbol) = (orders.len(), spec.symbol);
            let line = match why {
                ListRefusal::Leg(refusal) => {
                    NoteCoreOrder::ListLegRefusedWhole { legs, venue, symbol, refusal }
                }
                ListRefusal::Venue(refusal) => {
                    NoteCoreOrder::ListVenueCannotHold { legs, venue, symbol, refusal }
                }
            };
            self.note_group(
                &line,
                OrderGroupKind::OrderList,
                OrderGroupVerdict::RefusedWhole { refusal },
                spec.venue,
                order_client_ids.clone(),
            );
            self.pump_client();
            return order_client_ids;
        }
        self.place_linked_group(
            engine_index,
            routed,
            orders,
            &group,
            OrderGroupKind::OrderList,
            now,
        );
        order_client_ids
    }

    /// Does this node already hold an order under the id keyed `key`: in engine `engine_index`'s registry (whatever its
    /// status: a list's retry finds its first entry still unanswered), or in a store the core holds orders in itself
    /// ([`Self::core_holds_key`]: held until its parent fills, in the contingency book, held for its release, a
    /// working emulated parent, an arm)? Or does it REMEMBER one from before its last restart (the late-retry memory,
    /// decision 0270's D7)? `lower_order_list` asks it of a list's named legs, `lower_combo` of a combo's given id,
    /// `lower_bracket` of a sender's stem's legs, and `apply/modify.rs` of a replacement's `R<n>`: every store asked by
    /// the id's KEY (the one its door keyed, or its mint built), no text.
    ///
    /// How often: once per named leg of a list, per combo's given id, per leg of a sender's bracket stem and per
    /// modify's replacement id; never for a minted order.
    pub(crate) fn order_key_in_use(&self, engine_index: usize, key: OrderIdKey) -> bool {
        self.engine(engine_index).registry.holds(&key)
            || self.cold.recent_order_client_ids.contains_key(key)
            || self.core_holds_key(key)
    }

    /// Refuse the list `spec` WHOLE because its leg's id keyed `key` is in use: that id in a single submit's words for
    /// it ([`Self::refuse_order_id_in_use`]), and the list's line, naming its `legs`.
    ///
    /// How often: once per list whose named leg's id is in use; never for a minted list.
    #[cold]
    #[inline(never)]
    fn refuse_order_list_order_client_id(
        &mut self,
        engine_index: usize,
        spec: &vike_model::OrderList,
        key: OrderIdKey,
        legs: Vec<OrderClientId>,
    ) {
        self.refuse_order_id_in_use(engine_index, key);
        let order_client_id = self.name_of_key(key);
        let line = NoteCoreOrder::ListOrderIdInUse {
            legs: spec.legs.len(),
            venue: spec.venue,
            symbol: spec.symbol,
            order: order_client_id.clone(),
        };
        self.note_group(
            &line,
            OrderGroupKind::OrderList,
            OrderGroupVerdict::RefusedWhole {
                refusal: RefusalOrderGroup::OrderIdInUse {
                    order_client_id: order_client_id.clone(),
                },
            },
            spec.venue,
            legs,
        );
    }

    /// **The ONE sentence for an id in use, naming who holds it** (decision 0207's amendment of 2026-11-26), for a
    /// single submit, a batch leg and every leg of a group: engine `engine_index`'s order in its status
    /// (`refuse_held_order_client_id`), an order held for its release (`refuse_held_release_order_client_id`), a leg held
    /// until its parent fills, a working emulated order, an arm the node holds itself (by its arm id or the operator's
    /// id beside it), an operator's id whose stop fired or ended (spent for the node's life), an id of this node's
    /// arm-id form, or the late-retry memory (`refuse_recent_order_client_id`). A WARN and a ring line, nothing
    /// else; a group's own line is its caller's. Reached only on a refusal. Every store is asked by the id's `key`; its
    /// text is rendered once, for the words.
    ///
    /// How often: once per order or group refused for an id in use; never for an order that is placed.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse_order_id_in_use(&mut self, engine_index: usize, key: OrderIdKey) {
        if let Some(status) = self.engine(engine_index).registry.status_of(&key) {
            return self.refuse_held_order_client_id(key, status);
        }
        let order_client_id = &self.name_of_key(key);
        if self.held_release_of_key(key).is_some() {
            return self.refuse_held_release_order_client_id(order_client_id);
        }
        let arm = self.cold.emulated.arm_named_by(key).unwrap_or(key);
        let order = order_client_id.clone();
        let refusal = if self.keys_a_leg(key) {
            vike_model::RefusalOrderClientId::HeldByLeg { order }
        } else if self.emulated_parent_of_key(key).is_some() {
            vike_model::RefusalOrderClientId::HeldByEmulated { order }
        } else if let Some(route) = self.cold.emulated.cond_engine.get(arm) {
            if route.reduce_only {
                vike_model::RefusalOrderClientId::HeldByStop { order }
            } else {
                vike_model::RefusalOrderClientId::HeldByConditional { order }
            }
        } else if self.cold.emulated.spent_order_client_ids.contains_key(key) {
            vike_model::RefusalOrderClientId::HeldBySpentStop { order }
        } else if self.is_core_arm_key(key) {
            vike_model::RefusalOrderClientId::HeldByArmIdForm { order }
        } else {
            return self.refuse_recent_order_client_id(order_client_id);
        };
        tracing::warn!(target: "vike_core::core", "{refusal}");
        self.say_note(&refusal);
    }
}

/// Why an order list is refused whole at its atomic preflight: a leg its venue's row refuses, or the list its venue
/// cannot hold (`lower_order_list`'s step 3).
enum ListRefusal {
    /// The culprit leg's preflight refusal.
    Leg(vike_venues::PreflightDeny),
    /// The venue's refusal of the list whole.
    Venue(vike_venues::refusals::RefusalVenuesOrder),
}
