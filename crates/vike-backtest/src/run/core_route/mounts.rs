//! **What a run on the core mounts**: one `vike_core::Mount` for the profile's one `[strategy]`, or one for each
//! `[[mounts]]` in list order, each built for the core (`crate::run::profile::ProfileStrategy::build_core`, before
//! anything is read: [`strategies_of`], the bar lane's one build of a run on the core) and mounted on its first slot
//! with the rest of its slots declared as its legs, on the run's one venue, as the simulator hears them: the one
//! strategy every slot of the run, a portfolio mount its own slots alone. Each mount's warmup is its strategy's own
//! raised to the run's `data.warmup` (`super::warmup_floor::StrategyWarmupFloor`), the floor the simulator's gate
//! takes (`vike_simulator::StrategyEngineConfig::warmup`).
//!
//! A mount's id is the core's derived `{venue}__{symbol}__{interval}` (`vike_model::mount_id_with`);
//! two mounts of a portfolio on one first slot would share it, which the core refuses, so a second such mount names
//! its place in the list as its controller id.

use vike_core::{LiveBroker, Mount, MountLeg};
use vike_model::mount_id_with;
use vike_model::{MountId, Strategy, Venue};

use super::warmup_floor::StrategyWarmupFloor;
use crate::HarnessError;
use crate::run::profile::{EventsEngine, ProfileBacktest};
use crate::run::refusals::RefusalBacktestProfile;

/// The run's strategies built for the core, in mount order: its one `[strategy]`, or each `[[mounts]]`'; `events` is
/// the `run.events` word a strategy with no core build is refused under.
#[expect(clippy::type_complexity)] // `vike_core::Mount::strategy`'s type, one a mount
pub(crate) fn strategies_of(
    profile: &ProfileBacktest,
    events: EventsEngine,
) -> Result<Vec<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>>, HarnessError> {
    if !profile.is_portfolio() {
        return Ok(vec![profile.one_strategy()?.build_core(events)?]);
    }
    profile.mounts.iter().map(|m| m.strategy.build_core(events)).collect()
}

/// The run's mounts on `venue` at `interval` over its `slots` (in the order the run files them), in dispatch
/// order, each running its strategy of `strategies` ([`strategies_of`]) with its warmup raised to `warmup`
/// (`data.warmup`, `super::warmup_floor::StrategyWarmupFloor::floored`): the module doc.
pub(super) fn mounts_of(
    profile: &ProfileBacktest,
    venue: Venue,
    interval: &str,
    slots: &[String],
    strategies: Vec<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>>,
    warmup: Option<usize>,
) -> Result<Vec<Mount>, HarnessError> {
    let planned: Vec<&[String]> = if profile.is_portfolio() {
        profile.mounts.iter().map(|m| m.symbols.as_slice()).collect()
    } else {
        vec![slots]
    };
    let mut mounts: Vec<Mount> = Vec::with_capacity(planned.len());
    for (at, (symbols, strategy)) in planned.into_iter().zip(strategies).enumerate() {
        // the profile's load refuses this already (`mount_refusals`); a mount left out would shift every row after it
        let Some((symbol, legs)) = symbols.split_first() else {
            return Err(RefusalBacktestProfile::MountsSymbolsEmpty { i: at }.into());
        };
        let shared = mounts.iter().any(|m| m.symbol == *symbol);
        let controller_id = shared.then(|| {
            let derived = mount_id_with(None, venue.word(), symbol, interval);
            format!("{derived}__mount{at}")
        });
        mounts.push(Mount {
            venue,
            symbol: symbol.clone(),
            interval: interval.to_string(),
            account: None,
            strategy: StrategyWarmupFloor::floored(strategy, warmup).into(),
            symbols: legs.iter().map(MountLeg::same_venue).collect(),
            underlying_symbol: None,
            controller_id,
            order_client_id_code: None,
        });
    }
    Ok(mounts)
}

/// `mount`'s id, as the core derives it.
pub(super) fn mount_id(mount: &Mount) -> MountId {
    let controller_id = mount.controller_id.as_deref();
    MountId::new(&mount_id_with(controller_id, mount.venue.word(), &mount.symbol, &mount.interval))
}
