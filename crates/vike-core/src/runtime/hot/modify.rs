//! HOT: the steps a cancel or a modify by text takes on the backtest path: where the order a cancel names lies
//! (`order_location`), the live order a verb acts on (`order_to_act_on`, `modify_head`), whether the core holds a
//! key itself (`core_holds_key`), the drain's test of a modify that names no order, the venue table's mode and the
//! modify of a live order (`modify_resting`). A history core's plain order goes by its number
//! (`crates/vike-core/src/runtime/hot/numbered.rs`). The role's contract and its types:
//! `crates/vike-core/src/runtime/apply/modify.rs`; its rare code: `crates/vike-core/src/runtime/cold/modify.rs`.

use super::*;
use crate::runtime::apply::modify::OrderLocation;
use crate::runtime::refusals::RefusalCoreOrder;
use vike_venues::venue_modify_mode::{ModifyKind, ModifyMode};

impl<C: ExecutionClient> CoreThread<C> {
    /// **Where the order a cancel names lies, found ONCE**: a store of the core's own ([`Self::order_location_core`],
    /// asked only while one of the four holds anything: ONE test of the rare word), else the live order to act on
    /// ([`OrderLocation::Live`]) or the one reason there is none ([`Self::order_not_live`], out of line). The cancel's
    /// single and batch arms act on it (`hot/routed.rs`), and an operator's cancel or modify it reaches nothing for is
    /// refused in its words (`crates/vike-core/src/runtime/refusals/unheld.rs`'s `report_unheld_cancel`), never dropped
    /// in silence. A modify keeps its own chain of the core's stores (the `Modify` arm: a rebalance's refusal sits between
    /// two of them) and asks only the venue half's first step ([`Self::order_to_act_on`]). A live order on a core of one
    /// engine that holds nothing is one test of the word and one registry read. Out of line: one call per cancel, kept
    /// out of `apply_intent_routed`, which every order crosses.
    ///
    /// How often: once per cancel lowered by text (the single and the batch arm of `apply_intent_routed`) and per
    /// operator's cancel or modify the apply refuses (`refusals/unheld.rs`), in a backtest and live; a strategy's
    /// cancel its number takes never asks it.
    #[inline(never)]
    pub(crate) fn order_location(&self, key: OrderIdKey) -> OrderLocation {
        if self.rare
            & (RARE_HELD_ORDERS | RARE_HELD_RELEASES | RARE_EMULATED_ARMS | RARE_EMULATED_WORKING)
            != 0
            && let Some(core) = self.order_location_core(key)
        {
            return core;
        }
        match self.live_order_named(key) {
            (engine, Some(order)) => OrderLocation::Live { engine, order },
            (engine, None) => self.order_not_live(engine, key),
        }
    }

    /// [`Self::order_location`]'s venue half, its first step, all a modify needs: the engine and the order a verb naming
    /// `key` acts on, the live one, else `key` itself (which the engine's verb answers by sending nothing).
    ///
    /// How often: once per modify by text of a live order (`modify_resting`), per strategy modify the drain judges by
    /// text (`modify_names_no_order`) and per question of the apply or a restore about a key, in a backtest and live;
    /// never for a modify by number.
    #[inline]
    pub(crate) fn order_to_act_on(&self, key: OrderIdKey) -> (usize, OrderIdKey) {
        let (engine, live) = self.live_order_named(key);
        (engine, live.unwrap_or(key))
    }

    /// The engine of the order keyed `key` and the live order it names: itself, or its chain's live member
    /// ([`Self::modify_head`]).
    ///
    /// How often: once per [`Self::order_location`] and per [`Self::order_to_act_on`].
    #[inline]
    fn live_order_named(&self, key: OrderIdKey) -> (usize, Option<OrderIdKey>) {
        let live =
            |e: &vike_execution::Engine<C>| e.registry.status_of(&key).is_some_and(|s| s.is_live());
        // a core of one engine: no engine to find, the live order or its chain's
        if self.hot.extra_engines.is_empty() {
            return (0, if live(&self.hot.engine) { Some(key) } else { self.modify_head(0, key) });
        }
        let engine = self.engine_of_chain_member(key);
        if live(self.engine(engine)) {
            return (engine, Some(key));
        }
        (engine, self.modify_head(engine, key))
    }

