//! The poll and the follow of the rows: what moved, what starts, what a start came to, what is NOT RUNNING.

use super::*;

impl<W: AccountFollowWorld> AccountFollowWatcher<W> {
    /// Whether some refused account is due to be asked again.
    fn retry_due(&mut self) -> bool {
        let now = self.world.now();
        self.retry.values().any(|r| r.due <= now)
    }

    /// One poll: when a row moved, follow the rows; else ask again the accounts whose backoff has run out.
    ///
    /// ⚠ **A commit is not a moved row.** The store has one change counter, so a session-history row (one every few seconds
    /// in a storm: `crates/vike-gatewayhub/src/link_writer.rs`), a `config set` and a venue setting all wake this. The rows are
    /// read once and compared with the last ones followed: equal, and nothing is stopped, no backoff is reset and no account is
    /// asked again for that alone, so a key the venue refused gets no more failed logins. What the rows cannot show is the
    /// gatewayhub's to say, in one dial per commit ([`Self::follow_key_changes`]): `secrets set` replaces a key IN PLACE, so its
    /// row, id and name stay, and this process reads no value.
    pub(crate) fn tick(&mut self) {
        // A refreshed instrument list asks a parked account again in THIS poll (`Self::ask_again_when_a_list_moved`).
        self.ask_again_when_a_list_moved();
        match self.world.rows_changed() {
            Ok(moved) => {
                let read = moved.then(|| self.world.accounts());
                if let Some(accounts) = read.as_ref().filter(|a| self.followed.as_ref() != Some(*a))
                {
                    self.followed = Some(accounts.clone());
                    self.follow(false);
                } else {
                    if self.rows_unreadable {
                        // It answers again and no row moved, so nothing else would tell the door.
                        let accounts = self.world.accounts();
                        self.publish_configured(&accounts);
                    }
                    if let Some(accounts) = &read {
                        self.follow_key_changes(accounts);
                    }
                    if self.retry_due() {
                        self.follow(true);
                    }
                }
            }
            Err(e) => {
                self.rows_unreadable = true;
                self.world.publish_configured_accounts(Err(e.clone()));
                self.say(&format!("unreadable:{e}"), || {
                    tracing::error!(
                        error = %e,
                        "ARMING: the settings database exists and cannot be read, so the account rows \
                         are NOT being followed (nothing that runs changes; this is NOT \"no \
                         accounts\"), and a bare venue is refused until they can. The next poll tries \
                         again"
                    );
                });
            }
        }
        self.remount_asked();
        self.restart_asked();
        self.watch_held_twins();
        self.sync_twin_holds();
    }

    /// **An account a refusal parked (`adapter failed`, or `no grid`: decision 0337's auto-fetch found none) is asked
    /// again, once, when its venue's kept instrument list is refreshed or a recorded grid change moved it** (owner 2026-11-16: refreshes are manual, `vike-trader data catalog refresh --venue <venue>`; a start
    /// reads the list, bybit's book of the mounted symbol, so a symbol the list lacked can be there now). Event-driven:
    /// the file's write time (`AccountFollowWorld::kept_list_written`) is read on this poll, and only a MOVE of it asks,
    /// at once and once; the start reads the list as it is now (`vike_catalog::kept_list_now`). No timer and no backoff:
    /// a start the list still does not answer parks again until the next refresh.
    fn ask_again_when_a_list_moved(&mut self) {
        // `NoGrid` too (decision 0337's auto-fetch): the start found no grid, and a moved list is the row landing.
        let parked = |nr: &ArmingNotRunningView| {
            matches!(nr.block, Some(ArmingBlock::AdapterFailed | ArmingBlock::NoGrid))
        };
        let venues: BTreeSet<String> = self
            .not_running
            .iter()
            .filter(|nr| parked(nr))
            .map(|nr| nr.account.venue().to_string())
            .collect();
        self.lists_seen.retain(|venue, _| venues.contains(venue));
        let now = self.world.now();
        for venue in venues {
            let written = self.world.kept_list_written(&venue);
            // `None`: first seen now (the park itself), so nothing has moved yet.
            let Some(was) = self.lists_seen.insert(venue.clone(), written) else { continue };
            if was == written {
                continue;
            }
            for nr in self.not_running.iter().filter(|nr| parked(nr) && nr.account.venue() == venue)
            {
                tracing::info!(
                    "ARMING: {venue}'s instrument list was refreshed, so {} (NOT RUNNING: {}) is asked again once",
                    nr.route_key(),
                    nr.reason
                );
                if let Some(key) = nr.account_key() {
                    self.retry.insert(key, Retry::spent(now));
                }
            }
        }
    }

