//! [`AdapterPolicy`]: the projection of [`vike_config::Policy`] that the venue mount actually
//! CONSUMES, the edge where the typed settings system reaches a venue mount.
//!
//! ## Why a projection and not `Option<&Policy>` straight through
//! "Wired" must be readable at the seam: a reader seeing `policy.leverage_max` inside
//! [`crate::make_engine`] would assume it is enforced there, and it is not. The struct names
//! exactly what the mount applies; the `From` impl names, with its reason, every field it drops.
//! **No count is written here** (one once was, and was wrong within one change): the `From` impl
//! IS the list.
//!
//! ## The completeness gate is the compiler
//! [`AdapterPolicy::from`] destructures [`vike_config::Policy`] EXHAUSTIVELY (no `..`), so a new
//! `Policy` field breaks that line and forces a carried/not-carried decision with a written reason,
//! as `vike_model::VENUES` forces a row in every per-venue capability table. A runtime test cannot
//! do this (there is nothing to iterate), so the pattern IS the gate.
//!
//! ## What is NOT carried, and why
//! - **`order_value_max`**: consumed at the ORDER surfaces (`vike-desktop`'s order-entry
//!   preview, `vike-tradehub`'s control-server limits, `vike-trader trade`/`mcp`'s advisory guardrail),
//!   so it reaches no `vike_model::RiskLimits`. Folding it in would move
//!   `require_live_risk_budget`'s PRE-CONNECT refusal (it reads the run profile alone; its
//!   operator text names the profile's `[risk]` table): a decision, not plumbing, not made here.
//!
//!   ⚠ `Policy::max_total_exposure` was claimed consumed here and was read by NOTHING (validated,
//!   no complaint, no ceiling). It is now a refusing tombstone
//!   (`vike_config::PolicyPatch::max_total_exposure`) naming the run profile's `[risk]` table, and
//!   `crates/vike-config/tests/policy_is_consumed.rs` verifies each claimed consumer by opening the
//!   file and looking for the read.
//!
//!   ⚠ `rate.max_utilization` was claimed to bind bridge pacing, but the bridges use the compiled-in
//!   `vike_model::rate_limits::DEFAULT_UTILIZATION` and nothing read the preference: now a refused
//!   tombstone (`vike_config::PolicyPatch::rate`), and `policy_is_consumed.rs` no longer counts a
//!   claimed consumer inside `crates/vike-config/`.
//!
//! ## What IS carried
//! [`AdapterPolicy::leverage_max`]: a CEILING on the run profile's leverage, narrowing it (a `min`,
//! never a raise, and never a leverage of its own) at the top of [`crate::make_engine_for_account`].
//! It was "not carried" while its default was `1.0` — a binding `1.0` would have clamped every
//! deployment with no `policy` rows to 1× — and is carried now that absence is `None`.
//!
//! [`AdapterPolicy::halt_admit`]: how much evidence the HALT sentinel demands before a submit leaves.
//! `admit` (default) is the old rule; `verify` is REAL only on cTrader (the one adapter holding a
//! position book at its halt boundary). ⚠ An operator who sets `verify` and mounts binance must be
//! TOLD at mount that it degraded and why: `vike_model::effective_halt_admit` answers both from one
//! call over `vike_venues::venue_halt_verify::halt_verify_support`, which carries the per-venue reason.
//!
//! [`AdapterPolicy::accounts`]: **the account table, whose tier and `active` columns decide what each
//! account trades** (`vike_config::account_arming`'s `account_tier`). No row or an inactive row does NOT RUN and a
//! `paper` tier runs the paper simulator, so a box with credentials and no account row arms nothing:
//! arming on credential PRESENCE alone was the defect (MEASURED on the CI box: a one-venue run profile
//! holding NINE live authenticated exec sessions). It is not a `policy` setting: the root reads it
//! from the store.
//!
//! [`AdapterPolicy::preflight_failed`]: the venues the startup preflight hard-FAILED at the boot —
//! a STOP for their `demo`/`live` accounts in the boot assembly (`ArmingBlock::PreflightFailed`). Not a
//! setting either: `crate::assemble_runtime` fills it from the report it ran.
//!
//! [`AdapterPolicy::market_slippage`]: the band a venue with **no native market order** prices its
//! emulated market/stop-market orders at. Hyperliquid is the only such venue
//! (`vike_model::market_slippage`'s module doc), so one venue arm is COMPLETE coverage. Bound:
//! `vike_bridge_core::market_slippage::resolve_market_slippage`; seam:
//! `crates/bridges/hyperliquid/src/execution/client.rs`'s `spawn_with_market_slippage` (#1051).
//!
//! [`AdapterPolicy::paper`] and [`AdapterPolicy::preflight_disk`]: what the mount itself applies beside the
//! ceilings — the terms a `paper`-tier account's simulated exchange fills by (the run part's `[exchange]` and the
//! strategies' costs, decision 0327) and the startup preflight's disk floors (a `config.*` row pair). Neither is a
//! `policy` ceiling and [`From<&Policy>`](AdapterPolicy::from) leaves both at their defaults; the root sets them,
//! so this crate reads no setting.