    /// The live member of the chain `key` belongs to on engine `engine_index` when it is NOT `key` itself, else `None`
    /// ([`Self::order_location`]'s walk).
    ///
    /// An operator names the order by the order client id they were given. After a cancel-then-new modify that
    /// order client id is a terminal order and its replacement carries a new one, linked by
    /// `OrderRecord::replaces`; a command naming ANY member of the chain therefore reaches the live
    /// one. The registry scan runs only when `key` itself is not live, which for an
    /// order that was never replaced is the "unknown or finished" answer.
    ///
    /// A member the registry does not hold, or holds with no lineage, is found across a restart
    /// (`vike_execution::OrderChainMembers`): a core rebuilt from a journal `Snapshot` holds an open chain's root but not
    /// a member that filled nothing (`vike_execution::Engine::journal_snapshot`), and a booted one holds only what its
    /// venue's first pass adopted, with no `replaces`. A generation's root is its key's first generation; a fresh mint's
    /// (a replacement past its shape's cap, a member of a v1 chain) is the row the `Snapshot` carried of it (journal
    /// format 49). So a command naming any member reaches the live one as the live core's does, and its engine is found
    /// the same way ([`Self::engine_of_chain_member`]). A flatten's take asks it too: a moved old order whose chain holds
    /// a live member is not lost (`cold/closes.rs`'s `put_back`).
    ///
    /// How often: once per key [`Self::live_order_named`] asks that names no live order itself (a verb by text on a
    /// replaced or ended order), and per order a flatten puts back.
    pub(crate) fn modify_head(&self, engine_index: usize, key: OrderIdKey) -> Option<OrderIdKey> {
        let engine = self.engine(engine_index);
        let chains = engine.chains();
        let root = match engine.registry.get(&key) {
            // live: it is the head
            Some(mo) if mo.status.is_live() => return None,
            Some(mo) => match mo.replaces {
                Some(root) => root,
                // finished and never part of a chain: there is nothing to follow
                None if chains.is_empty() && key.first_generation() == key => return None,
                None => chains.root_of(&engine.registry, key),
            },
            None => chains.root_of(&engine.registry, key),
        };
        chains.live_member(&engine.registry, root)
    }

    /// **The engine of the chain member keyed `key`**, which [`Self::modify_head`] is asked on:
    /// [`Self::engine_of_order_key`], else engine 0, but on a core of several engines a member NO registry holds (one a
    /// journal `Snapshot` left out, or a boot restored none of) is asked by its chain ([`Self::engine_of_chain_root`]).
    ///
    /// How often: once per [`Self::live_order_named`] on a core of several engines.
    fn engine_of_chain_member(&self, key: OrderIdKey) -> usize {
        match self.engine_of_order_key(key) {
            Some(i) => i,
            None if self.hot.extra_engines.is_empty() => 0,
            None => self.engine_of_chain_root(key),
        }
    }

    /// **Whether the core holds the order keyed `key` itself**, in a store no engine registry is: a bracket exit or
    /// OTO child held until its parent fills (`held_orders`) or a leg of the `contingency` book, an order held for its
    /// release, a working emulated parent, an arm (`cond_engine`), an operator's id a core-held stop was armed under
    /// (`OrderEmulationBook::spent_order_client_ids`: spent for the node's life, whether its stop rests or not), or a
    /// key of the row this core mints its arms in ([`Self::is_core_arm_key`]). The ONE answer for every verb that
    /// brings an id of its own (decision 0207's amendment of 2026-11-26): `refuse_explicit_order_client_id` and
    /// `order_key_in_use` ask it, and so does a modify. `restored_orders` is not a store here: it is the ownership
    /// file's, which a replay core never reads, so a refusal by it alone would refold as an accepted order.
    ///
    /// `#[inline]`, and only the stores' bits of `rare` and the key's row are read here; the lookups sit in the
    /// `#[cold]` [`Self::core_holds_keyed`]. On the measured submit hop (one explicit id, nothing held) the cost is one
    /// masked test, its predictable branch and one compare of the key's bits.
    ///
    /// How often: once per strategy modify the drain judges by text, per explicit id a door checks and per operator's
    /// cancel or modify the apply refuses, in a backtest and live: one test of `rare` while the core holds nothing.
    #[inline]
    pub(crate) fn core_holds_key(&self, key: OrderIdKey) -> bool {
        (self.core_holds_any() && self.core_holds_keyed(key)) || self.is_core_arm_key(key)
    }