    /// Say `f` once per distinct `key`.
    pub(super) fn say(&mut self, key: &str, f: impl FnOnce()) {
        if self.said.insert(key.to_string()) {
            f();
        }
    }

    /// Tell the door what `accounts` configure.
    fn publish_configured(&mut self, accounts: &AccountDirectory) {
        let configured = configured_accounts(accounts);
        self.rows_unreadable = configured.is_err();
        self.world.publish_configured_accounts(configured);
    }

    /// Re-read the rows and act on the difference with what runs. `retry_only`: this is not a change of the
    /// rows but a backoff running out, so only the accounts that are DUE are asked, and nothing is stopped
    /// or reported again (the rows are the ones the last change was followed on).
    pub(super) fn follow(&mut self, retry_only: bool) {
        let accounts = self.world.accounts();
        self.publish_configured(&accounts);
        self.say_ignored_live_leverages(&accounts);
        self.say_shared_addresses(&accounts);
        let mut wanted = wanted_accounts(&accounts);
        self.follow_lane_twins(&mut wanted, &accounts);
        let renamed = self.follow_renames(&accounts);
        if !retry_only {
            // Stops first (decision 0169 / the plan's section 2): releasing an account never waits
            // behind a start's gatewayhub round trip.
            self.stop_what_the_rows_stopped(&wanted, &renamed);
            self.report_running_accounts_that_differ(&wanted, &renamed);
        }
        let now = self.world.now();
        for w in &wanted {
            if self.done {
                return;
            }
            let key = w.route_key;
            // A renamed account still running under its old label is this one: never a second engine.
            let runs_renamed =
                renamed.iter().any(|(old, new)| *new == key && self.running.contains_key(old));
            if self.running.contains_key(&key) || w.tier.is_err() || runs_renamed {
                self.retry.remove(&key);
                continue;
            }
            if self.stopped.get(&key) == Some(&w.tier) {
                self.retry.remove(&key);
                continue; // stopped on this very answer: nothing has changed that would start it
            }
            if retry_only {
                if !self.retry.get(&key).is_some_and(|r| r.due <= now) {
                    continue;
                }
            } else {
                // A change of the rows is news: the backoff starts over from its first pause.
                self.retry.remove(&key);
            }
            // The clock is read AFTER the start: a start may block (a preflight, a dial), and the next pause
            // runs from when it ended.
            let outcome = self.start(&accounts, w);
            let ended = self.world.now();
            self.record(w, outcome, ended);
        }
        // An account the rows no longer name has nothing to be asked again.
        self.retry.retain(|key, _| wanted.iter().any(|w| &w.route_key == key));
        // Asked LAST, so a session this very pass restarted is judged by the key it started with now.
        if !retry_only {
            self.follow_key_changes(&accounts);
        }
    }

