//! vike-tradehub-core — the GENERIC venue mount: the fold every venue's `Engine` is built
//! through, with no venue named in it
//! (docs/decisions/0096-each-bridge-mounts-itself-behind-one-contract.md).
//!
//! [`make_engine`] is the one entry point. Handed a [`VenueBackend`] and the [`ArmingTable`] it
//! answered ([`AdapterEnv::backend`], [`AdapterEnv::table`]; [`RuntimeConfig::backend`] for
//! [`assemble_runtime`]), it runs, in order:
//!
//! ⚠ **An account runs at the tier its active row states, or it does not run**
//! (`docs/decisions/0156-an-account-runs-at-its-tier-or-not-at-all-and-accounttier-is-the-one-tier-type.md`).
//! Every outcome but a `paper` row on the paper simulator and a `demo`/`live` row armed at exactly
//! that tier is NOT RUNNING ([`ArmingNotRunning`]): no engine, its `ArmingBlock` as the reason, and never
//! a paper engine in its place.
//!
//! 1. **The account's tier** (the `account` table's `tier` while the row is `active`,
//!    `crates/vike-config/src/account_arming.rs`'s `account_tier`), consulted FIRST: no row, an inactive row
//!    or two active non-paper tiers do not run, and a `paper` tier returns the paper simulator —
//!    each having loaded no credential and opened no socket. For binance, bybit, okx and
//!    hyperliquid the tier also CHOOSES the network (decision 0095), each bridge deciding for
//!    itself; it reaches a bridge as `AdapterInputs::tier`, the account's `vike_model::AccountTier`.
//! 2. **The arming probe** — the bridge's `VenueAdapter::resolve`, PURE, behind two generic
//!    preconditions (a labelled account on a venue that addresses no named account; a `paper`
//!    tier), and the no-downgrade rule: a `live` account whose bridge could bind only demo does not
//!    run. The backend answers it ONCE per assembly as the [`ArmingTable`]; `vike-backend venues`
//!    reads the same table, so projection and mount agree.
//! 3. **The pre-connect budget refusal** for a venue the table calls armed.
//! 4. **The process-exclusive claim**, for a venue whose declaration names one
//!    (`crates/vike-gatewayhub/src/trade/adapters/exclusive.rs`'s `holder` and `claim`; dukascopy's
//!    JForex sidecar), kept only when the bridge's mount comes back `Live`.
//! 5. **The bridge's `VenueAdapter::start` ([`VenueBackend::start_adapter`]), and the fold of its
//!    outcome**: the symbol and leg grids, contract size and margin mode, operator budget and
//!    universal defaults, exposure and equity narrowing, commission schedule, the identity record at the
//!    tier the credentials bound, the engine at the account's tier — and NOT RUNNING whenever the
//!    bridge declines. An arm whose probe said it sends no order (`ArmingHeldBelowLive::OrdersHeld`) keeps
//!    its bound tier and has its client wrapped so no order reaches it
//!    (`crates/vike-gatewayhub/src/trade/adapters/orders_held.rs`'s `hold_orders`).
//!
//! A venue this build does not compile (`vike_model::VenueAdapterDeclarationView::adapter_present`
//! false) runs no `demo`/`live`
//! account and answers the generic facts of
//! `crates/vike-gatewayhub/src/trade/adapters/registry.rs`'s `ABSENT_CLOCK`; an unknown id runs none
//! either. A `paper` account of either runs the simulator.
//!
//! ⚠ **This crate names no bridge type.** Every module that needs a `VenueAdapter` trait object or a
//! credential value moved into the gatewayhub (wave 2, W9b: `crates/vike-gatewayhub/src/trade/adapters/`,
//! the lane `TradeLaneBridge`); this crate reads the [`ArmingTable`] and drives the [`VenueBackend`] port, and
//! `crates/vike-tradehub-core/tests/source_gates/keep_half_names_no_bridge.rs` holds that line.
//!
//! ⚠ **This crate names no venue, and two gates hold it.** At layer 35 an edge to a bridge (40/41)
//! points up (`crates/vike-ops/tests/architecture/layer_gate.rs`), and
//! `crates/vike-tradehub-core/tests/source_gates/adapter_names_no_venue_gate.rs` refuses a `vike_model::VENUES` id as
//! a string literal anywhere in this crate's non-test source. A venue's facts live in its bridge's
//! `VenueAdapterDeclaration`; its roster tests run in `vike-gatewayhub`, which holds the registry.
//!
//! Settings: [`make_engine`] takes a [`AdapterPolicy`] in its [`AdapterEnv`] — the projection of
//! `vike_config::Policy` this mount APPLIES, plus the account table and venue settings the
//! composition root read. This crate never reads `std::env` for it; `None` runs no account.
//!
//! Startup safety: [`preflight`] is the pure go/no-go gate and [`startup`] its real-probe wiring,
//! run once by [`assemble_runtime`] — the clock leg over each row's declared clock, the credential leg
//! over each row's `credential_probe`.
//!
//! # The runtime assembly and the strategy mounts
//!
//! The run/composition layer on the fold (the former `vike-run`,
//! docs/decisions/0098-vike-run-merges-into-vike-mount.md):
//!
//! - [`assemble_runtime`] (`src/node.rs`): one engine per wired market ([`wired_markets`],
//!   [`RuntimeMarket`]) through [`make_engine_accounts`], mounted in table order and held in
//!   engine-rank order; the reconcile legs, the single-writer core, the live-event forwarder; the
//!   pre-assembly armed set ([`armed_live_venues`]) the live-account locks are claimed from; the
//!   `venue_mounted` journal records.
//! - The strategy mounts (`src/run.rs`): any strategy on the live core, over the paper exchange
//!   ([`build_paper_strategy_core_with`], …) or over [`assemble_runtime`] ([`build_live_strategy_core`],
//!   …), each on its strategy-free [`MountPlacement`]; a live mount may be rebuilt at its account's commission
//!   rate ([`CommissionRearm`]). No strategy is named here: the A-S maker is built by its caller.
//! - The cross-exchange maker mount (`src/xemm.rs`, [`build_paper_xemm_core`],
//!   [`build_live_xemm_core`]); the maker too is built by its caller and handed in.
//! - The host-side drivers over the core's handle (they came in from `vike-core`, wave 5 P6a):
//!   [`CoreLaneSink`] (`src/core_sink.rs`, a feed's `DataClientSink` onto the core's ingest lanes),
//!   [`spawn_reconcile`] with [`ReconcileManager`], [`ReconcileDriver`] and [`ReconcileLeg`] (`src/reconcile_manager.rs`,
//!   the reconcile fetch thread) and [`journal_view_from_store`] (`src/journal_view.rs`, the
//!   reconcile cross-check's third leg).
//!
//! None of it names a venue: the wired markets are rows [`wired_markets`] derives from `vike_model`'s
//! `VENUE_WIRING` and the arming table the backend answers.