    /// Whether ANY store [`Self::core_holds_key`] asks holds something: one test of their bits of `rare` (the held
    /// orders and releases, the contingency book, the emulated book's arm side and working parents), nothing hashed.
    ///
    /// How often: once per [`Self::core_holds_key`]: one test of `rare`.
    #[inline]
    fn core_holds_any(&self) -> bool {
        self.rare
            & (RARE_HELD_ORDERS
                | RARE_HELD_RELEASES
                | RARE_CONTINGENCY
                | RARE_EMULATED_ARMS
                | RARE_EMULATED_WORKING)
            != 0
    }

    /// **Whether `key` has the form of an arm id this core mints**, `{session}a{n}`
    /// (`crates/vike-core/src/runtime/cold/journal_records.rs`'s `mint_arm_id`), minted already or not: the core's own id space,
    /// never an explicit order's. Whether it sits in this core's arm row ([`Self::arm_row`]): a session row is its
    /// prefix and its form, so the row's number answers what the text's prefix did, with no text. A pure function of
    /// the key and the session, so a replay core answers what the live one did although it re-arms nothing the sweep
    /// re-armed (a re-arm's id is in no record a replay re-applies). (A text of the arm form with a non-canonical
    /// number, `…a007`, parses to a foreign key and is no arm key: no arm is minted so.)
    ///
    /// How often: once per [`Self::core_holds_key`] and per order list's named leg: the session row asked only of a key
    /// of the core's own space.
    #[inline]
    pub(crate) fn is_core_arm_key(&self, key: OrderIdKey) -> bool {
        key.is_ours() && self.arm_row().is_some_and(|row| key.session() == row)
    }

    /// **Whether a strategy's modify of the order keyed `key` names NO order**: the core holds none under it itself
    /// ([`Self::core_holds_key`]), no restore owes it (`restored_orders`, the ownership file's entries, asked by the
    /// key: a restored order the first reconcile pass has not judged yet still exists), and no engine registry holds
    /// the head of its chain. The drain answers such a modify `ModifyDenied` (`cold/broker_drain.rs`'s
    /// `deny_modify_of_no_order`).
    ///
    /// How often: once per strategy modify the drain lowers by text (one its number does not take), in a backtest and
    /// live.
    pub(crate) fn modify_names_no_order(&self, key: OrderIdKey) -> bool {
        if self.core_holds_key(key)
            || (self.rare & RARE_RESTORED_ORDERS != 0 && self.restored_holds_key(key))
        {
            return false;
        }
        let (engine_index, head) = self.order_to_act_on(key);
        !self.engine(engine_index).registry.contains_key(&head)
    }

    /// The venue table's mode for a modify of `head`, which engine `engine_index`'s registry holds (`None` when it holds
    /// none): its trigger's when the modify `moves_trigger`, with whether it moves the trigger of a trigger kind. What
    /// [`Self::modify_resting`] acts on, and what says whether the apply answers a modify of an ended order
    /// (`refusals/unheld.rs`'s `report_unheld_modify`).
    ///
    /// How often: once per modify by text of a live order (`modify_resting`) and per operator's modify of an ended
    /// order the apply judges.
    pub(crate) fn modify_mode_at(
        &self,
        engine_index: usize,
        head: OrderIdKey,
        moves_trigger: bool,
    ) -> (Option<ModifyMode>, bool) {
        let engine = self.engine(engine_index);
        engine.registry.get(&head).map_or((None, false), |mo| {
            if moves_trigger {
                let kind = ModifyKind::of(&mo.request.order_type);
                (
                    engine.trigger_modify_mode_of(&mo.request),
                    kind.is_some_and(|k| k != ModifyKind::Limit),
                )
            } else {
                (engine.modify_mode_of(&mo.request), false)
            }
        })
    }