    /// **A RUNNING account whose row now carries ANOTHER label is the SAME account, still under the label it
    /// started with**: old route key -> new route key, for every running engine whose row ([`Self::ids`]) the rows
    /// now name differently (`vike-trader account rename`, the observe server's `AccountVerb::Rename`, a hand
    /// edit). Said once per rename, at `warn`.
    ///
    /// The new label must not start a second engine: the gatewayhub keys a session by `(venue, label)`
    /// (`vike_gatewayhub`'s `AccountSessions::session_for`) and files the keys by row, so it would open a second session on
    /// the same keys, and two engines would trade and reconcile one venue account. So [`Self::follow`] judges the
    /// running engine by the answer its row gives under the NEW label (deactivated: it stops; another tier: it
    /// stops and the account starts under the new label at that tier) and starts nothing under the new label while
    /// the old engine runs. The new label takes effect at the account's next stop and start.
    fn follow_renames(&mut self, accounts: &AccountDirectory) -> BTreeMap<AccountRef, AccountRef> {
        let found: Vec<(AccountRef, i64, AccountRef)> = self
            .ids
            .iter()
            .filter(|(key, _)| self.running.contains_key(*key))
            .filter_map(|(key, id)| {
                let now = route_key_of_row(accounts, *id)?;
                (now != *key).then_some((*key, *id, now))
            })
            .collect();
        for (old, id, new) in &found {
            self.say(&format!("renamed:{old}:{new}"), || {
                tracing::warn!(
                    route_key = %old,
                    id,
                    "ARMING: {old} is RUNNING and its row (id {id}) is now named {new}. It is the SAME account, so it \
                     keeps its one engine and its one lease, under {old}: nothing is started under {new} (a second \
                     engine would trade and reconcile the same venue account on the same keys). Orders name it \
                     {old} until then; deactivating the row stops it. The new name takes effect at the account's \
                     next stop and start (its row deactivated and activated, or the next restart of this tradehub)"
                );
            });
        }
        found.into_iter().map(|(old, _, new)| (old, new)).collect()
    }

    /// Ask the world to start `w`, after the one gate that is the watcher's: a `live` account does not
    /// start while `flags.tradehub_live` is off (decision 0169 item 6; the switch stops, it never demotes).
    pub(super) fn start(
        &mut self,
        accounts: &AccountDirectory,
        w: &AccountFollowTarget,
    ) -> HotAccountStart {
        if w.tier == Ok(AccountTier::Live) && !self.live_switch {
            return HotAccountStart::NotRunning(ArmingNotRunning {
                venue: w.venue.clone(),
                account: w.label,
                tier: Some(AccountTier::Live),
                block: ArmingBlock::LiveSwitchOff,
            });
        }
        self.world.start(accounts, &w.venue, &w.label)
    }

    /// Decision 0169 item 11: a row that differs from what runs and that the watcher does not act on is
    /// reported, never ignored: a row that stopped naming a running account (a deleted row) leaves it running.
    fn report_running_accounts_that_differ(
        &mut self,
        wanted: &[AccountFollowTarget],
        renamed: &BTreeMap<AccountRef, AccountRef>,
    ) {
        for (key, ran_at) in self.running.clone() {
            let answers = renamed.get(&key).unwrap_or(&key);
            let now = wanted.iter().find(|w| &w.route_key == answers).map(|w| w.tier);
            // A tier that differs was restarted above ([`change`]); what is left is a row that stopped answering.
            let differs = matches!(now, Some(Err(_)) | None);
            if !differs {
                continue;
            }
            let says = match &now {
                Some(Ok(tier)) => format!("tier `{tier}`"),
                Some(Err(block)) => format!("`{}`", block.as_str()),
                None => "nothing (no row names it)".to_string(),
            };
            let ran = ran_at.map_or_else(|| "its start tier".to_string(), |t| format!("`{t}`"));
            self.say(&format!("differs:{key}:{says}"), || {
                tracing::error!(
                    "ARMING: {key} is RUNNING at {ran} but its row now says {says}. A row that was deleted \
                     or stopped naming the account is not a statement the watcher acts on (an unreadable \
                     table must never stop an account): the account KEEPS RUNNING. Deactivate its row \
                     to stop it, after closing its positions with `close-all`"
                );
            });
        }
    }