#![warn(unreachable_pub)]

use vike_model::accounts::account_keys::AccountLabel;

use arming::{
    LeverageVerdict, account_event_sender, account_leverage, account_max_exposure,
    account_start_leverage, contract_value_grid, judge_account_leverage,
    live_twin_must_hold_its_leverage, live_twin_not_started, report_unaddressable_accounts,
};
use budget::{BUDGET_EXAMPLES, arm_universal_defaults, merge_operator_budget};
use paper_fallback::{
    paper_contract_value_grid, paper_engine, report_halt_admit, report_halt_admit_armed,
    report_not_running, report_table_decision,
};

mod arming;
mod backend;
mod budget;
mod engine;
mod error;
// The runtime mounts' record, `runtime_mounts.json` (from vike-core, 2026-12-28): named by its path, like `preflight`.
pub mod mount_topology;
// The ownership file, `order_owners.jsonl` (from vike-core, 2026-12-28): named by its path, like `mount_topology`.
pub mod order_owners;
mod paper_fallback;
// What a paper book takes from the run part's `[exchange]` and its strategies' costs (decision 0327): the ONE rule
// both paper paths price and cap a book by. Named at this root.
mod paper_terms;
pub mod policy;
pub mod preflight;
mod profile_apply;
pub mod startup;
pub mod symbol_grid;

