//! A key changed under a running account is a warning; a refused account is asked again when what its start reads moved.

use super::*;

impl<W: AccountFollowWorld> AccountFollowWatcher<W> {
    /// **A key changed under a RUNNING account is a warning, never a restart** (owner ruling 2026-10-17:
    /// stopping the account cancels its resting orders, so it stays the operator's decision). The process that
    /// holds the key values says which running accounts started on a key the database no longer holds
    /// ([`AccountFollowWorld::key_changed`]); this lists them on the wire (`KEY_CHANGED_WARNING`) and says so once per
    /// change. An account that restarts is judged afresh by the next answer, one that stopped is dropped
    /// at once, and a question nobody could answer changes nothing.
    ///
    /// **The same answer asks a refused account again** ([`Self::ask_again_what_moved`]), so an operator who
    /// corrects a key with `vike-trader secrets set` needs no further step.
    pub(super) fn follow_key_changes(&mut self, accounts: &AccountDirectory) {
        let asked = if self.running.is_empty() && self.not_running.is_empty() {
            Some(AccountFollowKeyAnswer::default())
        } else {
            self.world.key_changed(accounts)
        };
        let Some(asked) = asked else { return };
        self.ask_again_what_moved(asked.start_inputs);
        let now: BTreeSet<AccountRef> =
            asked.changed.into_iter().filter(|key| self.running.contains_key(key)).collect();
        if now == self.key_changed {
            return;
        }
        let raised: Vec<AccountRef> = now.difference(&self.key_changed).copied().collect();
        let cleared: Vec<AccountRef> = self.key_changed.difference(&now).copied().collect();
        self.key_changed = now;
        for key in raised {
            tracing::warn!(
                "ARMING: {key} is RUNNING and its {KEY_CHANGED_WARNING}. It keeps trading with the old \
                 key: the change did not come through a credential verb that reached the running \
                 gatewayhub (`vike-trader secrets set` / `delete` tell it through the datahub, and it \
                 reconnects that account alone, cancelling nothing: decision 0287). To take the new key, \
                 write it again with `vike-trader secrets set` while the datahub and the gatewayhub run, or \
                 take it into the next batched restart (resting orders stay at the venue while \
                 flags.cancel_orders_on_shutdown is off)"
            );
        }
        for key in cleared {
            tracing::info!("ARMING: {key} no longer has a key that differs from the database's");
        }
        self.publish_key_changed();
    }

    /// **An account that does not run is asked again, once, when what its start reads has moved**: its counter
    /// differs from the last answer's. It goes through the retry map, so [`Self::follow`]'s own guards decide
    /// (an account stopped on this very answer stays stopped). An account first seen now moved nothing, and one
    /// that runs keeps running: for it a changed key is the warning.
    fn ask_again_what_moved(&mut self, inputs: BTreeMap<AccountRef, u64>) {
        let now = self.world.now();
        for (key, revision) in &inputs {
            if !self.running.contains_key(key)
                && self.start_inputs.get(key).is_some_and(|was| was != revision)
            {
                self.retry.insert(*key, Retry::spent(now));
            }
        }
        self.start_inputs = inputs;
    }

    /// Publish the warning list as it stands.
    fn publish_key_changed(&mut self) {
        let list: Vec<AccountRef> = self.key_changed.iter().copied().collect();
        self.world.publish_key_changed(&list);
    }

    /// `key` stopped or started anew: whatever was said about its old session's key is over.
    pub(super) fn clear_key_changed(&mut self, key: AccountRef) {
        if self.key_changed.remove(&key) {
            self.publish_key_changed();
        }
    }
}
