//! The operator's UN-LATCH of one mount's budget (`Command::UnlatchMount`, `vike-trader trade strategy reset-budget`,
//! decision 0239).
//!
//! A mount whose `MountBudget` is breached is latched liquidate-only for good ([`CoreThread::latch_mount`]):
//! its own orders cancelled, its new intents discarded, its flatten offered again at every sweep while it holds
//! a position. Nothing but a restart's re-judgement of an unlatched ledger or an unmount and a mount of the same
//! id cleared it, and a restart put it back (`JournalSnapshotMountAttribution::latched`). This is the operator's way out, and it is
//! deliberately narrow:
//!
//! * **Refused, nothing changed** ([`RefusalCoreUnlatch`]): a mount the node does not run, one that is not latched, one whose
//!   account is stopped, one that still holds a position (the refusal says whether its flatten was offered
//!   again just now, or why not, and that a cancel-only budget is closed by hand) and one that still has a live
//!   order or an armed conditional. The operator unlatches a mount he has seen flat.
//! * **Accepted**: the latch flag is cleared and the loss budget is RE-ARMED from the mount's CURRENT net
//!   realized PnL ([`CoreCold::mount_loss_base`]; the mount is flat, so it has no unrealized). Without a new
//!   base the sweep would judge the cumulative loss that latched the mount and latch it again at the next
//!   interval. The new base is said in the note (`NoteCoreRisk::MountUnlatched`), never a silent reset; `max_notional` judges the open exposure
//!   and has no history, so it is unchanged.
//! * The account's trading state, every other mount and every venue are untouched. Nothing is written at a
//!   venue.
//!
//! Cold: one command, never the fold. Not journaled as a `Command` (`Command::UnlatchMount`'s doc has the argument);
//! it is durable through the `Snapshot` written at the end, which carries `latched` and `loss_base`.
//!
//! **`crates/vike-core/src/runtime/watchdog/mount_unlatch.rs`'s `unlatch_mount` is the operator's way out of a mount's budget latch**
//! (`Command::UnlatchMount`, `vike-trader trade strategy reset-budget`; the record is `docs/decisions/0239-an-operator-clears-one-mounts-budget-latch-when-it-is-flat-and-quiet-and-its-loss-budget-then-counts-from-where-the-mount-stands.md`).
//! Cold, one command; its module doc says what it refuses (a typed note `NoteCoreRisk::MountUnlatchRefused`, which `recent` shows
//! as `MOUNT UNLATCH REFUSED: ...`, and a WARN, changing nothing) and
//! what it accepts: a flat quiet mount, `mount_latched` off and `mount_loss_base` set to the mount's net realized PnL, which
//! `sweep_mount_budgets_in` subtracts so the mount is not judged on the history that latched it. ⚠ **Clearing the flag alone is not an
//! un-latch**: the next interval latches the mount again on the cumulative loss (`mount_unlatch.rs`'s tests carry that control). ⚠ **It is NOT journaled as a `Command`** (it is on `dispatch`'s `journaled`
//! NOT list, a new variant being unreadable by an older build and the replay core mount-less) **and it writes a `Snapshot` at once**: the per-mount rows carry
//! `latched` and the additive `vike_journal::JournalSnapshotMountAttribution::loss_base` (absent while zero), `assemble_core` restores both for a mount with an ACTIVE budget, and a
//! tier-refused engine's mounts and an unmount reset the base. A runtime mount grows `mount_loss_base` with the other parallel vectors.
//! Tests: `runtime/tests/safe_state/mount_unlatch.rs`.