use crate::preflight::PreflightDiskThresholds;
use vike_config::Policy;
// Named only by the `test-support` account builders (`with_account`, `with_credentials`).
#[cfg(any(test, feature = "test-support"))]
use vike_model::AccountTier;
use vike_model::HaltAdmit;
#[cfg(any(test, feature = "test-support"))]
use vike_model::accounts::account_keys::AccountLabel;
use vike_secrets::account_directory::AccountDirectory;

// ⚠ `DEFAULT_PAPER_SLIPPAGE` (2 basis points) stood here and is GONE with the `config.paper_slippage*` rows
// (decision 0327): a paper book's slippage is what its strategy states (`crate::paper_terms`), else none, as
// in its backtest.

/// The hard ceilings [`crate::make_engine`] applies, plus the facts that are not ceilings,
/// [`Self::accounts`], [`Self::venue_settings`] and [`Self::preflight_failed`], and what the mount
/// applies beside them, [`Self::paper`] and [`Self::preflight_disk`].
///
/// ⚠ Those ride HERE because the mount and the arming projection are handed this struct and
/// nothing else in common, and must resolve a dukascopy ACCOUNT (and a venue setting, and a stopped
/// venue) identically; a second parameter beside it would let a caller give the two sides different
/// tables.
///
/// [`Default`] is exactly "no `policy` rows on this machine and no account table read" (every
/// scalar `None`, NO account running, every venue keeping its compiled-in literal): passing `None`,
/// passing `&AdapterPolicy::default()` and having no rows are the same thing, gated by
/// `an_absent_policy_file_is_exactly_the_start_default`.
///
/// ⚠ **Not `Copy`**: [`Self::accounts`] and [`Self::venue_settings`] own allocations. Call sites
/// pass `Option<&AdapterPolicy>` (`vike_tradehub_core::RuntimeConfig` hands out `Some(&config.policy)`); a site
/// wanting an owned one clones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AdapterPolicy {
    /// Aggression band for an EMULATED market order, as a fraction (`0.002` = 0.2 %); `None` keeps
    /// the venue's own literal. The operator's REQUEST, not the applied band: hyperliquid's mount
    /// (`AdapterRequest::market_slippage` → `crates/bridges/hyperliquid/src/execution/mod.rs`'s
    /// `market_slippage_for`) clamps it, warns, and never widens past the venue default.
    /// See [`vike_config::Policy::market_slippage`].
    pub market_slippage: Option<f64>,

    /// How much evidence the HALT sentinel demands before letting a submit out.
    /// [`HaltAdmit::Admit`] (default, no `policy.halt_admit` row) is the flag-trusting rule;
    /// [`HaltAdmit::Verify`] is applied by cTrader's mount and degrades elsewhere
    /// (`vike_venues::venue_halt_verify::halt_verify_support`). The operator's REQUEST, so
    /// [`crate::make_engine`] calls `vike_model::effective_halt_admit` to REPORT the degrade at mount.
    pub halt_admit: HaltAdmit,

    /// **The box-wide LEVERAGE CEILING**, `>= 1.0`; `None` (no `policy.leverage_max` row) is NO
    /// ceiling and changes nothing ([`vike_config::Policy::leverage_max`] argues why the default is
    /// absence, not `1.0`). It does not become a `RiskLimits` field: it NARROWS the run profile's
    /// `[risk] leverage_max` once, at the top of [`crate::make_engine_for_account`]
    /// (`vike_model::ProfileRisk::narrowed_to_leverage_ceiling`), so the buying-power gate and the
    /// leverage each perp bridge posts to its venue account read the SAME narrowed number — one
    /// enforcement site for live and `paper`-tier engines alike.
    pub leverage_max: Option<f64>,

    /// **The ACCOUNT-aggregate open-notional ceiling**, folded onto
    /// `vike_model::RiskLimits::max_account_exposure` at the end of
    /// [`crate::make_engine_for_account`], so `vike_risk::RiskGate::check_inner`'s
    /// `over-account-exposure` lane judges every order the account mints. `None` (no
    /// `policy.account_positions_value_max` row) switches the axis off and does NOT bite, deliberately
    /// ([`vike_config::Policy::account_positions_value_max`] argues why).
    ///
    /// ⚠ Carried where [`vike_config::Policy::order_value_max`] is NOT because this axis is
    /// not in `crate::require_live_risk_budget`'s refusal
    /// (`vike_model::RiskLimits::max_account_exposure`'s doc says why): it moves no live gate.
    pub account_positions_value_max: Option<f64>,

    /// **The ceiling on the EQUITY FIGURE the sizing and admission lanes may see**, folded onto
    /// `vike_model::RiskLimits::max_sizing_equity` at the end of
    /// [`crate::make_engine_for_account`]: `vike_execution::Engine::sizing_equity` answers
    /// `min(resolved equity, this)`. `None` (no `policy.sizing_equity_max` row) switches it off and
    /// does NOT bite ([`vike_config::Policy::sizing_equity_max`] argues why).
    ///
    /// ⚠ **It must never reach the margin-CALL sweep**: a lower equity figure is conservative for
    /// sizing and DESTRUCTIVE for a liquidation. The split is made where the number is read, by two
    /// resolvers: `vike_execution::Engine::sizing_equity` (capped) and `resolved_equity` (the
    /// truth, kept by the watchdog and every report); that method's doc is the authority.
    pub sizing_equity_max: Option<f64>,

    /// **The venues whose engines FAIL CLOSED on symbols** (`vike_model::RiskLimits::deny_unadmitted_symbols`,
    /// decision 0173 item 7 made per venue): an order on a symbol the engine was never told about is
    /// denied instead of rounded onto the mounted symbol's grid and signed. The root fills it from the
    /// venues its control door admits symbols for (`vike_tradehub::server::symbol_admission`); this crate
    /// names no venue. Empty (the default, and every other caller) leaves every engine as it was.
    pub fail_closed_symbol_venues: Vec<String>,

    /// **The settings database's `account` table, as the composition root read it** — the answer to
    /// "what tier does this account trade at": an account trades at its row's `tier` while the row
    /// is `active` (`vike_config::account_arming`'s `account_tier`, read at the top of
    /// [`crate::make_engine_for_account`] before any credential), and its row's `max_exposure`
    /// narrows that account's exposure ceiling. It also reaches the bridges: the arming projection
    /// ([`crate::venue_account_arming`], whose NOT RUNNING answer a strategy mount waits on:
    /// `crates/vike-tradehub-core/src/node/accounts.rs`'s `unstarted_mount_accounts`) and the mount must resolve a
    /// dukascopy account IDENTICALLY (in `crates/bridges/dukascopy/src/adapter.rs` the row's
    /// credential-key owner prefix picks which LEGAL ENTITY an order reaches).
    ///
    /// ⚠ [`From<&Policy>`](AdapterPolicy::from) cannot fill it (not a `policy` setting). The root SETS
    /// it after reading the store (`crates/vike-tradehub/src/tradehub_cli/live_runtime.rs`'s
    /// `live_runtime_with`); every other caller leaves [`AccountDirectory::unread`], under which NO
    /// account runs (no row states a tier, decision 0156). A test plants rows with
    /// `Self::with_account` (`test-support` only) or [`Self::with_account_row`].
    pub accounts: AccountDirectory,

    /// **Every venue's `venue_setting` rows — an IN-PROCESS TEST SEAM since wave 2; no production code
    /// fills it.** The tradehub reads no `venue_setting` row and opens no bridge, so nothing in a
    /// shipped tradehub sets this, and setting it there would reach no bridge. The gatewayhub reads
    /// its own rows at each step a tradehub restart drives (`crates/vike-gatewayhub/src/gatewayhub_cli/vars.rs`'s
    /// `trade_source`) and hands each bridge its venue's view as `AdapterInputs::settings`. What
    /// still reads THIS field are the in-process `VenueBackend`s that run the real bridges over an
    /// `AdapterPolicy` in tests (`crates/vike-gatewayhub/tests/trade_roster/support/bridge_backend.rs`,
    /// `crates/vike-gatewayhub/src/trade/adapters/testutil.rs`) and the venues-screen golden
    /// (`crates/vike-tradehub/src/venues_cli.rs`'s `arming_rows`), which hand it to `TradeLaneBridge`.
    /// [`From<&Policy>`](AdapterPolicy::from) cannot fill it (not a `policy` setting).
    pub venue_settings:
        std::collections::BTreeMap<String, vike_secrets::venue_setting::VenueSettings>,

    /// **The venues the startup preflight hard-FAILED at the boot** (`crate::preflight`'s
    /// `PreflightVenueDisposition::Stopped`) — a STOP for every `demo`/`live` account of each in the boot
    /// assembly (`ArmingBlock::PreflightFailed`, `crate::arming`'s `account_arming_under`); a `paper` account
    /// still runs. `crate::assemble_runtime` fills it from the report it ran, before the first mount; the
    /// running node's hot starts carry it EMPTY (they preflight a stopped venue again), and
    /// [`From<&Policy>`](AdapterPolicy::from) and every other caller leave it empty.
    pub preflight_failed: std::collections::BTreeSet<String>,

    /// **What a `paper`-tier account's simulated exchange fills by** (decision 0327, `crate::paper_terms`): the
    /// run part's `[exchange]` (the keys the paper book honours) and each paper account's costs, its strategies'
    /// cost params read by the backtest's grammar. [`Default`](crate::PaperBookTerms::default) — and every caller
    /// that sets nothing — is every book at its venue's commission lane, with no slippage and no cap. It replaced the
    /// `config.paper_slippage`, `config.paper_slippage_table` and `config.paper_volume_limit` rows, which are
    /// retired (a store carrying one is refused by name).
    ///
    /// Not a `policy` setting and not a ceiling: [`From<&Policy>`](AdapterPolicy::from) cannot fill it and the root
    /// sets it from the run profile and its resolved mounts (`crates/vike-tradehub/src/tradehub_cli/live_runtime.rs`'s
    /// `live_runtime_with`). Read by the paper tier's engine only; no `demo`/`live` account has a paper book.
    pub paper: crate::PaperBookTerms,

    /// **The startup preflight's two disk floors** (`config.preflight_disk_warn_mib` and
    /// `config.preflight_disk_fail_mib`), which `crate::startup::run_startup_preflight` reads into
    /// the disk leg. [`Default`](PreflightDiskThresholds::default) — no rows — is the compiled pair, so a box
    /// without the rows runs the preflight it always ran. The leg watches the journal directory
    /// alone and never stops a venue.
    ///
    /// Not a `policy` setting: [`From<&Policy>`](AdapterPolicy::from) cannot fill it and the root sets
    /// it from its `config` section.
    pub preflight_disk: PreflightDiskThresholds,

    /// **`flags.preflight_skip`**: the startup preflight is skipped (no probe asked, every venue `Live`) at the boot
    /// and at every hot start. Set by the root from the resolved row (`crates/vike-tradehub/src/tradehub_cli/live_runtime.rs`'s
    /// `live_runtime_with`); `false` (no row, and every caller that sets nothing) runs it. Not a `policy` setting:
    /// [`From<&Policy>`](AdapterPolicy::from) cannot fill it.
    pub preflight_skip: bool,
}

