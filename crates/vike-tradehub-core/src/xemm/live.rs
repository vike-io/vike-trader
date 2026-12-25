//! The LIVE cross-exchange mount: the maker folded into the wired-market runtime's core.

#[cfg(doc)]
use vike_core::CoreConfig;
use vike_core::LiveBroker;
use vike_model::{Strategy, XemmParams};

#[cfg(doc)]
use super::build_paper_xemm_core;
use super::{XemmConfigError, validate_xemm_mount};
use crate::node::{
    EngineCommissions, MountCommissionRebuild, RuntimeAssembly, RuntimeConfig, RuntimeError,
    assemble_runtime_armed,
};
use crate::run::{MountBuild, MountPlacement};

/// The spawned LIVE cross-exchange mount: the wired-market [`RuntimeAssembly`] with the caller's
/// cross-exchange maker folded into its [`CoreConfig::strategy`].
pub struct XemmCoreLive {
    pub runtime: RuntimeAssembly,
}

/// Why a live start failed: a configuration refusal, or the runtime's own fault.
#[derive(Debug)]
pub enum XemmCoreError {
    Config(XemmConfigError),
    Runtime(RuntimeError),
}

impl std::fmt::Display for XemmCoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XemmCoreError::Config(e) => write!(f, "{e}"),
            XemmCoreError::Runtime(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for XemmCoreError {}

/// The LIVE twin of [`build_paper_xemm_core`], on the REAL `assemble_runtime` core. Validated against
/// [`crate::ArmingTable::wired_markets`] over `runtime_config.backend`'s table, so an unwired or wrong-symbol taker venue
/// is a STARTUP error. Spawns NO feed (module doc: the caller wires three).
///
/// The round-trip commission the maker backs its quotes off by is the two ACCOUNTS' resolved rates
/// ([`xemm_commission_arm`]): what each venue reported at the start, else its static lane, which is what
/// [`validate_xemm_mount`] priced the mount at.
///
/// The maker is the CALLER's (no library builds a strategy): `maker` is handed the mount, `params`
/// and a round trip, once at the static commission once the mount validates and again from the commission arm
/// when the accounts' rates move it.
pub fn build_live_xemm_core(
    spec: &MountPlacement,
    params: &XemmParams,
    mut runtime_config: RuntimeConfig,
    maker: impl Fn(
        &MountPlacement,
        &XemmParams,
        f64,
    ) -> Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>
    + 'static,
) -> Result<XemmCoreLive, XemmCoreError> {
    // The wired markets THIS backend mounts: the table's, not the wiring table's alone, so a taker
    // venue whose bridge the build lacks is a startup error rather than a silent paper hedge.
    let table = runtime_config
        .backend
        .arming_table()
        .map_err(|e| XemmCoreError::Runtime(crate::RuntimeError::Backend(e)))?;
    let wired = table.wired_markets();
    let total_commission = validate_xemm_mount(
        spec,
        params,
        Some((wired.as_slice(), &runtime_config.policy.accounts)),
    )
    .map_err(XemmCoreError::Config)?;
    let strategy = maker(spec, params, total_commission);
    let core = &mut runtime_config.core_config;
    spec.name_strategy_file(&mut core.mount_strategy_files, &mut core.mount_fills_at_close);
    runtime_config.core_config.strategy =
        Some(MountBuild { strategy: strategy.into(), spec: spec.clone() }.into_mount());
    let arm = xemm_commission_arm(spec.clone(), *params, total_commission, maker);
    Ok(XemmCoreLive {
        runtime: assemble_runtime_armed(runtime_config, arm).map_err(XemmCoreError::Runtime)?,
    })
}

/// The [`MountCommissionRebuild`] that rebuilds the xEMM maker (through `maker`) at the round trip of its two
/// accounts' resolved schedules (maker venue's maker leg on its default account, taker venue's taker leg
/// on the account the hedge leg names, its default when it names none). The maker
/// keeps the `static_commission` it was built at, with a `warn`, when either engine is absent or the
/// resolved shapes have no flat fraction; it is rebuilt only when the commission moves.
fn xemm_commission_arm(
    spec: MountPlacement,
    params: XemmParams,
    static_commission: f64,
    maker: impl Fn(
        &MountPlacement,
        &XemmParams,
        f64,
    ) -> Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>
    + 'static,
) -> MountCommissionRebuild<'static> {
    Box::new(move |commissions: &EngineCommissions, core: &mut vike_core::CoreConfig| {
        let taker_venue = spec.legs[0].venue.unwrap_or(spec.venue).word();
        // The hedge's rate is its OWN account's, the one its leg names (decision 0293).
        let resolved = commissions
            .of(spec.venue.word(), None)
            .zip(commissions.of(taker_venue, spec.legs[0].account.as_ref()));
        let commission =
            resolved.and_then(|(m, t)| vike_model::xemm_round_trip_commission(m, t, false));
        let Some(commission) = commission else {
            tracing::warn!(
                maker = %spec.venue,
                taker = %taker_venue,
                ?resolved,
                "xEMM round-trip commission kept at the static commission lanes: the accounts' commission rates are absent \
                 or have no flat fraction of price"
            );
            return;
        };
        if commission == static_commission {
            return;
        }
        tracing::info!(
            maker = %spec.venue,
            taker = %taker_venue,
            round_trip_commission_bps = commission * 1e4,
            "xEMM round-trip commission ARMED from the accounts' own commission rates"
        );
        if let Some(mount) = core.strategy.as_mut() {
            mount.strategy = maker(&spec, &params, commission).into();
        }
    })
}
