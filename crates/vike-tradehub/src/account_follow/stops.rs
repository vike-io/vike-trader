//! The stop of an account whose rows stopped it, and what the watcher forgets of a stopped engine.

use super::*;

impl<W: AccountFollowWorld> AccountFollowWatcher<W> {
    /// Stop every running account whose row now says it does not run ([`stops`]). One at a time, and a
    /// failure of one never aborts the rest. The account goes on the published NOT RUNNING list BEFORE
    /// the core is told: from that frame the control edge refuses new orders for it with the reason, so
    /// no order is accepted for an account whose lease is about to close.
    ///
    /// Phase one is sent for EVERY account first, then [`AccountFollowWorld::settle`] waits ONCE (bounded) for all their
    /// cancels and detaches them together: ten deactivations in one commit cost one wait, not ten.
    pub(super) fn stop_what_the_rows_stopped(
        &mut self,
        wanted: &[AccountFollowTarget],
        renamed: &BTreeMap<AccountRef, AccountRef>,
    ) {
        let mut sent: Vec<ArmingNotRunningView> = Vec::new();
        for (key, ran_at) in self.running.clone() {
            if self.done {
                return;
            }
            // A renamed account answers under its new label ([`Self::follow_renames`]); its engine runs under `key`.
            let answers = renamed.get(&key).unwrap_or(&key);
            let Some(w) = wanted.iter().find(|w| &w.route_key == answers) else { continue };
            let Some(what) = change(ran_at, &w.tier) else { continue };
            let new_tier = w.tier.as_ref().ok().copied();
            let restart_at = if what == Change::Restart { new_tier } else { None };
            // The label the engine runs under: its key's (the OLD one for a renamed account).
            let label = key.label;
            // Not "account inactive" for a lane twin whose row went: the account is active, its perp lane is what
            // went. And when the cause is two active tiers on the default account (a demo row and a live row), the
            // sentence says that: the figure is still stated.
            let twin_why = (w.twin == AccountFollowTwin::Vanished).then(|| {
                let conflict = wanted.iter().any(|p| {
                    p.venue == w.venue
                        && p.label.is_default()
                        && p.tier == Err(ArmingBlock::TierConflict)
                });
                lane_twin_stopped_why(&w.venue, ran_at, conflict)
            });
            let stop = match (restart_at, &twin_why) {
                (Some(to), _) => AccountStop::Restart(to),
                (None, Some(why)) => AccountStop::TwinGone(why),
                (None, None) => AccountStop::Inactive,
            };
            let entry = self.world.stopping(&w.venue, &label, key, new_tier, stop);
            self.set_not_running(entry.clone());
            let outcome = self.world.stop(&entry);
            match outcome {
                HotAccountStop::Stopped | HotAccountStop::NotRunning => {
                    self.engine_gone(key);
                    // A stop stays stopped on this answer; a restart is started in this very pass.
                    if what == Change::Stop {
                        self.stopped.insert(key, w.tier);
                    } else {
                        self.stopped.remove(&key);
                    }
                    if outcome == HotAccountStop::Stopped {
                        sent.push(entry);
                    }
                }
                HotAccountStop::CoreGone => self.done = true,
            }
        }
        if !sent.is_empty() && !self.done {
            self.world.settle(&sent);
        }
    }

    /// Forget what the watcher kept for the engine of `key`, which has just been stopped, and note when.
    pub(super) fn engine_gone(&mut self, key: AccountRef) {
        self.running.remove(&key);
        self.ids.remove(&key);
        self.twins.remove(&key);
        self.held_twins.remove(&key);
        // The engine is gone and its hold with it; a restart under this key is a NEW engine
        // that is told nothing ([`Self::sync_twin_holds`]).
        self.held_told.remove(&key);
        self.restart_held.remove(&key);
        self.publish_derived_twins();
        self.retry.remove(&key);
        self.clear_key_changed(key);
        // ...and a new engine may be held back again: its warning is said again.
        self.said.remove(&remount_held_key(key));
        let at = self.world.now();
        self.stopped_at.insert(key, at);
    }
}