impl AdapterPolicy {
    /// **Plant one ACTIVE account row** `(venue, tier, label)` in [`Self::accounts`] — the
    /// test builder for "this account trades at `tier`". `label` is the row's `label` column
    /// (`None` for [`AccountLabel::Default`]); the row's `id` is one above the highest planted so
    /// far, and it states the venue's `vike_secrets::fixture_account_symbol` (so it runs as an account
    /// ran before the 2026-11-13 ruling: an account that states no symbol does not run). An UNREAD
    /// directory becomes a KNOWN one holding this row (credential key names kept where the directory
    /// carried them, else none). `test-support` only: production code plants no row.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_account(self, venue: &str, label: &AccountLabel, tier: AccountTier) -> Self {
        let id = self.planted_rows().iter().map(|a| a.id).max().unwrap_or(0) + 1;
        self.with_account_row(vike_secrets::AccountRow {
            id,
            venue: venue.to_string(),
            tier,
            label: label.text().map(str::to_string),
            venue_account_id: None,
            parent_id: None,
            active: true,
            last_verified_at: None,
            max_exposure: None,
            leverage: None,
            symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
            margin_mode: None,
            facts: Default::default(),
        })
    }

    /// `Self::with_account` (`test-support` only) with a caller-built row: an inactive one, one carrying a
    /// `max_exposure` or a `venue_account_id` (a dukascopy book). The rows stay `id`-ordered, as
    /// `vike_secrets::read_accounts` returns them.
    #[must_use]
    pub fn with_account_row(mut self, row: vike_secrets::AccountRow) -> Self {
        let mut rows = self.planted_rows();
        rows.push(row);
        rows.sort_by_key(|a| a.id);
        let keys = match self.accounts.keys() {
            Some(Ok(Some(keys))) => Some(keys.clone()),
            _ => None,
        };
        let book = self.planted_book();
        self.accounts = AccountDirectory::from_rows(vike_secrets::AccountRows::Known(rows), keys)
            .with_credentials(book);
        self
    }

    /// **Hold `fields` (`(FIELD, value)` pairs) as the credentials of the active `(venue, label,
    /// tier)` account** — the row is planted first when the directory holds none. A test's door to
    /// "this account holds these keys" (decision 0156 item 6): the mount reads an account's
    /// credentials by FIELD out of the directory, never from a name map. `test-support` only, as
    /// [`Self::with_account`].
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_credentials(
        self,
        venue: &str,
        label: &AccountLabel,
        tier: AccountTier,
        fields: &[(&str, &str)],
    ) -> Self {
        let mut me = if self.accounts.account_row(venue, label, tier).is_some() {
            self
        } else {
            self.with_account(venue, label, tier)
        };
        let id = me.accounts.account_row(venue, label, tier).map(|a| a.id).unwrap_or_else(|| {
            panic!(
                "no single active account row for ({venue}, {label}, {tier}) to hold credentials"
            )
        });
        let mut book = me.planted_book();
        for (field, value) in fields {
            book.insert_account(id, *field, *value);
        }
        let rows = me.planted_rows();
        let keys = match me.accounts.keys() {
            Some(Ok(Some(keys))) => Some(keys.clone()),
            _ => None,
        };
        me.accounts = AccountDirectory::from_rows(vike_secrets::AccountRows::Known(rows), keys)
            .with_credentials(book);
        me
    }

    /// **Hold `fields` as `venue`'s APPLICATION credentials** (cTrader's OAuth client), shared by every
    /// account of the venue — a test's door, like `Self::with_credentials` (`test-support` only).
    #[must_use]
    pub fn with_venue_credentials(mut self, venue: &str, fields: &[(&str, &str)]) -> Self {
        let mut book = self.planted_book();
        for (field, value) in fields {
            book.insert_venue(venue, *field, *value);
        }
        let rows = self.planted_rows();
        let keys = match self.accounts.keys() {
            Some(Ok(Some(keys))) => Some(keys.clone()),
            _ => None,
        };
        self.accounts = AccountDirectory::from_rows(vike_secrets::AccountRows::Known(rows), keys)
            .with_credentials(book);
        self
    }

    /// The credential book [`Self::accounts`] already carried, or an empty one.
    fn planted_book(&self) -> vike_secrets::account_credentials::CredentialRegistry {
        match self.accounts.credentials() {
            Some(Ok(book)) => book.clone(),
            _ => vike_secrets::account_credentials::CredentialRegistry::new(),
        }
    }

    /// The rows [`Self::accounts`] already answered, or none (unread, unanswerable or unreadable).
    fn planted_rows(&self) -> Vec<vike_secrets::AccountRow> {
        match self.accounts.rows() {
            Some(Ok(accounts)) => accounts.known().map(<[_]>::to_vec).unwrap_or_default(),
            _ => Vec::new(),
        }
    }
}