    /// Fold one start's outcome (made at `now`) into what runs, what is published and what is asked again.
    pub(super) fn record(
        &mut self,
        w: &AccountFollowTarget,
        outcome: HotAccountStart,
        now: Instant,
    ) {
        match outcome {
            HotAccountStart::Started { route_key, tier } => {
                self.stopped.remove(&route_key);
                self.stopped_at.remove(&route_key);
                self.retry.remove(&route_key);
                self.clear_key_changed(route_key);
                self.running.insert(route_key, Some(tier));
                if let Some(id) = w.id {
                    self.ids.insert(route_key, id);
                }
                if w.twin == AccountFollowTwin::Derived {
                    self.twins.insert(route_key);
                    self.publish_derived_twins();
                }
                self.not_running.retain(|nr| nr.account_key() != Some(route_key));
                self.world.publish_not_running(&self.not_running);
            }
            HotAccountStart::AlreadyRunning => {
                let tier = w.tier.as_ref().ok().copied();
                self.retry.remove(&w.route_key);
                self.running.insert(w.route_key, tier);
                if let Some(id) = w.id {
                    self.ids.insert(w.route_key, id);
                }
                if w.twin == AccountFollowTwin::Derived {
                    self.twins.insert(w.route_key);
                    self.publish_derived_twins();
                }
            }
            HotAccountStart::NotRunning(nr) => {
                let since_stop =
                    self.stopped_at.get(&w.route_key).map(|at| now.saturating_duration_since(*at));
                let transient = is_transient(nr.block, since_stop);
                let fx_closed = nr.block == ArmingBlock::FxMarketClosed;
                let wall = self.world.wall_ms();
                let view = nr.view_at(wall);
                let reason = view.reason.clone();
                self.set_not_running(view);
                if fx_closed {
                    let due = fx_retry_due(&w.venue, now, wall);
                    self.retry.insert(w.route_key, Retry::spent(due));
                } else if transient {
                    let mut ladder =
                        self.retry.remove(&w.route_key).map_or_else(poll_ladder, |r| r.ladder);
                    let due = now + ladder.failed();
                    self.retry.insert(w.route_key, Retry { due, ladder });
                } else {
                    self.retry.remove(&w.route_key);
                }
                let again = if fx_closed {
                    "It is started at the FX open, once (no login is made before it)"
                } else if transient {
                    "It is asked again on a backoff and at the next change of the rows"
                } else {
                    "It is tried again at the next change of the rows or of what its start reads \
                     (its keys, its venue's settings, the flags)"
                };
                self.say(&format!("not-running:{}:{reason}", w.route_key), || {
                    tracing::warn!(
                        "ARMING: {} did NOT start in the running tradehub: {reason}. It is NOT RUNNING \
                         for that reason; nothing else was touched. {again}",
                        w.route_key
                    );
                });
            }
            HotAccountStart::RestartRequired(why) => {
                self.retry.remove(&w.route_key);
                let restart = RefusalTradehubNotRunning::RestartRequired;
                self.set_not_running(ArmingNotRunningView {
                    account: AccountNamed::of(&w.venue, w.label),
                    tier: w.tier.as_ref().ok().copied(),
                    reason: restart.to_string(),
                    block: None,
                    refusal_id: restart.checked_error().map(vike_errors::KeptError::from),
                });
                self.say(&format!("restart:{}:{why}", w.route_key), || {
                    tracing::error!(
                        "ARMING: {} is active but is NOT RUNNING and starts only with a restart of this \
                         tradehub: {why}",
                        w.route_key
                    );
                });
            }
            HotAccountStart::CoreGone => self.done = true,
        }
    }

    /// Put `entry` in the list (replacing the account's older entry) and publish it when it changed.
    pub(super) fn set_not_running(&mut self, entry: ArmingNotRunningView) {
        let before = self.not_running.clone();
        // By the account: an account this build cannot name is matched as it was received.
        let key = entry.account.clone();
        self.not_running.retain(|nr| nr.account != key);
        self.not_running.push(entry);
        if self.not_running != before {
            self.world.publish_not_running(&self.not_running);
        }
    }
}
