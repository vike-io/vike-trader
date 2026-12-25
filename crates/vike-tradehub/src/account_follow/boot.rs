//! The watcher as the boot hands it over, and the rows' standing warnings (a shared address, an ignored leverage).

use super::*;

impl<W: AccountFollowWorld> AccountFollowWatcher<W> {
    /// A watcher over `world` for a node that runs `running_keys` (the route keys of the engines the
    /// core was spawned with) and did not run `not_running`. An account the node booted without for want
    /// of the gatewayhub, or whose venue could not be reached or whose SDK was not up at its adapter start, is asked
    /// again [`FIRST_POLL`] from now, and on the backoff after that; one the FX market's close held is asked once, at
    /// the open ([`fx_retry_due`]); a refusal is not asked by the clock.
    pub(crate) fn new(
        mut world: W,
        running_keys: Vec<AccountRef>,
        not_running: Vec<ArmingNotRunningView>,
    ) -> Self {
        let boot_rows = world.accounts();
        let wanted = wanted_accounts(&boot_rows);
        // Every row agrees with what the boot did: one that runs is wanted, and one that is wanted runs or has its reason stated.
        // Then only a change of them is news; a row moved while the node assembled is news to the first commit it sees.
        let boot_knew_every_row = wanted.iter().all(|w| {
            let runs = running_keys.contains(&w.route_key);
            if w.tier.is_err() {
                !runs
            } else {
                runs || not_running.iter().any(|nr| nr.account_key() == Some(w.route_key))
            }
        });
        let followed = boot_knew_every_row.then(|| boot_rows.clone());
        let twins: BTreeSet<AccountRef> = running_keys
            .iter()
            .filter(|key| {
                wanted.iter().any(|w| &w.route_key == *key && w.twin == AccountFollowTwin::Derived)
            })
            .copied()
            .collect();
        let ids = wanted
            .iter()
            .filter(|w| running_keys.contains(&w.route_key))
            .filter_map(|w| Some((w.route_key, w.id?)))
            .collect();
        let running = running_keys
            .into_iter()
            .map(|key| {
                let tier = wanted
                    .iter()
                    .find(|w| w.route_key == key)
                    .and_then(|w| w.tier.as_ref().ok().copied());
                (key, tier)
            })
            .collect();
        let booted = world.now();
        let wall = world.wall_ms();
        // ...and one the boot met with a TRANSIENT cause of the start itself (its venue unreachable, its SDK not up, its
        // venue's price feed not wired yet: `crate::late_feeds` wires it, decision 0314), on the backoff until it starts
        // (`is_transient`; a refusal is not asked by the clock)...
        let transient_at_start = |nr: &ArmingNotRunningView| {
            matches!(
                nr.block,
                Some(
                    ArmingBlock::VenueUnreachable
                        | ArmingBlock::SdkAbsent
                        | ArmingBlock::FeedsUnavailable
                )
            )
        };
        // ...and one the FX market's close held at the boot is asked at the open, once.
        let retry = not_running
            .iter()
            .filter_map(|nr| {
                let due = if nr.block == Some(ArmingBlock::GatewayUnavailable)
                    || transient_at_start(nr)
                {
                    booted + FIRST_POLL
                } else if nr.block == Some(ArmingBlock::FxMarketClosed) {
                    fx_retry_due(nr.account.venue(), booted, wall)
                } else {
                    return None;
                };
                Some((nr.account_key()?, Retry::spent(due)))
            })
            .collect();
        // The door learns at once which accounts are an operator's own under a twin's label, so a boot
        // that runs one never has its perpetual orders rewritten onto it while the first poll is pending.
        let real = real_twin_label_keys(&wanted);
        world.publish_lane_twin_flags(&real, &[]);
        // …and which running engines are the DERIVED twins: at `live` the door treats an engine as the twin
        // only on this positive word.
        let derived_told: Vec<AccountRef> = twins.iter().copied().collect();
        world.publish_derived_lane_twins(&derived_told);
        // …and what the rows configure, which a bare venue is counted by.
        let configured = configured_accounts(&boot_rows);
        let rows_unreadable = configured.is_err();
        world.publish_configured_accounts(configured);
        // What the first commit's answer is compared with, so that commit can already be the corrected key.
        let start_inputs =
            world.key_changed(&boot_rows).map(|answer| answer.start_inputs).unwrap_or_default();
        let mut watcher = AccountFollowWatcher {
            world,
            running,
            ids,
            stopped: BTreeMap::new(),
            stopped_at: BTreeMap::new(),
            retry,
            live_switch: true,
            not_running,
            key_changed: BTreeSet::new(),
            said: BTreeSet::new(),
            twins,
            held_twins: BTreeMap::new(),
            held_told: BTreeSet::new(),
            restart_held: BTreeMap::new(),
            remounted: BTreeMap::new(),
            twin_flags: (real, Vec::new()),
            derived_told,
            rows_unreadable,
            followed,
            start_inputs,
            lists_seen: BTreeMap::new(),
            done: false,
        };
        watcher.say_ignored_live_leverages(&boot_rows);
        watcher.say_shared_addresses(&boot_rows);
        watcher
    }