impl From<&Policy> for AdapterPolicy {
    /// Project the loaded policy onto what the mount applies.
    ///
    /// ⚠ The destructure is EXHAUSTIVE on purpose (module doc). Do not add `..`: a new `Policy`
    /// field must break this line and get a home or a written reason, never be silently dropped.
    fn from(policy: &Policy) -> Self {
        let Policy {
            // CARRIED, as a CEILING on the run profile's leverage (never a leverage of its own):
            // `make_engine_for_account` narrows the profile's `[risk] leverage_max` with it, so the
            // gate's `initial_margin_requirement` and the bridges' account leverage follow one number. Absent
            // is `None` — no ceiling — which is what keeps a policy-row-less deployment exactly as
            // it was (the old `1.0` default is gone; it would have clamped everyone to 1×).
            leverage_max,
            // Not carried: consumed at the order surfaces. Folding it into `RiskLimits` moves
            // `require_live_risk_budget`'s refusal, a decision, not plumbing.
            // ⚠ Not the only record: the run profile's `[risk]` ceiling of the same NAME DOES reach
            // `RiskLimits`, so this drop makes them two gates.
            // `vike_config::ceilings::PRE_TRADE_CEILINGS` carries both rows, `vike-trader config show`
            // renders them, `crates/vike-config/tests/ceilings_are_distinct.rs` fails if both
            // claim one site.
            order_value_max: _,
            // CARRIED onto `vike_model::RiskLimits::max_account_exposure` in
            // `make_engine_for_account`, the first `Policy` ceiling to reach the pre-trade GATE: no
            // existing refusal is keyed on it (absent is uncapped; `require_live_risk_budget` does
            // not demand it).
            account_positions_value_max,
            // CARRIED, for the same reason: the equity FIGURE the sizing and admission lanes see.
            // ⚠ Acting consumers ONLY. Keeping it off the margin-call sweep (which must judge the
            // real figure) is enforced by the engine's two resolvers, not by this struct.
            sizing_equity_max,
            // CARRIED. The one field with a venue seam waiting for it (#1051).
            market_slippage,
            // CARRIED to cTrader's mount (`crates/bridges/ctrader/src/adapter.rs`'s
            // `VenueAdapterCtrader`) and REPORTED elsewhere when `verify` cannot be honoured.
            halt_admit,
            // Not carried, and NOT a gap: the dead-man switch belongs to the CORE
            // (`vike_core::CoreConfig::deadman` watches all ingest and trips through the core's
            // order path), built by the root: `crates/vike-tradehub/src/venue_arming/deadman.rs`'s
            // `deadman_config_from_policy`, called from `live_runtime_with` (named by
            // `crates/vike-config/tests/policy_is_consumed.rs`). A copy here is read by nothing.
            deadman_timeout_ms: _,
            deadman_action: _,
            // Not carried, same argument: the LINK dead-man (`vike_core::CoreConfig::link_deadman`)
            // is the core's; the root folds it with the per-venue TABLE
            // (`vike_venues::link_deadman_default`) in
            // `crates/vike-tradehub/src/venue_arming/deadman.rs`'s `link_deadman_config_from_policy`.
            link_deadman_grace_ms: _,
            // Not carried, same argument: the per-mount loss budget is the CORE's
            // (`vike_core::CoreConfig::mount_budget_default`, judged by its per-mount budget
            // latch), built by the root: `crates/vike-tradehub/src/venue_arming/mount_budget.rs`'s
            // `mount_budget_default_from_policy`, called from `live_runtime_with`. No adapter has a
            // use for it.
            mount_loss_max: _,
            mount_loss_action: _,
            // Not carried, same argument: the per-mount leverage cap is the same budget's third arm.
            mount_leverage_max: _,
        } = policy;
        AdapterPolicy {
            market_slippage: *market_slippage,
            halt_admit: *halt_admit,
            leverage_max: *leverage_max,
            account_positions_value_max: *account_positions_value_max,
            sizing_equity_max: *sizing_equity_max,
            // NOT from the policy file: the root fills it (`fail_closed_symbol_venues`).
            fail_closed_symbol_venues: Vec::new(),
            // NOT from the policy file: the root fills it ([`AdapterPolicy::accounts`]).
            accounts: AccountDirectory::unread(),
            // NOT from the policy file: the root fills it.
            venue_settings: std::collections::BTreeMap::new(),
            // NOT from the policy file: `crate::assemble_runtime` fills it from its preflight report.
            preflight_failed: std::collections::BTreeSet::new(),
            // NOT from the policy file: the run part's `[exchange]` and the strategies' costs, set by the root.
            paper: crate::PaperBookTerms::default(),
            // NOT from the policy file: the two `config.preflight_disk_*_mib` rows, set by the root.
            preflight_disk: PreflightDiskThresholds::default(),
            // NOT from the policy file: the `flags.preflight_skip` row, set by the root.
            preflight_skip: false,
        }
    }
}

#[path = "policy_tests.rs"]
#[cfg(test)]
mod policy_tests;
