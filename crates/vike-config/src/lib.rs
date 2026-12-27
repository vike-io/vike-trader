//! `vike-config` — the TYPED settings model and its layered loader.
//!
//! Every setting a process can be told lives in one of FOUR types, split by AUTHORITY — who may
//! change a value, and from where — not by subsystem (`docs/decisions/0005-settings-split-by-authority.md`):
//!
//! | type | holds | overridable by |
//! |---|---|---|
//! | [`Policy`] | hard ceilings — leverage ([`Policy::leverage_max`], absent = no ceiling), order notional, account exposure, market-slippage band, dead-man, halt admission | **the settings database only** |
//! | [`Config`] | deployment — store paths, log dir, listen addresses | database, CLI |
//! | [`Preferences`] | taste + tuning — log levels, chart style, sweep threads | database, CLI |
//! | [`Flags`] | toggles — reconcile, poly exec, control surfaces, recorders; each with an OWNER and a REVIEW DATE ([`FLAG_REGISTRY`]) | database, CLI |
//!
//! and one order, applied to all of them. `docs/decisions/0086-settings-live-only-in-the-database.md`:
//! settings live ONLY as rows in `<project>/settings/db/vike.db`, and
//! `docs/decisions/0111-no-setting-lives-in-the-environment-or-a-toml-file.md`: no setting is read
//! from the process environment:
//!
//! ```text
//! code defaults -> the settings database's rows -> CLI
//! ```
//!
//! A key with no row is not an error: the compiled-in default stands, and `load(None)` is the pure
//! code-default answer. A variable that used to set a key is REFUSED at startup by
//! [`refuse_removed_env`], naming the row that replaced it. [`PRECEDENCE`] is the table
//! `vike-trader config show` prints its header from, and `crates/vike-config/tests/layers_are_reachable.rs`
//! pins it to the layers that exist, and `crates/vike-trader/tests/cli_verbs/settings_layers_reachable.rs` proves each
//! one takes effect through the shipped binary.
//!
//! ## What the compiler enforces
//!
//! **[`Policy`] has no `apply_cli` — not on the type, not on any trait it implements.** Overriding a
//! ceiling from the command line is *unrepresentable*, not discouraged: `settings.policy.apply_cli(&cli)`
//! is a compile error. [`CliOverride`] is a sealed trait implemented by exactly the other three
//! types, so the table above cannot be widened from outside this crate either.
//!
//! A ceiling you can override from outside the settings database is not a ceiling. The failure mode
//! is silent — a stale systemd unit or an inherited shell raises the limit with no row changed, no
//! diff, no review, and a run that looks completely normal — so the class is removed rather than
//! documented. [`mod@layers`] carries the full argument.
//!
//! ## What the loader refuses to be quiet about
//!
//! - **Unknown keys are rejected BY NAME** (`deny_unknown_fields` on every patch struct). A typo'd
//!   setting that silently does nothing is worse than an error — the operator sets a ceiling,
//!   sees no complaint, and does not have it.
//! - ⚠ **…and `deny_unknown_fields` does NOT reach inside a MAP.** It governs a struct's FIELD
//!   names; serde treats a map's keys as data. `Policy` therefore carries no map at all:
//!   a venue- or account-keyed fact is a row of its own table (the `account` table), not a
//!   settings key. A value type that is an ENUM gets its refusal from serde for
//!   free; a KEY space never does.
//! - **Every error names where it came from and the KEY.** `"invalid config"` is useless;
//!   ``"settings database (section `policy`): market_slippage = 0.9 exceeds the allowed maximum
//!   0.05"`` is the bar. See [`ConfigError`].
//! - **A key that was REMOVED is refused by name, not ignored** — [`PolicyPatch::max_total_exposure`],
//!   [`PolicyPatch::rate`] and [`PreferencesPatch::rate_utilization`] are tombstones whose errors say
//!   where the concept lives now, [`refuse_removed_env`] is the same rule for variables
//!   ([`REMOVED_ENV`]), and [`REMOVED_PROJECT_FILE`] for the retired `<project>/vike.toml`. An
//!   operator who wrote a limit believes they have it; "unknown field" would tell them only that
//!   the key is wrong.
//! - **A setting nothing reads is worse than an unimplemented feature**, because `config show`
//!   would confirm something false. [`CONSUMPTION`] is the ratchet: one row per
//!   `config`/`preferences`/`flags` key naming the file and the read that consumes it, or a written
//!   admission that nothing does (`crates/vike-config/tests/settings_are_consumed.rs`); `Policy` has its own,
//!   older gate (`crates/vike-config/tests/policy_is_consumed.rs`) and its own SHIPPED verdict table,
//!   `consumed::POLICY_VERDICTS` (enforced / enforced by nothing). [`consumed::read_status`] is the one
//!   question every disclosure surface asks, and a key NO table carries answers `Unknown`, never "read".
//!
//! ⚠ There is currently NO policy-bounds-preference clamp. The mechanism (policy sets the bound, a
//! preference sets the value inside it) is still the taxonomy's spine, with no instance. See
//! [`mod@preferences`].
//!
//! ## Where things live
//!
//! The `pub mod` roster below is grouped by role; each module's own `//!` is its contract.
//!
//! - **The four authorities** — [`mod@policy`], [`mod@config`], [`mod@preferences`], [`mod@flags`].
//! - **Loading** — [`mod@load`] (the entry points), [`mod@source`] (the settings store as the loader
//!   takes it), [`mod@mirror`] (the database's rows applied as the one layer), [`mod@layers`] (the sealed
//!   CLI override trait), [`mod@error`], [`mod@drift`].
//! - **Arming** — [`mod@account_arming`] (which tier an account runs at, from the `account` rows: the
//!   one reader both daemons share), [`mod@venue_arming`] (one account's row; its tier vocabulary is
//!   `vike_model::AccountTier`, decision 0129), [`mod@venue_accounts`] (the shared-book rule), [`mod@arming`] (is this box armed
//!   for live, from the settings rows).
//! - **Refusals and remedies** — [`mod@refusals`] (every settings refusal's id and one text),
//!   [`mod@removed`], [`mod@remedy`] (how an operator WRITES a key), [`mod@redact`] (which names
//!   never print a value).
//! - **Reading and writing rows** — [`mod@write`] (the write planner), [`mod@provenance`] and
//!   [`mod@show`] (the two halves of `vike-trader config show`), [`mod@boot`] (the startup disclosure),
//!   [`mod@file_level`] (the one `preferences.log_file_level` row, for a root that runs no
//!   `vike_boot::boot`).
//! - **Tables a gate holds to the tree** — [`mod@ceilings`], [`mod@consumed`], [`mod@profile_risk`], and
//!   [`mod@settings`]: the registry of every environment variable the workspace reads
//!   (`settings::all_settings`), beside `CONSUMPTION` since 2026-10-12 (decision 0085's Verdict 3).
//!   It is DATA that nothing in this crate's loader consults; its two-way gate lives in
//!   `crates/vike-ops/tests/settings_secrets/settings_registry.rs`.
//!
//! ## Bounds are imported, never restated
//!
//! [`Policy::market_slippage`] is validated against [`vike_model::market_slippage`]'s
//! `MIN_MARKET_SLIPPAGE`/`MAX_MARKET_SLIPPAGE`. A second copy of a bound is the split-brain that
//! module's own doc warns about, and it is the reason `vike-model` is a dependency of an otherwise
//! self-contained crate.
//!
//! ## I/O ownership
//!
//! The settings directory is a PARAMETER. This crate never reads `std::env`, never walks for a
//! directory and never expands `~`, and the LOADER never opens the settings database (and reads no
//! environment map at all — [`refuse_removed_env`] is the one function here that takes one, to
//! REFUSE a retired variable):
//! the BINARY reads it (`vike_secrets::read_settings_in`) and hands it over as a [`StoreLayer`], and a
//! composition root gets all of that from `vike_boot::boot`. The one module that writes rows is
//! [`mod@write`], through the one-row write primitive `vike-secrets` offers. Libraries take configuration as
//! arguments, and only binaries read the process environment. `toml` survives here as the value
//! model the rows are parsed and rendered through, for a run profile's `[risk]` table
//! ([`mod@profile_risk`]) and its `[exchange]` keys' shapes ([`exchange_key_kind`]) — not as a settings source.
//!
//! The one exception is [`log_file_level`] ([`mod@file_level`]): for a batch tool that runs no
//! `vike_boot::boot` it does the binary's half itself — resolves the project through
//! `vike_secrets::project_settings_dir_for` and reads the database — but over the caller's own
//! environment map and working directory, and for that one row only.
//!
//! The history of how the layers got here (Phases 1-6 of the settings-unification program) is
//! `docs/superpowers/specs/2026-08-04-settings-unification-design.md`, and decisions 0005, 0057 and
//! 0086.
//!
//! ## Example
//!
//! ```
//! use std::collections::HashMap;
//! use vike_config::load;
//!
//! // No store: exactly the code defaults — and a warning that says so, because a process running
//! // on defaults it never chose must not be indistinguishable from one that did.
//! let settings = load(None).unwrap();
//! assert_eq!(settings.policy.leverage_max, None);
//! assert!(!settings.flags.reconcile);
//! assert_eq!(settings.warnings, vec![vike_config::NO_SETTINGS_DIRECTORY_WARNING.to_string()]);
//!
//! // A variable that used to set a flag is refused, naming the row that replaced it.
//! let env = HashMap::from([("VIKE_RECONCILE".to_string(), "1".to_string())]);
//! let refusal = vike_config::refuse_removed_env(&env).unwrap_err();
//! assert!(refusal.contains("vike-trader config set flags.reconcile true"));
//! ```

