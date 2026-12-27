//! **Which key set each running adapter started with** - the gatewayhub's half of "the key in the database
//! is no longer the key this account trades with". Owner ruling 2026-10-17 made it a warning, never a restart; the
//! owner's ruling of 2026-11-16 (decision 0287) reconnects the account when a credential verb tells this daemon
//! (`Request::CredentialsChanged`), and that reconnect [`StartedKeys::forget`]s the account's record, so the warning
//! is left for a change no verb told (a hand edit, a restored database, a verb that could not reach this daemon).
//!
//! A start records a one-way fingerprint of the credentials the adapter was built from
//! ([`vike_secrets::account_credentials::CredentialFingerprint`]); the arming table, which re-reads the store
//! on every call (`super::refreshed`), asks [`StartedKeys::changed`] which of the recorded accounts the store
//! now disagrees on and serves them, written as their route keys (`ArmingTable::key_changed`). Neither a value nor a
//! fingerprint leaves this module. The map is shared by every generation of the lane
//! (`TradeLaneBridge::successor`) and is in memory only: a daemon restart drops every adapter with it.
//!
//! An account whose tier the rows no longer state as the recorded one is NOT reported here: that is the
//! tradehub watcher's stop or restart (decision 0169), and its fresh start records a fresh fingerprint.
//!
//! **The same reads also count what a start reads** ([`StartedKeys::start_inputs`]): the tradehub holds no value
//! and a key replaced in place keeps its row, its id and its name, so a NOT RUNNING account whose key an operator
//! corrected can only be told apart from a commit that changed nothing by the process that holds the values.
//! What crosses is a counter: it moves, it says nothing about what it counted.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::sync::{Mutex, PoisonError};

use vike_gatewayhub_client::proto::ArmingRowWire;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountRef;
use vike_secrets::account_credentials::CredentialFingerprint;
use vike_secrets::account_directory::AccountDirectory;

use super::snapshot::TradeLaneSnapshot;

/// The tier an adapter started at and the fingerprint of the key set it started from.
type StartedEntry = (AccountTier, Option<CredentialFingerprint>);

/// What the store last said one account's start would read, and the counter that moves with it.
#[derive(Debug)]
struct SeenInputs {
    keys: Option<CredentialFingerprint>,
    /// The venue's settings, the deployment rows and the flags a start reads (`AdapterFlags`), hashed under
    /// [`StartedKeys::hasher`].
    rest: u64,
    revision: u64,
}

/// See the module doc.
#[derive(Debug, Default)]
pub(crate) struct StartedKeys {
    started: Mutex<BTreeMap<AccountRef, StartedEntry>>,
    seen: Mutex<BTreeMap<AccountRef, SeenInputs>>,
    /// Drawn once per process: it keys [`SeenInputs::rest`], and its hash of nothing is where every counter
    /// starts, so a restart of this daemon reads as moved (nobody counted what changed while it was down).
    hasher: RandomState,
}

impl StartedKeys {
    /// Remember the key set `accounts` holds for `account` at `tier`: what the adapter just started from. A later
    /// start of the same account replaces it, which is how a restart clears the warning.
    pub(crate) fn record(
        &self,
        accounts: &AccountDirectory,
        account: AccountRef,
        tier: AccountTier,
    ) {
        let fingerprint =
            accounts.credentials_for(account.venue.word(), &account.label, tier).fingerprint();
        self.started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account, (tier, fingerprint));
    }

    /// Forget what `account` started with: its adapter was torn down to start on the credentials the store holds now
    /// (decision 0287), so no changed key is named for it until that start records afresh.
    pub(crate) fn forget(&self, account: AccountRef) {
        self.started.lock().unwrap_or_else(PoisonError::into_inner).remove(&account);
    }

    /// How many accounts have a recorded start.
    #[cfg(test)]
    pub(crate) fn recorded(&self) -> usize {
        self.started.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// The recorded accounts (sorted, as their route keys sort) that still state their recorded tier in `accounts`
    /// but hold another key set now (a value changed, a field added or removed).
    pub(crate) fn changed(&self, accounts: &AccountDirectory) -> Vec<AccountRef> {
        let started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        started
            .iter()
            .filter(|(account, (tier, _))| {
                vike_config::account_arming::account_tier(
                    Some(accounts),
                    account.venue.word(),
                    &account.label,
                ) == Ok(*tier)
            })
            .filter(|(account, (tier, then))| {
                accounts.credentials_for(account.venue.word(), &account.label, *tier).fingerprint()
                    != *then
            })
            .map(|(account, _)| *account)
            .collect()
    }

    /// **Route key -> how far what a start of that account reads has moved** (`ArmingTable::start_inputs`), one
    /// entry per row of the table that states a tier. Asking twice over one store answers the same, whoever asks,
    /// so no caller can eat another's news.
    pub(crate) fn start_inputs(
        &self,
        rows: &[ArmingRowWire],
        snapshot: &TradeLaneSnapshot,
        vars: &HashMap<String, String>,
    ) -> BTreeMap<AccountRef, u64> {
        let deployment: BTreeMap<&String, &String> = vars.iter().collect();
        // No `..`: a gate added to `AdapterFlags` fails to compile here instead of going uncounted.
        let vike_bridge_core::venue_adapter::AdapterFlags {
            poly_exec,
            poly_reconcile,
            hyperliquid_hip3,
            allow_withdraw_keys,
        } = super::contract::adapter_flags(&snapshot.flags);
        let flags = (poly_exec, poly_reconcile, hyperliquid_hip3, allow_withdraw_keys);
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let mut counted = BTreeMap::new();
        for row in rows {
            let Some(tier) = row.tier else { continue };
            let account = AccountRef { venue: row.venue, label: row.label };
            let venue = row.venue.word();
            let keys = snapshot.accounts.credentials_for(venue, &row.label, tier).fingerprint();
            let rest = self.hasher.hash_one((
                &deployment,
                flags,
                snapshot.venue_settings.get(venue),
                &snapshot.venue_settings_unread,
            ));
            let entry = seen.entry(account).or_insert_with(|| SeenInputs {
                keys,
                rest,
                revision: self.hasher.hash_one(()),
            });
            if entry.keys != keys || entry.rest != rest {
                entry.keys = keys;
                entry.rest = rest;
                entry.revision = entry.revision.wrapping_add(1);
            }
            counted.insert(account, entry.revision);
        }
        counted
    }
}

#[path = "started_keys_tests.rs"]
#[cfg(test)]
mod started_keys_tests;