use super::risk::Reoffer;
use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// The [`Command::UnlatchMount`] arm's body: see the module doc. Every refusal is a recent-events note and a
    /// WARN, never a panic.
    pub(crate) fn unlatch_mount(&mut self, mount_id: &str) {
        let now = self.hot.engine.now_ms;
        if mount_id.trim().is_empty() {
            self.refuse_unlatch(RefusalCoreUnlatch::EmptyId);
            return;
        }
        // The identity law `unmount_strategy_runtime` applies: ids are STORED sanitized, so the requested id is
        // sanitized the same way (`maker-a` finds the mount keyed `maker_a`).
        let want = vike_model::mount_id_with(Some(mount_id), "", "", "");
        let Some(i) = self.hot.mount_ids.live_slot_of(&want, &self.hot.mounts) else {
            let live: Vec<&str> = (0..self.hot.mounts.len())
                .filter(|&i| self.hot.mounts[i].is_some())
                .map(|i| self.hot.mount_ids.slot_name(i))
                .collect();
            let why = if live.is_empty() {
                RefusalCoreUnlatch::NoMountNone { mount_id: want }
            } else {
                RefusalCoreUnlatch::NoMount { mount_id: want, live: vike_errors::List::texts(live) }
            };
            self.refuse_unlatch(why);
            return;
        };
        let vike_model::InstrumentKey { venue, symbol } = self.cold.mount_vs[i];
        // the live mount's own id from here on: the name `want` found
        let mount = self.hot.mount_ids.slot(i);
        if !self.hot.mount_latched[i] {
            self.refuse_unlatch(RefusalCoreUnlatch::NotLatched { mount_id: mount, venue, symbol });
            return;
        }
        if self.is_retired(self.mount_engine(i)) {
            self.refuse_unlatch(RefusalCoreUnlatch::AccountStopped {
                mount_id: mount,
                venue,
                symbol,
            });
            return;
        }
        // (1) A POSITION, on any row of its ledger. The operator unlatches a mount he has seen flat; the refusal
        // says what is closing it.
        let open = self.mount_open_rows(i);
        if !open.is_empty() {
            let flatten = self.cold.mount_budget[i]
                .is_some_and(|b| b.loss_action == vike_model::MountLossAction::Flatten);
            let tail = if flatten {
                match self.reoffer_mount_flatten(i, now) {
                    Reoffer::Sent(qty) => RefusalCoreUnlatch::FlattenSent { qty },
                    Reoffer::InFlight => RefusalCoreUnlatch::FlattenInFlight,
                    Reoffer::Waits => RefusalCoreUnlatch::FlattenWaits,
                    Reoffer::Flat => RefusalCoreUnlatch::ReadsFlat,
                }
            } else {
                RefusalCoreUnlatch::CancelOnly
            };
            // A row of another instrument says which; the mount's own row reads as it always did.
            let held = NoteCoreItem::list(
                open.iter()
                    .map(|&(at, account, size)| match account {
                        Some(account) => NoteCoreItem::HeldOfAccount {
                            size,
                            venue: at.venue,
                            account,
                            symbol: at.symbol,
                        },
                        None if (at.venue, at.symbol) == (venue, symbol) => {
                            NoteCoreItem::Held { size }
                        }
                        None => NoteCoreItem::HeldOf { size, venue: at.venue, symbol: at.symbol },
                    })
                    .collect(),
            );
            self.refuse_unlatch(RefusalCoreUnlatch::HoldsPosition {
                mount_id: mount,
                venue,
                symbol,
                held,
                tail: Box::new(tail),
            });
            return;
        }
        // (2) A LIVE ORDER or an ARMED CONDITIONAL of the mount's own. The latch cancelled its resting orders
        // once and a cancel a venue held back is not offered again, so one can still be out.
        let (live, first) = self.live_orders_of_mount(i);
        let arms = self.cold.emulated.cond_engine.values().filter(|a| a.mount == Some(i)).count();
        if live > 0 || arms > 0 {
            self.refuse_unlatch(match first {
                Some(first) => RefusalCoreUnlatch::LiveOrdersNamed {
                    mount_id: mount,
                    venue,
                    symbol,
                    live,
                    first,
                    arms,
                },
                None => {
                    RefusalCoreUnlatch::LiveOrders { mount_id: mount, venue, symbol, live, arms }
                }
            });
            return;
        }
        // (3) CLEAR the latch and RE-ARM the loss budget from where the mount stands. The mount is flat, so
        // its PnL is its realized one: the base the sweep counts its loss from.
        let realized_net = self.hot.mount_attribution[i].realized_net();
        let base = if realized_net.is_finite() { realized_net } else { 0.0 };
        let was_loss = -(realized_net - self.cold.mount_loss_base[i]);
        self.cold.mount_loss_base[i] = base;
        self.hot.mount_latched[i] = false;
        self.cold.mount_reoffer_said.remove(&i);
        self.refresh_status();
        let budget = self.cold.mount_budget[i];
        let loss_arm = budget.and_then(|b| b.max_loss).filter(|ml| *ml > 0.0);
        let notional_arm = budget.and_then(|b| b.max_notional).filter(|mn| *mn > 0.0);
        tracing::warn!(
            target: "vike_core::risk_clock",
            mount = i,
            mount_id = %want,
            %venue,
            %symbol,
            loss_base = base,
            "OPERATOR UNLATCHED the mount budget: the mount trades again and its loss budget counts from the new base"
        );
        let mount_id = mount;
        self.say_risk(match (loss_arm, notional_arm) {
            (Some(max_loss), Some(max_notional)) => NoteCoreRisk::MountUnlatched {
                mount_id,
                venue,
                symbol,
                base,
                was_loss,
                max_loss,
                max_notional,
            },
            (Some(max_loss), None) => NoteCoreRisk::MountUnlatchedNoNotional {
                mount_id,
                venue,
                symbol,
                base,
                was_loss,
                max_loss,
            },
            (None, Some(max_notional)) => NoteCoreRisk::MountUnlatchedNoLossArm {
                mount_id,
                venue,
                symbol,
                base,
                max_notional,
            },
            (None, None) => NoteCoreRisk::MountUnlatchedNoArms { mount_id, venue, symbol, base },
        });
        self.hot.dirty = true;
        // Durable at once: the `Snapshot`'s mount rows carry `latched` (absent while false) and `loss_base`, so a
        // restart after this puts the mount back UNLATCHED with its new base instead of latching it again on the
        // history it just left. A journal-less core has nothing to write.
        if self.cold.journal.is_some() {
            self.write_snap(now);
        }
    }

    /// `(how many live orders mount `i` owns on any engine, the first one's order client id)`: its attributed
    /// order client ids (`order_client_id_mount`) the engines' registries still hold live. A terminal or unknown order client id counts nothing.
    fn live_orders_of_mount(&self, i: usize) -> (usize, Option<OrderClientId>) {
        let engines = 1 + self.hot.extra_engines.len();
        // the mount's keys in their texts' order (`keys_where`): the first is the first by text, rendered for the words
        let live: Vec<OrderIdKey> = self
            .hot
            .orders
            .keys_where(|f| f.mount == Some(i))
            .into_iter()
            .filter(|key| {
                (0..engines)
                    .any(|e| self.engine(e).registry.get(key).is_some_and(|o| o.status.is_live()))
            })
            .collect();
        (live.len(), live.first().map(|&key| self.name_of_key(key)))
    }

    /// One refusal of the un-latch: a WARN and a line on the recent-events ring, nothing else.
    fn refuse_unlatch(&mut self, why: RefusalCoreUnlatch) {
        tracing::warn!(target: "vike_core::risk_clock", %why, "MOUNT UNLATCH REFUSED");
        self.say_risk(NoteCoreRisk::MountUnlatchRefused { why });
    }
}
