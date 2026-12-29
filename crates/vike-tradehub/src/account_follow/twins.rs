//! The lane twins: a twin whose derived row went is kept up while it holds something; what the door and core hear.

use super::*;

impl<W: AccountFollowWorld> AccountFollowWatcher<W> {
    /// **Tell the core which kept-up twins to hold closing-only, and which to let go.** A twin kept up only to be
    /// closed ([`Self::held_twins`]: its row vanished, or its tier restart waits for it to be flat) is refused
    /// opening orders at the control door, but a strategy MOUNTED on it places orders the door never sees, so the
    /// engine itself is HELD (`AccountFollowWorld::hold_account`, `Command::HoldAccount`: no other account is touched).
    ///
    /// The hold is the CORE's, not this watcher's: a floor at `Reducing` that a node-wide `SetTradingState`
    /// (`trade halt` then `trade resume`, the profile's `initial_trading_state`) cannot loosen, that only raises
    /// (an engine an operator halted stays halted), and whose release lifts exactly what it set. So the sends
    /// here are edge-triggered ONCE and need no re-assertion, and a release sent for an account that was
    /// restarted meanwhile (a NEW engine, which carries no hold) does nothing. The set is `held_told`, and a twin
    /// is recorded as told only AFTER the core took the message, so a failed send is tried again next poll.
    /// Runs at the end of every poll, the one place every change of the set has settled.
    ///
    /// ⚠ **This is the one sender of a journaled record that needs no operator action**: the first twin kept up
    /// with something open stamps the journal segment format 21 (`vike_journal`'s `ACCOUNT_STATE_VERSION`), which
    /// an older build refuses, so the rollback door closes on a box that never ran `trade account`.
    pub(super) fn sync_twin_holds(&mut self) {
        if self.done {
            return;
        }
        let held: BTreeSet<AccountRef> = self.held_twins.keys().copied().collect();
        for key in held.difference(&self.held_told).copied().collect::<Vec<_>>() {
            if !self.world.hold_account(key, true) {
                self.done = true;
                return;
            }
            self.held_told.insert(key);
        }
        for key in self.held_told.difference(&held).copied().collect::<Vec<_>>() {
            // A twin that is no longer RUNNING was stopped, and its engine and hold went with it.
            if self.running.contains_key(&key) && !self.world.hold_account(key, false) {
                self.done = true;
                return;
            }
            self.held_told.remove(&key);
        }
    }

    /// **A lane twin that was kept up stops once it is flat.** The rows do not move when a position closes,
    /// so this runs on EVERY poll: while a kept-up twin still holds something it repeats the ERROR every
    /// [`TWIN_HELD_REPEAT`], and the poll it holds nothing any more it is stopped through the ordinary
    /// stop ([`Self::stop_what_the_rows_stopped`]) with the rows as they stand now.
    pub(super) fn watch_held_twins(&mut self) {
        if self.held_twins.is_empty() || self.done {
            return;
        }
        let now = self.world.now();
        let mut flat = false;
        for key in self.held_twins.keys().copied().collect::<Vec<_>>() {
            if !self.world.has_exposure(key) {
                flat = true;
            } else if self
                .held_twins
                .get(&key)
                .is_some_and(|said| now.saturating_duration_since(*said) >= TWIN_HELD_REPEAT)
            {
                self.held_twins.insert(key, now);
                match self.restart_held.get(&key) {
                    Some(to) => Self::say_twin_restart_is_held(key, *to),
                    None => Self::say_twin_is_kept(key),
                }
            }
        }
        if flat {
            // The rows are followed whole: a twin that was kept up for a vanished row is stopped, and one that
            // was kept up for a tier restart is stopped and STARTED at the tier the row states now.
            self.follow(false);
        }
    }

    /// The ERROR a lane twin held at its OLD tier is announced with, first and then every [`TWIN_HELD_REPEAT`].
    fn say_twin_restart_is_held(key: AccountRef, to: AccountTier) {
        tracing::error!(
            route_key = %key,
            "ARMING: the perp lane twin {key}'s row now states tier `{to}`, but it holds a position or a resting \
             order at the venue (or this node has no snapshot to show that it holds none), and a restart would \
             give that route key a NEW engine that does not know them: they would sit at the venue with nothing \
             watching. It stays UP at the tier it runs at and takes no new position meanwhile. Flatten it \
             (`close-all`, naming the account PERP) and cancel its orders; it restarts at `{to}` within a \
             second of being flat. Stating the old tier again keeps it. This is said again every minute while it \
             holds"
        );
    }

    /// The ERROR a kept-up lane twin is announced with, first and then every [`TWIN_HELD_REPEAT`].
    fn say_twin_is_kept(key: AccountRef) {
        tracing::error!(
            route_key = %key,
            "ARMING: the perp lane twin {key} stays UP: its row is gone (the margin leverage is no longer \
             stated on the account), but it holds a position or a resting order at the venue (or this node \
             has no snapshot to show that it holds none), and \
             stopping it would leave them with nothing watching. It takes no new position meanwhile. Flatten it (`close-all`, naming the \
             account PERP) and cancel its orders; it stops by itself within a second of being flat. \
             Stating the leverage again keeps it. This is said again every minute while it holds"
        );
    }