// -- the four authorities -------------------------------------------------------------------------
pub mod config;
pub mod flags;
pub mod policy;
pub mod preferences;

// -- loading: the entry points, the store, the layers, errors ------------------------------------
pub mod drift;
pub mod error;
pub mod layers;
pub mod load;
pub mod mirror;
pub mod source;

// -- arming: the arming report over the account tier (`vike_model::AccountTier`) ----------------
pub mod account_arming;
pub mod arming;
pub mod venue_accounts;
pub mod venue_arming;

// -- refusals and remedies ------------------------------------------------------------------------
pub mod redact;
pub mod refusals;
pub mod remedy;
pub mod removed;

// -- reading and writing rows ---------------------------------------------------------------------
pub mod boot;
pub mod datahub_renew;
pub mod file_level;
pub mod params_text;
pub mod provenance;
pub mod retention;
pub mod show;
pub mod tariffs;
pub mod write;

// -- tables a gate holds to the tree --------------------------------------------------------------
pub mod ceilings;
pub mod consumed;
pub mod profile_risk;
pub mod run_profile;
mod setting_value;
pub mod settings;
/// The source-gate machinery this crate's integration binaries share (`test-support` only: a default
/// build, and so every composition root, never compiles it).
#[cfg(feature = "test-support")]
pub mod test_support;

