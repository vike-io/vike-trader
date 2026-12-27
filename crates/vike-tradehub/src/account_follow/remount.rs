//! The late-currency restart: an engine started before its venue stated the currency is started again, bounded.

use super::*;

impl<W: AccountFollowWorld> AccountFollowWatcher<W> {
    /// **Start again the accounts whose lease worker asked** (`venue_backend::gateway::late_currency`): the venue stated the
    /// account's currency AFTER the engine was started without it, so the engine is anchored to an assumed one and
    /// mounted on the pair its row states. The only way to a ledger that follows the venue is what a toggle of `account.active`
    /// does, and this does it for an engine that holds nothing: the NOT RUNNING entry is published first (the door
    /// refuses new orders with [`RefusalTradehubNotRunning::Remount`]), the engine is stopped (`HotAccounts::stop_account`), its session
    /// closed once the stop settled, and the account is started through the code every start runs, whose
    /// `VenueBackendGateway::start_adapter` then finds the stated currency and moves the mount.
    ///
    /// ⚠ **It never touches an engine that holds something.** A position or a live order (or no snapshot to show
    /// there is none: [`AccountFollowWorld::has_exposure`]) is ONE `warn!` and the engine keeps running as it was, because the
    /// stop cancels resting orders and leaves a position with nothing watching it (the toggle's own cost, which is
    /// the operator's to pay). Neither does it stop an engine whose start would be refused for a restart
    /// ([`AccountFollowWorld::remount_refusal`]): it would not come back. An account the rows no longer say runs is the rows' to
    /// follow. The request is consumed either way; the worker that made it is done.
    ///
    /// **Bounded**: an account is started again at most [`REMOUNT_MAX`] times per run and not twice within
    /// [`REMOUNT_WINDOW`] (one `warn!` for the request that is ignored), because a start that meets a transient
    /// login conflict lands on an assumed currency again and would ask for another restart for ever.
    pub(super) fn remount_asked(&mut self) {
        if self.done {
            return;
        }
        let running: Vec<AccountRef> = self.running.keys().copied().collect();
        let asked: Vec<AccountRef> =
            running.into_iter().filter(|key| self.world.take_remount(*key)).collect();
        if asked.is_empty() {
            return;
        }
        let accounts = self.world.accounts();
        let wanted = wanted_accounts(&accounts);
        let (mut sent, mut again): (Vec<ArmingNotRunningView>, Vec<AccountFollowTarget>) =
            (Vec::new(), Vec::new());
        for key in asked {
            let Some(w) = wanted.iter().find(|w| w.route_key == key) else { continue };
            let Ok(tier) = w.tier else { continue };
            if let Some(why) = self.world.remount_refusal(&accounts, &w.venue, &w.label) {
                self.say(&remount_held_key(key), || {
                    tracing::warn!(
                        route_key = %key,
                        "ARMING: the venue now states {key}'s currency, which its running engine was NOT started \
                         on, but the account cannot be started again by itself: {why}. It keeps running as it \
                         is; set the account's `account.active` off and on in your next batched change"
                    );
                });
                continue;
            }
            if self.world.has_exposure(key) {
                self.say(&remount_held_key(key), || {
                    tracing::warn!(
                        route_key = %key,
                        "ARMING: the venue now states {key}'s currency, which its running engine was NOT started \
                         on (the ledger is anchored to an assumed one), but the account holds a position or a \
                         live order (or this node has no snapshot to show that it holds none), and starting it \
                         again would cancel the orders and leave the position with nothing watching it. It \
                         keeps running as it is. Close the position and cancel the orders, then set the \
                         account's `account.active` off and on once: the new start follows the venue's currency"
                    );
                });
                continue;
            }
            // BOUNDED: a restart that lands on an assumed currency again would be asked for again, for ever.
            let now = self.world.now();
            let before = self.remounted.get(&key).copied();
            if let Some((at, n)) = before
                && (n >= REMOUNT_MAX || now.saturating_duration_since(at) < REMOUNT_WINDOW)
            {
                self.say(&format!("remount-limited:{key}:{n}"), || {
                    tracing::warn!(
                        route_key = %key,
                        "ARMING: the venue states {key}'s currency again, but this node has already started the \
                         account again {n} time(s) for that (at most {REMOUNT_MAX} per run, {} s apart), and \
                         another start would refuse its orders again for nothing. It keeps running as it is; set \
                         the account's `account.active` off and on in your next batched change",
                        REMOUNT_WINDOW.as_secs()
                    );
                });
                continue;
            }
            self.remounted.insert(key, (now, before.map_or(1, |(_, n)| n + 1)));
            tracing::warn!(
                route_key = %key,
                "ARMING: {key} is being STOPPED and STARTED AGAIN in the running tradehub: the venue now states \
                 its currency, which the engine was not started on. It holds no position and no live order; \
                 its new start follows the venue's currency (the session starts on the pair that carries it)"
            );
            let mut entry =
                self.world.stopping(&w.venue, &w.label, key, Some(tier), AccountStop::Inactive);
            let remount = RefusalTradehubNotRunning::Remount;
            entry.reason = remount.to_string();
            entry.refusal_id = remount.checked_error().map(vike_errors::KeptError::from);
            entry.block = None;
            self.set_not_running(entry.clone());
            match self.world.stop(&entry) {
                outcome @ (HotAccountStop::Stopped | HotAccountStop::NotRunning) => {
                    self.engine_gone(key);
                    self.stopped.remove(&key);
                    again.push(w.clone());
                    if outcome == HotAccountStop::Stopped {
                        sent.push(entry);
                    }
                }
                HotAccountStop::CoreGone => {
                    self.done = true;
                    return;
                }
            }
        }
        if !sent.is_empty() {
            self.world.settle(&sent);
        }
        for w in again {
            if self.done {
                return;
            }
            let outcome = self.start(&accounts, &w);
            let ended = self.world.now();
            self.record(&w, outcome, ended);
        }
    }
}