    /// **A running LANE TWIN whose derived row is gone: kept up while it holds something, stopped once it is
    /// flat.**
    ///
    /// A twin (`vike_secrets::AccountRows::derive_lane_twins`) exists in the view only while its parent row states
    /// a margin leverage, so un-stating the leverage (or changing the parent's tier) makes its row VANISH. The
    /// watcher's rule is that an absent row stops nothing ([`change`]: a deleted row, an unreadable table), which
    /// for a derived row would leave the perpetual engine trading after the operator took the figure away. But
    /// the ordinary stop cancels the engine's resting orders (a protective stop-loss included), closes its lease
    /// and leaves the position at the venue with NOTHING watching it, and the door would then refuse every order
    /// to it, a flatten included. So, for a twin the rows DERIVED while it ran ([`Self::twins`], never the label):
    ///
    /// * the row is back (leverage stated again): nothing to do;
    /// * a REAL account row now carries its label: said once, nothing else changes (the engine runs under that
    ///   key on the parent's keys until a restart);
    /// * the row is gone and the engine HOLDS a position or an order ([`AccountFollowWorld::has_exposure`]): it stays UP, as
    ///   the tier it runs at, with an ERROR now and every [`TWIN_HELD_REPEAT`] ([`Self::watch_held_twins`]);
    /// * the row is gone and it is flat: it gets the `AccountInactive` answer and the ordinary stop follows,
    ///   listed with [`lane_twin_stopped_why`].
    ///
    /// ONLY when the table was ANSWERED: a store that exists and will not open reads as no rows at all, and that
    /// must never stop an account.
    pub(super) fn follow_lane_twins(
        &mut self,
        wanted: &mut Vec<AccountFollowTarget>,
        accounts: &AccountDirectory,
    ) {
        if !matches!(accounts.rows(), Some(Ok(rows)) if rows.known().is_some()) {
            return;
        }
        let real = real_twin_label_keys(wanted);
        for w in wanted.iter() {
            if w.twin == AccountFollowTwin::Derived && self.running.contains_key(&w.route_key) {
                self.twins.insert(w.route_key);
            }
        }
        for key in self.twins.clone() {
            let Some(&ran_at) = self.running.get(&key) else {
                self.twins.remove(&key);
                self.held_twins.remove(&key);
                self.restart_held.remove(&key);
                continue;
            };
            // **A tier restart of a twin that HOLDS something is deferred until it is flat** (review r2,
            // finding 5): the restart stops the engine and starts a new one under the same route key, which does
            // not know the old one's position or resting orders (including a protective stop), and the NOT
            // RUNNING entry that named them is cleared by the new engine's start. So the row's new tier is
            // masked here, the engine stays up at the tier it runs at, closing-only (`held_twins` is what the
            // door is told is closing), and [`Self::watch_held_twins`] restarts it the poll it is flat.
            let wants = wanted
                .iter()
                .find(|w| w.route_key == key && w.twin == AccountFollowTwin::Derived)
                .and_then(|w| change(ran_at, &w.tier).zip(w.tier.as_ref().ok().copied()));
            if let Some((Change::Restart, to)) = wants
                && self.world.has_exposure(key)
            {
                if let Some(w) = wanted.iter_mut().find(|w| w.route_key == key) {
                    w.tier = Ok(ran_at.unwrap_or(AccountTier::Demo));
                }
                if !self.held_twins.contains_key(&key) {
                    let now = self.world.now();
                    self.held_twins.insert(key, now);
                    Self::say_twin_restart_is_held(key, to);
                }
                self.restart_held.insert(key, to);
                continue;
            }
            self.restart_held.remove(&key);
            match wanted.iter().find(|w| w.route_key == key) {
                Some(w) if w.twin == AccountFollowTwin::Derived => {
                    self.held_twins.remove(&key);
                    continue;
                }
                Some(_) => {
                    self.say(&format!("twin-label-taken:{key}"), || {
                        tracing::error!(
                            "ARMING: {key} is the perp lane twin this node derived and started, but the \
                             account table now holds a REAL account under that label. The running engine \
                             stays on the parent account's keys under the real account's route key, and \
                             nothing changes until a restart: flatten it first, then restart this tradehub \
                             so the real account runs on its own keys"
                        );
                    });
                    continue;
                }
                None => {}
            }
            // The twin's account is its key's, and a twin has a label.
            if key.is_default() {
                continue;
            }
            let (venue, label) = (key.venue.word(), key.label);
            let tier = if self.world.has_exposure(key) {
                if !self.held_twins.contains_key(&key) {
                    let now = self.world.now();
                    self.held_twins.insert(key, now);
                    Self::say_twin_is_kept(key);
                }
                // Kept up AS THE TIER IT RUNS AT, so neither a stop nor a restart nor a "differs" report follows.
                Ok(ran_at.unwrap_or(AccountTier::Demo))
            } else {
                self.held_twins.remove(&key);
                Err(ArmingBlock::AccountInactive)
            };
            wanted.push(AccountFollowTarget {
                venue: venue.to_string(),
                label,
                route_key: key,
                tier,
                twin: AccountFollowTwin::Vanished,
                id: None,
            });
        }
        self.publish_twin_flags(real);
    }

    /// Tell the door which accounts are an operator's own under a twin's label (`real`) and which twins are kept
    /// up only to be closed (`self.held_twins`), when either changed since it was last told.
    fn publish_twin_flags(&mut self, real: Vec<AccountRef>) {
        let closing: Vec<AccountRef> = self.held_twins.keys().copied().collect();
        if self.twin_flags != (real.clone(), closing.clone()) {
            self.world.publish_lane_twin_flags(&real, &closing);
            self.twin_flags = (real, closing);
        }
        self.publish_derived_twins();
    }

    /// Tell the door which RUNNING engines are lane twins the rows derived ([`Self::twins`], a kept-up twin
    /// included), when the set changed since it was last told. Called wherever the set can move.
    pub(super) fn publish_derived_twins(&mut self) {
        let derived: Vec<AccountRef> = self.twins.iter().copied().collect();
        if self.derived_told != derived {
            self.world.publish_derived_lane_twins(&derived);
            self.derived_told = derived;
        }
    }
}