pub use arming::{
    LiveIntent, LiveIntentScope, LiveIntentVerdict, TRADEHUB_LIVE_ARMING, armed_for_live,
};
pub use boot::{BootLine, BootLineLevel, boot_lines};
pub use ceilings::{Ceiling, Site as CeilingSite, ceilings_named, shared_names};
pub use setting_value::SettingValue;
// ⚠ `DEFAULT_BACKTEST_ADDRESS` joins the crate root because BOTH sides of that wire resolve it — the
// `vike-backend backtesthub --addr` daemon that binds and the `vike-trader backtest`/`sweep`/`walkforward`
// /`study` that dial (rulings 7 and 16 of
// `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md`).
//
// ⚠ `DEFAULT_DATAHUB_ADDRESS` joins it for a GUARD rather than a dialler:
// `crates/vike-studio/src/backend/backtesthub/tests.rs`'s `no_offloading_backend_defaults_to_the_datahub`
// asserts that Studio's backend does not DEFAULT to the data daemon. A test that asked the
// question against a local copy of the address would drift with the thing it checks, so it asks
// against this authority, and that is only possible if the authority is nameable from outside.
pub use config::{Config, ConfigPatch, DEFAULT_BACKTEST_ADDRESS, DEFAULT_DATAHUB_ADDRESS};
pub use consumed::{
    CONSUMPTION, Consumer, Consumption, Reader, consumer_of, is_consumed, unconsumed_keys,
};
pub use drift::DriftedKey;
pub use error::ConfigError;
pub use file_level::{LogFileLevel, batch_config, log_file_level};
pub use flags::{
    DEAD_FLAG_KEYS, Disposition, FLAG_REGISTRY, FlagMeta, Flags, FlagsPatch, flag_meta,
};
pub use layers::{CliOverride, CliOverrides};
pub use load::{NO_SETTINGS_DIRECTORY_WARNING, Settings, load, load_with_cli, load_with_source};
pub use mirror::{
    RefusedRow, SETTING_SECTIONS, adoption_integrity, apply_rows, refused_rows, section_values,
};
pub use remedy::{UNSOUND_STORE_REPAIR, WriteRemedy};
pub use source::StoreLayer;

// `RatePolicyPatch` survives only as the parse shape of the refused `[rate]`
// tombstone (see `PolicyPatch::rate`), and is exported because `PolicyPatch` names it.
pub use policy::{
    DEADMAN_DISABLED_MS, DEFAULT_LINK_DEADMAN_GRACE_MS, LINK_DEADMAN_DISABLED_MS,
    MAX_DEADMAN_TIMEOUT_MS, MAX_LINK_DEADMAN_GRACE_MS, MIN_DEADMAN_TIMEOUT_MS,
    MIN_LINK_DEADMAN_GRACE_MS, POLICY_KEY_RENAMES, Policy, PolicyPatch,
    RECOMMENDED_DEADMAN_TIMEOUT_MS, RatePolicyPatch,
};
pub use preferences::{Preferences, PreferencesPatch};
pub use profile_risk::{
    RISK_KEY_BOUNDS, RiskKeyKind, RiskKeyRefusal, ceiling_for, check_risk_key, missing_keys,
    risk_key_bounds, risk_key_kind, unknown_rows,
};
pub use provenance::{
    Description, Layer, Origin, PRECEDENCE, ResolvedSetting, SettingKey, describe,
    describe_with_source, effective_value, precedence_line,
};

pub use redact::{is_secret, is_secret_key};
pub use removed::{
    EmptyMeaning, REMOVED_ENV, REMOVED_PROJECT_FILE, RemovedFileProbe, RemovedSetting, ValueMap,
    refuse_removed_env,
};
pub use run_profile::{ProfileRun, exchange_key_kind, fold_command, rows_to_run_profile};
pub use show::{SettingsShowRow, file_rows, resolve_file_row};
pub use venue_accounts::{
    BookArmed, BookShared, BookSharedReport, SHARED_BOOK_REPORT_CAP, shared_book_report,
    shared_books,
};
pub use venue_arming::ArmingAccount;
pub use write::{
    LockBudget, RowPlanError, SettingsSection, refuse_credential_key, unset_setting_row,
    write_setting_row,
};
