//! The venue-mount contract fold's tests: planted venues and start helpers, one child per concern.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use vike_bridge_core::venue_adapter::{
    AdapterInputs, AdapterOutcome, AdapterRequest, ArmingHeldBelowLive, ArmingNotRunningCause,
    ArmingResolution, BookConfirmed, BookIdentityRule, ProcessExclusive, VenueAdapter,
    VenueAdapterDeclaration, VenueAdapterExecutionOutcome, VenueAdapterExecutionRunning,
};
use vike_bridge_core::venue_adapter_fixture::{PLANTED_DECLARATION, PlantedAdapter};
use vike_model::ArmingBlock;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{AccountTier, GridSource};

use crate::trade::adapters::registry::VenueAdapterRow;
use crate::trade::adapters::testutil::{rig, snapshot_of};
use vike_tradehub_core::test_support::doubles::{EmptyReconcile, NoopClient};
use vike_tradehub_core::test_support::risk::budget;

/// Every `held_by_another` text a planted exclusive row rendered, so a test can see the refusal the
/// fold logged — and the holder it named.
static HELD_BY_ANOTHER: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn grid(tick: f64) -> vike_model::SymbolProperties {
    vike_model::SymbolProperties {
        tick_size: tick,
        step_size: 0.001,
        min_qty: 0.001,
        max_qty: 1_000_000.0,
        min_notional: 1.0,
        ..Default::default()
    }
}

/// A planted venue: its resolution, whether an armed start goes live, and counters.
struct Planted {
    venue: vike_model::Venue,
    resolution: ArmingResolution,
    live: bool,
    addresses_accounts: bool,
    exclusive: bool,
    /// The exclusive resource's name (REQUIRED on an exclusive row). The claim set is
    /// process-global, keyed on the resource and shared by every test in this binary, so each
    /// exclusive row names its OWN resource and probes by it; two share one only where a test
    /// says so.
    resource: Option<&'static str>,
    /// Whether the bound client panics in `submit` (the bridge-panic path).
    client_panics: bool,
    resolves: AtomicUsize,
    mounts: AtomicUsize,
    saw_trigger: AtomicBool,
}

impl Planted {
    const fn new(venue: vike_model::Venue, resolution: ArmingResolution, live: bool) -> Self {
        Planted {
            venue,
            resolution,
            live,
            addresses_accounts: true,
            exclusive: false,
            resource: None,
            client_panics: false,
            resolves: AtomicUsize::new(0),
            mounts: AtomicUsize::new(0),
            saw_trigger: AtomicBool::new(false),
        }
    }
}

impl VenueAdapter for Planted {
    fn venue(&self) -> vike_model::Venue {
        self.venue
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration {
            addresses_accounts: self.addresses_accounts,
            process_exclusive: self.exclusive.then(|| ProcessExclusive {
                resource: self.resource.expect("an exclusive planted row names its own resource"),
                held_by_another: |label, holder| {
                    let text = format!("{label} yields to {holder}");
                    HELD_BY_ANOTHER.lock().expect("the planted log").push(text.clone());
                    text
                },
                already_claimed: |label| format!("{label}: already claimed"),
            }),
            grid_source: GridSource::InHand,
            ..PLANTED_DECLARATION
        }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        self.resolves.fetch_add(1, Ordering::SeqCst);
        self.resolution
    }
    fn start(&self, req: AdapterRequest<'_>) -> AdapterOutcome {
        self.mounts.fetch_add(1, Ordering::SeqCst);
        self.saw_trigger.store(req.reconcile_trigger.is_some(), Ordering::SeqCst);
        match self.resolve(&req.inputs) {
            ArmingResolution::Armed { tier, .. } if self.live => AdapterOutcome {
                exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
                    client: if self.client_panics {
                        Box::new(crate::trade::adapters::testutil::PanickingClient)
                    } else {
                        Box::new(NoopClient)
                    },
                    bound_tier: tier,
                    grid: Some(grid(0.5)),
                    contract_value: Some(vike_model::ContractValue::linear(2.0)),
                    margin_mode: Some(vike_model::MarginMode::Isolated),
                    leg_grids: vec![("ETHUSDT".to_string(), grid(0.01))],
                }),
                reconcile: None,
                identity: None,
            },
            _ => AdapterOutcome::paper(),
        }
    }
}

/// A policy whose `account` table holds ONE active row: `venue`'s DEFAULT account at `tier`.
fn policy(venue: &str, tier: AccountTier) -> vike_tradehub_core::AdapterPolicy {
    vike_tradehub_core::AdapterPolicy::default().with_account(venue, &AccountLabel::Default, tier)
}

/// `vike_tradehub_core::make_engine` with no variables, reconcile off, no trigger and no properties recorder,
/// so a call site spells only what it varies. The caller owns the channel and live set: several
/// tests share them across starts and assert on the set afterwards.
fn start_one(
    registry: &'static [VenueAdapterRow],
    venue: &str,
    symbol: &str,
    tx: &vike_execution::EventSender,
    live: &mut HashSet<vike_model::accounts::account_keys::AccountRef>,
    risk: Option<&vike_model::ProfileRisk>,
    policy: Option<&vike_tradehub_core::AdapterPolicy>,
) -> Result<vike_tradehub_core::EngineAndReconcile, vike_tradehub_core::EngineError> {
    let vars = HashMap::new();
    let rig = rig(registry, &vars, policy);
    let mut env = rig.env(tx, live);
    env.risk_profile = risk;
    env.policy = policy;
    vike_tradehub_core::make_engine(&mut env, venue, symbol)
}

/// `vike_tradehub_core::make_engine_with_legs` as `outcome_fold` starts: [`start_one`]'s shape plus `legs`,
/// under [`budget`].
fn budgeted_start_with_legs(
    registry: &'static [VenueAdapterRow],
    venue: &str,
    symbol: &str,
    legs: &[String],
    tx: &vike_execution::EventSender,
    live: &mut HashSet<vike_model::accounts::account_keys::AccountRef>,
    policy: Option<&vike_tradehub_core::AdapterPolicy>,
) -> Result<vike_tradehub_core::EngineAndReconcile, vike_tradehub_core::EngineError> {
    let (vars, risk) = (HashMap::new(), budget());
    let rig = rig(registry, &vars, policy);
    let mut env = rig.env(tx, live);
    env.risk_profile = Some(&risk);
    env.policy = policy;
    vike_tradehub_core::make_engine_with_legs(&mut env, venue, symbol, legs)
}

/// The account a start reported as NOT RUNNING (decision 0156), or a panic naming what came back
/// instead — an engine (a paper one standing in included) or another refusal.
fn not_running(
    result: Result<vike_tradehub_core::EngineAndReconcile, vike_tradehub_core::EngineError>,
) -> vike_tradehub_core::ArmingNotRunning {
    vike_tradehub_core::test_support::rig::not_running("the planted venue", result)
}

#[cfg(test)]
mod account_grids;
#[cfg(test)]
mod arming;
#[cfg(test)]
mod budget_and_reconcile;
#[cfg(test)]
mod claim_cycle;
#[cfg(test)]
mod demo_tier;
#[cfg(test)]
mod exclusive;
#[cfg(test)]
mod leg_grids;
#[cfg(test)]
mod orders_held;
#[cfg(test)]
mod outcome_fold;
#[cfg(test)]
mod process_facts;
#[cfg(test)]
mod refreshed;
