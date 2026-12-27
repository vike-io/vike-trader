//! **The one commission rate per account reaches the mounts built on it.** The assembly builds every engine
//! first, and [`crate::resolve_commission_schedule`] reads each account's reported rate there (the reconcile
//! client's `fetch_commission_rates`, one bounded read at start; a failed read keeps the static lane and
//! warns). Only then, before the core is spawned, does a [`MountCommissionRebuild`] rebuild a mount whose bar is the
//! rate — the A-S maker's break-even floor, the xEMM round trip — from its own engine's schedule
//! ([`EngineCommissions`]). Nothing here does I/O: the rate was read with the engine, so the node's startup
//! order is the one it was. A paper account has no venue account to report a rate: its engine holds
//! the static lane, and so does every mount on it.

use vike_model::CommissionSchedule;
use vike_model::accounts::account_keys::AccountLabel;

/// Every engine of one assembly with the commission schedule it resolved, by route key.
pub struct EngineCommissions(
    Vec<(vike_model::accounts::account_keys::AccountRef, Option<CommissionSchedule>)>,
);

impl EngineCommissions {
    /// The engines' resolved schedules, read off [`vike_execution::Engine::commission_schedule`].
    pub(super) fn of_engines<'a, C: vike_execution::ExecutionClient + 'a>(
        engines: impl Iterator<Item = &'a vike_execution::Engine<C>>,
    ) -> Self {
        EngineCommissions(engines.map(|e| (e.route_key, e.commission_schedule)).collect())
    }

    /// The commission schedule the engine of `account` on `venue` resolved (an absent account is the
    /// venue's default one): the account's reported rate when its venue reported one, else the static
    /// lane. `None` when no engine of that account runs here.
    #[must_use]
    pub fn of(&self, venue: &str, account: Option<&AccountLabel>) -> Option<CommissionSchedule> {
        // the asked account typed once; a venue word this build does not know names no engine here
        let venue = vike_model::Venue::from_word(venue)?;
        let key = vike_model::accounts::account_keys::AccountRef {
            venue,
            label: account.copied().unwrap_or(AccountLabel::Default),
        };
        self.0.iter().find(|(k, _)| *k == key).and_then(|(_, commission)| *commission)
    }
}

/// What rebuilds a strategy mount from [`EngineCommissions`]: called once, after every engine is built and
/// before the core is spawned, with the core's config to change in place. It may replace a mount's
/// STRATEGY; the mounts themselves (venue, symbol, account) were already judged against the engines.
pub type MountCommissionRebuild<'a> =
    Box<dyn FnOnce(&EngineCommissions, &mut vike_core::CoreConfig) + 'a>;
