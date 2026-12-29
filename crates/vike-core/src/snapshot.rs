//! Building the snapshot the core publishes to its readers via arc-swap.
//!
//! The snapshot TYPES (`vike_execution::CoreSnapshot`, its `Portfolio`, `VenueBlock` and row views) are
//! vike-execution's read model; this module is the one place that FILLS one from the core's engines:
//! [`build`], plus the account-set digest [`accounts_epoch_of`] it stamps.
//!
//! A reader is a LOSSY DOWNSTREAM OBSERVER (plan §1): it loads the latest snapshot and can never
//! back-pressure the core. Snapshots are built on a dirty flag: coalesced to a ≥16 ms interval
//! while the core is busy, AND on every idle transition (see
//! `crates/vike-core/src/runtime/cold/publish.rs`'s `publish_guarded`). On a sporadic feed that is
//! once per event, so the build cost IS on the per-event hot path: it lands inside the gated core
//! hop, and the `snapshot-build-*` labels of the latency harness measure it alone. A change of prices
//! alone publishes on the ≥16 ms cadence instead («do», 2026-12-16), and only for a pair whose
//! price moves a figure published here (`crates/vike-core/src/runtime/cold/tick_rows.rs`'s `PricedPairs`).

mod build;
mod order_window;

pub(crate) use build::{AccountsEpochCache, build_published, margin_on};
pub use build::{EngineEpochKey, EpochKey, accounts_epoch_of, build};
pub use order_window::{ENDED_ORDER_PUBLISH_MS, OrderWindows};

#[cfg(test)]
mod snapshot_tests;

/// **STAGE 0 of the account-routing seam** — the additive `VenueBlock::{account, route_key}` and
/// `CoreSnapshot::accounts_epoch`
/// (`docs/superpowers/specs/2026-09-13-the-wire-names-an-account-from-the-misroute.md` §7.1, §6.3).
///
/// The claim these tests exist for is **"a single-account node is byte-identical"**, which is the
/// whole of what makes Stage 0 safe to stop at. It is asserted as a FROZEN BASELINE rather than as
/// a behavioural property, for the reason `runtime::mount_account_tests`'
/// `an_account_less_mount_is_the_single_account_core_unchanged` states: *"unchanged" is the claim,
/// and a behavioural test can only ever check the properties somebody thought to name.*
#[cfg(test)]
mod account_fields_tests;

#[cfg(test)]
use vike_execution::{
    BalanceMode, CoreSnapshot, Engine, MountView, MountViewKind, OrderHeldView, PriceBoardConfig,
    ReconcileBlock, VenueBlock,
};