    /// The `Modify` arm's LIVE-order half (a held bracket exit is edited in place by the caller before
    /// this is reached). Takes the mode from the venue table through the engine and acts on it:
    /// cancel-then-new starts a modify, every other answer is the engine's native path unchanged.
    /// `new_trigger_price` rides both: the replacement is placed at it, and a native modify sends it
    /// (`Engine::modify_order_with_trigger`, whose client refuses in words a trigger it
    /// cannot move).
    ///
    /// How often: once per modify by text of a live order (the `Modify` arm of `apply_intent_routed`, an OUO leg's
    /// resize), in a backtest and live; never for a modify by number.
    pub(in crate::runtime) fn modify_resting(
        &mut self,
        key: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
        now: i64,
    ) {
        let (engine_index, head) = self.order_to_act_on(key);
        // An operator's CORE-HELD stop is named by its arm id (or the explicit id it was armed under) and has no
        // order in the registry: the engine would take the modify for an unknown order client id and say nothing.
        // Say what to do instead.
        if self.rare & RARE_EMULATED_ARMS != 0 && self.core_held_arm_named(key).is_some() {
            let id = self.key_shown(key).to_string();
            self.refuse_modify(
                engine_index,
                key,
                RefusalCoreOrder::ModifyCoreHeldStop { id },
                now,
                None,
            );
            return;
        }
        // An order of a STOPPED account is not changed (decision 0169; decision 0305's verb table, `amend`: refused):
        // its client stays attached only for the stop's cancels, so a native modify would reach the venue on an
        // account nobody runs, and a cancel-then-new would cancel the order for a replacement the submit tail refuses.
        // Per modify, never per message: one `contains` on an empty list on every core that never stopped an account.
        if self.is_retired(engine_index) && self.engine(engine_index).registry.holds(&head) {
            self.refuse_modify_on_stopped_account(engine_index, head, now);
            return;
        }
        self.engine_mut(engine_index).now_ms = now;
        let (mode, moves_trigger_of_kind) =
            self.modify_mode_at(engine_index, head, new_trigger_price.is_some());
        // A trigger move the venue table refuses (decision 0244 item 8: an adapter that modifies the kind
        // in place but whose trigger move is unproven) is refused HERE: the engine's native path would
        // hand it to a client that may send it. A limit's trigger falls through to the engine's words.
        if moves_trigger_of_kind && mode == Some(ModifyMode::Refused) {
            let venue = self.engine(engine_index).venue;
            let refusal =
                vike_execution::execution_engine::RefusalExecutionOrder::TriggerModifyUnsupported {
                    venue,
                };
            self.refuse_modify_as(
                engine_index,
                head,
                (refusal.to_string(), refusal.checked_error()),
                now,
                None,
            );
            return;
        }
        if mode == Some(ModifyMode::CancelThenNew) {
            self.begin_replace(engine_index, head, new_qty, new_price, new_trigger_price, now);
            return;
        }
        let mut outbox = EventBusOutbox::default();
        // a strategy's gate denial is said through its mount's log (`denial_streaks.rs`)
        self.judged_modify(engine_index, head, now, |engine| {
            engine.modify_order_with_trigger(
                head,
                new_qty,
                new_price,
                new_trigger_price,
                now,
                &mut outbox,
            );
        });
        // A RiskGate veto publishes a NON-TERMINAL `OrderModifyRejected` (the order keeps its terms), so
        // this drives the same outbox path every other intent does — the rejection reaches the event
        // stream, the recent-events ring and, through the engine fold's capture of the registry order
        // (`vike_model::OrderEvent::from_event`), the mount that placed it: `ModifyDenied` for the gate's
        // typed refusal, `ModifyRejected` for every other (decision 0305).
        self.publish_and_drive_outbox(engine_index, outbox, now, &[]);
    }

    /// Whether a withdrawal has a modify to take ([`Self::withdraw_taken`]): one in flight, or one waiting for its
    /// mount or account. Each withdrawing verb's one read: ONE test of the rare word, the two tables' bits.
    ///
    /// How often: once per cancel by text, mass cancel, flatten's take, reconcile pass and restore's gone order: one
    /// test of `rare`.
    #[inline]
    pub(crate) fn modifies_open(&self) -> bool {
        self.rare & (RARE_MODIFIES | RARE_PENDING_MODIFIES) != 0
    }
}