    /// **Say, once each, an address two or more ACTIVE rows answer** (decision 0274:
    /// `vike_secrets::AccountRows::shared_addresses`). The store's writer refuses to make such a pair; a
    /// store that already holds one is NOT refused or rewritten here, so a running box keeps running
    /// exactly as it did (two active tiers under one label stay `two active tiers`). WARN.
    pub(super) fn say_shared_addresses(&mut self, accounts: &AccountDirectory) {
        let Some(Ok(rows)) = accounts.rows() else { return };
        for (venue, label, ids) in rows.shared_addresses() {
            self.say(&format!("shared-address:{venue}:{label}:{ids:?}"), || {
                tracing::warn!(
                    venue = %venue,
                    "ACCOUNTS: rows {ids:?} are all ACTIVE {venue} accounts under the one address \
                     `{venue}/{label}`, which must name exactly one account (the address carries no \
                     tier). Nothing is changed or refused here. Give all but one a label of its own \
                     (`vike-trader account rename --id <N> --label <LABEL>`) or deactivate it: \
                     the store refuses the next edit that would make such a pair"
                );
            });
        }
    }

    /// **Say, once each, the stated leverages the rows' view DROPPED** because they sit on a LIVE row that is not a
    /// lane twin's parent (`AccountDirectory::ignored_live_leverages`): the owner opened the live twin only, so a
    /// figure on a labelled live account (a hand-edited store; the verb refuses it) is asked of nobody and written
    /// nowhere, and the account starts as it always did. ERROR, so it is not read as a figure in force.
    pub(super) fn say_ignored_live_leverages(&mut self, accounts: &AccountDirectory) {
        for ignored in accounts.ignored_live_leverages() {
            let account = ignored.label.as_deref().map_or_else(
                || format!("{} default account", ignored.venue),
                |label| format!("{}#{label}", ignored.venue),
            );
            self.say(&format!("live-leverage-ignored:{}:{}", ignored.id, ignored.figure), || {
                tracing::error!(
                    id = ignored.id,
                    "ARMING: account {} ({account}) is `live` and states a leverage of {}x, which is IGNORED: \
                     at `live` only the default account's perpetual lane twin takes a stated leverage (the \
                     owner's 2026-10-19 ruling), so nothing is asked of or written to the exchange for this \
                     row and it starts exactly as it did without one. Clear it with `vike-trader account \
                     set-leverage --id {} --leverage none`",
                    ignored.id,
                    ignored.figure,
                    ignored.id
                );
            });
        }
    }

    /// This watcher with `flags.tradehub_live` as the mount was booted with it.
    #[must_use]
    pub(crate) fn with_live_switch(mut self, on: bool) -> Self {
        self.live_switch = on;
        self
    }

    /// Whether the core is gone (the loop ends).
    pub(crate) fn done(&self) -> bool {
        self.done
    }
}
