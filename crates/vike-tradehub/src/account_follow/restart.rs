//! The operator's restart of one account (decision 0314): asked again, its session restarted, or its engine.

use super::*;

impl<W: AccountFollowWorld> AccountFollowWatcher<W> {
    /// **The operator's restarts** (decision 0314, `vike-trader trade account restart`), one at a time, each answered on
    /// its own channel. Here, on this one thread, because this is where every start, stop and retry of an account is
    /// decided: a restart never races one. It ARMS NOTHING: an account its rows do not run is refused by name.
    ///
    /// * **NOT RUNNING**: asked again NOW, whatever parked it (a refusal, a backoff, a stop on this very answer),
    ///   through the one start path and every gate it crosses.
    /// * **RUNNING**: its venue SESSION is restarted over its own lease ([`AccountFollowWorld::restart_session`]);
    ///   the engine, its orders, positions and strategies are untouched. Refused while it holds a resting order on a
    ///   venue whose re-teaching cannot restore the order map ([`AccountFollowWorld::session_restart_strands_orders`]).
    /// * **RUNNING, `engine`**: its ENGINE is stopped and started again, ONLY while it holds no position and no live
    ///   order (the new engine does not inherit the old one's book, decision 0169 item 7), and never where its start
    ///   would be refused for a restart ([`AccountFollowWorld::remount_refusal`]): the late-currency remount's steps.
    pub(super) fn restart_asked(&mut self) {
        for ask in self.world.take_restarts() {
            let outcome = if self.done {
                AccountRestartOutcome::Refused(RefusalTradehubAccountRestart::Stopping)
            } else {
                self.restart_one(ask.key, ask.engine)
            };
            // A door that stopped waiting dropped its end: what was done stands either way.
            let _ = ask.answer.send(outcome);
        }
    }

    /// One operator's restart of `key` ([`Self::restart_asked`]).
    fn restart_one(&mut self, key: AccountRef, engine: bool) -> AccountRestartOutcome {
        use AccountRestartOutcome::{EngineRestarted, Refused, SessionRestarting, Started};
        let accounts = self.world.accounts();
        let wanted = wanted_accounts(&accounts);
        let Some(w) = wanted.into_iter().find(|w| w.route_key == key) else {
            return Refused(RefusalTradehubAccountRestart::NoRow { route_key: key });
        };
        let tier = match &w.tier {
            Ok(tier) => *tier,
            Err(block) => {
                return Refused(RefusalTradehubAccountRestart::RowDoesNotRun {
                    route_key: key,
                    block: block.as_str(),
                });
            }
        };
        if !self.running.contains_key(&key) {
            tracing::warn!(
                route_key = %key,
                "ARMING: {key} is NOT RUNNING and an operator asked for it again (`trade account restart`): it is \
                 started now through every gate a start crosses"
            );
            self.stopped.remove(&key);
            self.retry.remove(&key);
            let outcome = self.start(&accounts, &w);
            let ended = self.world.now();
            self.record(&w, outcome, ended);
            return self.restart_verdict(key);
        }
        if !engine {
            if self.world.session_restart_strands_orders(key) {
                return Refused(RefusalTradehubAccountRestart::StrandsOrders {
                    route_key: key,
                    venue: key.venue,
                });
            }
            tracing::warn!(
                route_key = %key,
                "ARMING: an operator restarts {key}'s venue SESSION (`trade account restart`): its lease ends once and \
                 it starts again on what the store holds now; nothing is cancelled, its engine and strategies run on"
            );
            return match self.world.restart_session(key) {
                Ok(()) => SessionRestarting,
                Err(refusal) => Refused(refusal),
            };
        }
        if let Some(why) = self.world.remount_refusal(&accounts, &w.venue, &w.label) {
            return Refused(RefusalTradehubAccountRestart::EngineCannotStart {
                route_key: key,
                why,
            });
        }
        if self.held_twins.contains_key(&key) || self.world.has_exposure(key) {
            return Refused(RefusalTradehubAccountRestart::HoldsSomething { route_key: key });
        }
        tracing::warn!(
            route_key = %key,
            "ARMING: an operator restarts {key}'s ENGINE (`trade account restart --engine`): it holds nothing; it is \
             stopped and started again on what its row states now"
        );
        let mut entry =
            self.world.stopping(&w.venue, &w.label, key, Some(tier), AccountStop::Inactive);
        let restart = RefusalTradehubNotRunning::OperatorRestart;
        entry.reason = restart.to_string();
        entry.refusal_id = restart.checked_error().map(vike_errors::KeptError::from);
        entry.block = None;
        self.set_not_running(entry.clone());
        match self.world.stop(&entry) {
            outcome @ (HotAccountStop::Stopped | HotAccountStop::NotRunning) => {
                self.engine_gone(key);
                self.stopped.remove(&key);
                if outcome == HotAccountStop::Stopped {
                    self.world.settle(std::slice::from_ref(&entry));
                }
            }
            HotAccountStop::CoreGone => {
                self.done = true;
                return Refused(RefusalTradehubAccountRestart::Stopping);
            }
        }
        if self.done {
            return Refused(RefusalTradehubAccountRestart::Stopping);
        }
        let outcome = self.start(&accounts, &w);
        let ended = self.world.now();
        self.record(&w, outcome, ended);
        match self.restart_verdict(key) {
            Started => EngineRestarted,
            other => other,
        }
    }

    /// What a start this watcher just recorded for `key` came to: running, or the reason it is listed with.
    fn restart_verdict(&self, key: AccountRef) -> AccountRestartOutcome {
        if self.running.contains_key(&key) {
            return AccountRestartOutcome::Started;
        }
        let reason = self
            .not_running
            .iter()
            .find(|nr| nr.account_key() == Some(key))
            .map_or_else(|| "it did not start".to_string(), |nr| nr.reason.clone());
        AccountRestartOutcome::NotRunning(reason)
    }
}