pub use arming::{
    cash_account_refusal, margin_mode_grid, quote_conversion_tier_refusal,
    resolve_commission_schedule, shared_book_ceiling_note, shared_books_for,
    stopped_by_the_live_switch, symbol_for_account, unaddressable_accounts_message,
    unaddressable_accounts_text, venue_account_arming, venue_arming, venue_would_go_live,
};
/// The venue PORT and the values that cross it (see `backend.rs`'s module doc): crate-root
/// vocabulary, because every composition root names them.
pub use backend::{
    AdapterBind, AdapterStartQuery, ArmingRow, ArmingTable, PreflightPlan, PreflightQuery,
    VenueAdapterIdentityRecord, VenueBackend, VenueBackendError, VenueBackendPaper,
};
/// The venue-port double (`test-support` only: a default build never compiles it).
#[cfg(any(test, feature = "test-support"))]
pub use backend::{VenueBackendScript, VenueBackendScriptCall};
pub use budget::require_live_risk_budget;
pub use engine::{
    AdapterEnv, EngineAccounts, EngineAndReconcile, accounts_to_run, foreign_mount_money,
    make_engine, make_engine_accounts, make_engine_for_account, make_engine_with_legs,
    unanchorable_mount,
};
pub use error::{
    ArmingNotRunning, EngineError, RefusalTradehubCoreMount, RefusalTradehubCoreMountId,
};
pub use paper_terms::{PaperBookTerms, paper_account_of};
pub use policy::AdapterPolicy;
pub use profile_apply::{
    ConfirmGraceHazard, GuardsReport, apply_guards_and_sinks, initial_trading_state_to_send,
    journal_config_from, restored_trading_states, send_initial_trading_state, tune_journal,
};
// The arming ROW `venue_arming` returns is `vike_config::ArmingAccount`, named at that path by every caller and
// not re-exported here (one name, the owner's "do all 10" of 2026-11-22), as the tier (`vike_model::AccountTier`,
// decision 0129) and the block (`vike_model::ArmingBlock`) are not.

// ⚠ The HALT sentinel path has ONE name, `vike_boot::halt::X` (it lives below both daemons); nothing
// re-exports its items at the crate root.

// ---- the runtime assembly and the strategy mounts ----
// The modules are PRIVATE and their public items re-exported here, so each has exactly one public
// name (`vike_tradehub_core::X`).
// What a root owes a new core's trading status, said from one place: orders held, first passes owed, the HALT
// sentinel's mirror (decision 0305).
mod core_sink;
mod core_status;
mod journal_view;
mod node;
mod reconcile_manager;
pub mod remote_strategy;
mod run;
mod xemm;

pub use core_sink::CoreLaneSink;
pub use journal_view::journal_view_from_store;
pub use node::{
    EngineCommissions, HotAccountReconcile, HotAccountStart, HotAccountStop, HotAccounts,
    MountCommissionRebuild, MountRoute, RuntimeAssembly, RuntimeConfig, RuntimeError,
    RuntimeMarket, account_symbols_for, armed_live_venues, assemble_runtime,
    assemble_runtime_armed, assemble_runtime_armed_with_preflight, assemble_runtime_with_preflight,
    journal_venue_mounts, refuse_unarmed_live_venues, runnable_accounts, wired_markets,
};
pub use reconcile_manager::{
    FIRST_BALANCE_BOUND, ReconcileConfig, ReconcileDriver, ReconcileFirstBalance, ReconcileHealth,
    ReconcileHealthProbe, ReconcileLeg, ReconcileLegChange, ReconcileManager, await_first_balances,
    spawn_reconcile, wait_for_first_balances,
};
pub use run::{
    CommissionRearm, MountBuild, MountMultiCore, MountMultiFills, MountPlacement, PAPER_SEED_CASH,
    StrategyCoreLive, StrategyCorePaper, StrategyCorePaperConfig, StrategyCorePaperHalt,
    StrategyHosted, TickBarSynthesizer, TickSink, build_live_multi_strategy_core,
    build_live_multi_strategy_core_armed, build_live_strategy_core,
    build_live_strategy_core_with_preflight, build_paper_multi_strategy_core_with,
    build_paper_strategy_core_with, commission_rearm_mounts, commission_round_trip_maker_for,
    engine_seed,
};
pub use xemm::{
    XemmConfigError, XemmCoreError, XemmCoreLive, XemmCorePaper, build_live_xemm_core,
    build_paper_xemm_core, build_paper_xemm_core_with, validate_xemm_mount, xemm_mount,
    xemm_params,
};

#[cfg(test)]
mod commission_schedule_tests;

#[cfg(test)]
mod account_event_lane_tests;

/// The venue-client double only this crate's unit tests use (`DetachProbe`).
#[cfg(test)]
mod testutil;

/// The one kept-row world this crate's tests hold (`test_kept_rows::hold`): a symbol's commission is its kept row's.
#[cfg(test)]
mod test_kept_rows;

/// The account-row, arming-table, preflight and risk-budget fixtures, the venue-client doubles and the arming
/// parity matrix this crate's unit tests and the tradehub's and the gatewayhub's test binaries share (test
/// builds and `test-support` only: a default build never compiles it).
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
