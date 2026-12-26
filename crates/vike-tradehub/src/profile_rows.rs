//! `profile_rows` — **the daemon profile as ROWS, the selection the owner ruled on, and the fence
//! that keeps a migration from arming anything.**
//!
//! Phase 3 of `docs/decisions/0057-the-seven-settings-files-answered-one-at-a-time.md`. The STORE
//! half lives in `vike_secrets::profile_store` (a tier-15 leaf naming nothing above the
//! vocabulary but the change journal, which is where a schema belongs — ⚠ this read "a leaf crate
//! with no `vike-*` dependency" until decision 0072 declared that crate's `vike-model` edge); this module is the
//! half that knows what a `ProfileDaemon` IS, and it is
//! in the one crate that owns that type.
//!
//! # What this module is FOR, in one sentence
//!
//! To make it provable that **a box which is on paper today is on paper after the migration, and a
//! box which is live today is live after it, with the same mounts** — which is the first requirement
//! of the whole phase, because 0057's Question 3 records that writing an active-profile row is
//! itself capable of arming a mount that a missing line was holding.
//!
//! # ⚠ THE SELECTION MECHANISM, MEASURED — and where the record's description needed correcting
//!
//! 0057 Question 3 says *"the active profile is an environment variable in an untracked file and its
//! ABSENCE is the paper gate"*. Read against the code, that is ONE sentence describing TWO different
//! inputs and a third thing that is neither:
//!
//! | what | selected by | absent ⇒ |
//! |---|---|---|
//! | the DAEMON profile (formerly `tradehub.toml`) — the mount set | the ACTIVE daemon-profile ROW (`vike-trader config profile activate daemon`; `vike_secrets::profile_store::ProfileSet::active`). ⚠ This cell read **`--config <path>`, a REQUIRED argv flag** (`crate::tradehub_cli`'s `read_args`: *"missing required `--config <profile.toml>`"*) until decision 0086 retired the flag: `parse_args_from` still accepts it for one release and the daemon ignores it. There is NO environment variable and NO default path | the daemon cannot start at all |
//! | the RUN profile — the `[risk]` ceilings | the RUN part (`risk.*`, `guards.*`, `sinks.*`) of the ACTIVE daemon-profile ROW (`vike-trader config profile create run <daemon profile>` writes it; decision 0297, which retired the `run` kind: an ACTIVE `run` row refuses the start). ⚠ This cell read **`--profile <path>`, else `VIKE_RUN_PROFILE`** (a file named by an argv flag or an `EnvironmentFile=` line) until decision 0111 made the run profile rows only: the flag is refused by name and the variable by `vike_config::REMOVED_ENV` | on a LIVE arm the mount **REFUSES TO START** — `vike_tradehub_core::EngineError::MissingRiskBudget`, the daemon exits FAILURE. It does NOT fall back to paper |
//! | **the live switch** | `flags.tradehub_live` (`vike_config::arming`'s `TRADEHUB_LIVE_ARMING`) | a STOP for every `demo`/`live` account (decision 0156); a `paper` account runs the paper simulator |
//!
//! So the live switch is a FLAG, not a profile selector, and the run profile's absence is a REFUSAL
//! rather than a demotion. Both corrections make the migration hazard **worse**, not better, which
//! is why they are written here rather than left as a footnote: writing an active run-profile row on
//! a box whose live flag is on turns a daemon that exits FAILURE into a daemon that trades. That is
//! not a state anybody would describe as "it was on paper", and it is not one an operator watching
//! `systemctl status` would mistake for a no-op either.
//!
//! [`ArmingOutcome`] is those three inputs folded into the one answer that matters, and
//! [`resolve_arming`] is what the daemon calls to disclose it at startup.

use std::collections::BTreeMap;

use vike_config::ProfileRun;
use vike_config::ceilings::{CeilingHome, PRE_TRADE_CEILINGS};
use vike_secrets::profile_store::{
    MountRow, ProfileKind, ProfileRecord, ProfileRow, ProfileSelection, ProfileSelectionSource,
    render_daemon_toml, select,
};

use crate::config::{MountPrimaryIndex, ProfileDaemon};

// ---------------------------------------------------------------------------------------------
// Selection — the owner's ruling, applied to the daemon-profile selector
// ---------------------------------------------------------------------------------------------

/// **Which DAEMON profile is live.** The row wins; the required `--config` argument is the rung
/// below it.
///
/// There is deliberately no environment rung: MEASURED, no environment variable selects this
/// document today, so inventing one here would be this module adding a selector rather than moving
/// one.
#[must_use]
pub fn select_daemon_profile(active_row: Option<&str>, config_arg: &str) -> ProfileSelection {
    select(active_row, Some(config_arg))
}

/// The one line a startup disclosure prints for a selection, naming the winner and everything it
/// shadowed.
///
/// §7 of `docs/superpowers/specs/2026-09-13-settings-store-schema-design.md` is the argument: *"a
/// file could never report this, because a file cannot know it lost"*. With the row winning, an
/// operator whose `ExecStart --config` has stopped deciding anything must be TOLD, or the ruling
/// ships the exact defect it ruled against.
#[must_use]
pub fn selection_line(what: &str, selection: &ProfileSelection) -> String {
    let Some(value) = selection.value.as_deref() else {
        return format!("{what}: nothing selects one");
    };
    let source = selection.source.map_or("?", ProfileSelectionSource::word);
    if selection.shadowed.is_empty() {
        return format!("{what}: `{value}` (from the {source})");
    }
    let lost: Vec<String> = selection
        .shadowed
        .iter()
        .map(|s| format!("`{}` (the {})", s.value, s.source.word()))
        .collect();
    format!(
        "{what}: `{value}` (from the {source}) — SHADOWING {}, which no longer decides anything",
        lost.join(", ")
    )
}

// ---------------------------------------------------------------------------------------------
// The arming outcome
// ---------------------------------------------------------------------------------------------

/// Why a LIVE arm would refuse to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArmingLiveRefusal {
    /// The run profile's `[risk]` table does not supply the account-dependent caps a live mount
    /// refuses to start without — including the case where there is NO run profile at all, which is
    /// the same refusal with every key missing.
    ///
    /// The keys are DERIVED from `vike_config::ceilings::PRE_TRADE_CEILINGS`
    /// ([`live_risk_budget_missing`]), never restated.
    MissingRiskBudget(Vec<&'static str>),
    // ⚠ `NotLiveMode` stood here and is DELETED with the run profile's `mode` (decision 0156 item
    // 7): a profile states no tier, so it can no longer contradict the accounts it is mounted on.
    // The venue-owned grid fields it guarded against are refused at the mount of each `demo`/`live`
    // account (`vike_model::ProfileRisk::apply_to`).
}

/// **What this box actually does, folded from the three inputs that decide it.**
///
/// This is the value the arming-preservation proof compares — the OUTCOME, not the rows. Two stores
/// with completely different contents that both resolve to [`ArmingOutcome::LiveSwitchOff`] are the
/// same answer as far as this phase is concerned, and two that differ here are a migration that
/// changed what the box does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArmingOutcome {
    /// `flags.tradehub_live` is off — a STOP, never a demotion (decision 0156 item 4): every
    /// `demo`/`live` account is NOT RUNNING with that switch as its reason, and a strategy mount on
    /// a `paper` account runs on the paper simulator, with no `assemble_runtime`, no live feed and no
    /// credentials. (This was `Paper`, "the whole box paper", until the decision: a live account's
    /// mount ran on a paper book under its name.)
    LiveSwitchOff,
    /// The live arm is selected and the mount will refuse. **The daemon exits FAILURE and places no
    /// order ever.** Distinct from [`Self::LiveSwitchOff`] deliberately: a box in this state is not
    /// trading and is also not working, and a migration that moved it to [`Self::Live`] would be
    /// arming a mount that has never run.
    LiveRefused(ArmingLiveRefusal),
    /// The live arm, armed. Real orders MAY be placed on any venue whose credentials are in the
    /// store.
    Live {
        /// The PRIMARY mount's `venue/symbol`, resolved through
        /// [`ProfileDaemon::primary_mount`] — the daemon's singular identity.
        primary: String,
        /// Every mount's `venue/symbol`, in row order. What the operator asked to mount; NOT the
        /// set that arms (`vike_tradehub_core::assemble_runtime`'s own `live_venues` record answers that, and the
        /// two are measured to differ by eight venues on the live box).
        mounts: Vec<String>,
    },
}

/// The `[risk]` keys a LIVE mount refuses to start without, and which of them this profile is
/// missing.
///
/// **Derived, never restated**: the set is every `vike_config::ceilings::PRE_TRADE_CEILINGS` row
/// whose home is the run profile's `[risk]` table and whose `refuses_live_mount_when_absent` is
/// true. That table is the tree's declared authority for this exact question — its
/// `absent_means` column spells the outcome in words (*"it REFUSES THE MOUNT pre-connect
/// (`EngineError::MissingRiskBudget`) and the daemon exits FAILURE"*) — so a new refusing ceiling
/// joins this answer by joining that table, and [`REFUSING_RISK_KEYS`] is the exhaustiveness gate.
#[must_use]
pub fn live_risk_budget_missing(risk: Option<&vike_model::ProfileRisk>) -> Vec<&'static str> {
    PRE_TRADE_CEILINGS
        .iter()
        .filter(|c| c.home == CeilingHome::RunProfileRisk && c.refuses_live_mount_when_absent)
        .filter(|c| !risk_key_is_set(c.name, risk))
        .map(|c| c.name)
        .collect()
}

/// Every `[risk]` key [`risk_key_is_set`] knows how to read.
///
/// The exhaustiveness gate for [`live_risk_budget_missing`]: a ceiling that refuses a live mount and
/// is NOT in this list would read as permanently missing, which turns every live box into
/// [`ArmingOutcome::LiveRefused`] — fail-safe in direction and catastrophically wrong as an answer.
/// `crates/vike-tradehub/tests/daemon/profile_rows.rs`'s
/// `every_refusing_risk_ceiling_has_a_reader` compares the two.
pub const REFUSING_RISK_KEYS: [&str; 2] = ["order_value_max", "position_value_max"];

/// Is one named `[risk]` key set on this profile?
///
/// An ABSENT profile answers `false` for every key, which is exactly
/// `vike_tradehub_core::require_live_risk_budget`'s verdict when `AdapterEnv::risk_profile` is `None`: every key
/// missing, `profile_supplied: false`, the mount refused.
fn risk_key_is_set(name: &str, risk: Option<&vike_model::ProfileRisk>) -> bool {
    let Some(r) = risk else { return false };
    match name {
        "order_value_max" => r.order_value_max.is_some(),
        "position_value_max" => r.position_value_max.is_some(),
        // ⚠ An unknown refusing ceiling reads as MISSING rather than as satisfied. That is the
        // fail-safe direction (a box refuses to start rather than trades uncapped) and it is also
        // wrong as an answer, which is why `REFUSING_RISK_KEYS` is gated rather than trusted.
        _ => false,
    }
}

/// **Fold the three inputs into the one answer.** The daemon calls this at startup to disclose what
/// it is about to do; the arming-preservation proof calls it to compare before and after.
///
/// * `live` — `flags.tradehub_live`, resolved by `vike_config::load` exactly as the daemon resolves
///   it (env > file > default).
/// * `run_profile` — the active daemon row's run part, lowered (`rows_to_run_profile`), or `None`
///   without one.
/// * `profile` — the `ProfileDaemon` the winning selection loaded.
#[must_use]
pub fn resolve_arming(
    live: bool,
    run_profile: Option<&ProfileRun>,
    profile: &ProfileDaemon,
) -> ArmingOutcome {
    if !live {
        return ArmingOutcome::LiveSwitchOff;
    }
    // The LIVE arm reads the profile's `[risk]` as the daemon's live arm hands it to
    // `vike_tradehub_core::make_engine`: whole, whatever the profile is (decision 0156 item 7 — a profile
    // states no tier, so none can be refused for not being `live`).
    let missing = live_risk_budget_missing(run_profile.map(|p| &p.risk));
    if !missing.is_empty() {
        return ArmingOutcome::LiveRefused(ArmingLiveRefusal::MissingRiskBudget(missing));
    }
    let rows = profile.mount_rows();
    let mounts: Vec<String> =
        rows.iter().map(|p| format!("{}/{}", p.venue(), p.mount_symbol())).collect();
    let primary = mounts.get(profile.primary_mount().index()).cloned().unwrap_or_default();
    ArmingOutcome::Live { primary, mounts }
}

// ---------------------------------------------------------------------------------------------
// The body, as rows
// ---------------------------------------------------------------------------------------------

/// **The asset-class vocabulary the mount schema's `CHECK` is rendered from.**
///
/// `vike_secrets::profile_store::profile_ddl` spells no asset-class word of its own and takes the
/// list as a parameter — see its doc. **This is the one production site that supplies it**, and the
/// list it supplies is generated from `AssetClass`'s single declaration, so there is no second list
/// to keep in step: adding a variant changes the schema's `CHECK` with no edit here or there.
///
/// ⚠ **The reason this used to give is FALSE** — *"`vike_secrets` is a zero-`vike-*`-dependency
/// leaf at layer 15 and cannot name a layer-20 type"* — and it was wrong on both numbers.
/// `AssetClass` lives in `vike-model` at rank 10, not 20; tier 15's rule is *nothing above rank
/// 10*, so that crate could name it on the RANK alone, and
/// `docs/decisions/0072-vike-secrets-takes-one-vike-edge-and-is-not-split.md` (accepted
/// 2026-09-20) then declared the dependency outright. The parameter was RULED to stay on
/// 2026-09-26 on design grounds instead, and `profile_ddl`'s doc is the authority for them. What
/// this accessor is for is unchanged by the correction — and is now the LOAD-BEARING half, since
/// that ruling names a second supplier of the vocabulary as the thing that would reopen it.
///
/// `mount_asset_class_vocabulary_is_the_enums_own` is the pin.
#[must_use]
pub fn mount_asset_class_vocabulary() -> &'static [&'static str] {
    vike_model::AssetClass::SQL_WORDS
}

/// Parse a mount's declared asset class, refusing an unknown word BY NAME.
///
/// A word outside the vocabulary is what the schema's `CHECK` would have refused anyway; naming it
/// here means the operator is told which key is wrong rather than being handed a SQL constraint
/// error, and it means the refusal happens before anything is written.
///
/// # Errors
///
/// A message naming the word and the vocabulary.
pub fn parse_mount_asset_class(word: &str) -> Result<vike_model::AssetClass, String> {
    vike_model::AssetClass::from_sql_word(word).ok_or_else(|| {
        format!(
            "mount `asset_class = {word:?}` is not one of the asset classes vike knows. The \
             permitted words are: {}",
            mount_asset_class_vocabulary().join(", ")
        )
    })
}

/// **A `ProfileDaemon` as store rows.** The body only — never the `active` bit, which
/// `vike_secrets::profile_store::store_profile` refuses to take from here.
///
/// The `[daemon]` table becomes two `profile_setting` rows at their dotted paths, which is §4.8's
/// shape (*"the daemon profile's summary and shutdown-deadline keys"*).
///
/// # Errors
///
/// ⚠ **A mount that does not name its `asset_class` is REFUSED, and nothing is stored.** That is
/// 0061 Phase 5's *required, not nullable* ruling arriving at the one seam that can enforce it: the
/// TOML key is optional so a profile written before it existed keeps PARSING (the live daemon's own
/// is one), and this is where the bill comes due. The message names the mount and the vocabulary, so
/// the operator's act is to add one line — which is exactly the *"costs one value"* that made the
/// column mandatory rather than nullable.
///
/// Also errors on a word outside the vocabulary — see [`parse_mount_asset_class`].
pub fn daemon_profile_to_rows(
    name: &str,
    profile: &ProfileDaemon,
) -> Result<ProfileRecord, String> {
    let mut mounts = Vec::new();
    let mut params: BTreeMap<(i64, String), String> = BTreeMap::new();
    let declared_primary = profile.primary_mount();
    for (i, row) in profile.mount_rows().into_iter().enumerate() {
        let ord = i64::try_from(i).unwrap_or(i64::MAX);
        let class = match row.asset_class.as_deref() {
            Some(word) => parse_mount_asset_class(word)?,
            None => {
                return Err(format!(
                    "profile `{name}` mount {i} (venue `{}`, symbol `{}`) does not declare \
                     `asset_class`, and a mount ROW must say which product it trades — \
                     docs/decisions/0061 phase 5. Add one line — `asset_class = \"CryptoPerp\"` — \
                     to that mount's `[[mounts]]` table, or at the top level if this profile uses \
                     the single-mount spelling. The permitted words are: {}",
                    row.venue(),
                    row.mount_symbol(),
                    mount_asset_class_vocabulary().join(", ")
                ));
            }
        };
        let mut m = MountRow::new(ord, row.venue(), class.sql_word());
        // ⚠ The primary is written as a DECLARATION only when the profile made one. An implicit
        // first row is stored with `is_primary = 0` on every row, so the store carries the same
        // "nobody chose" state the file carries and `ProfileRecord::primary` answers
        // `ImplicitFirst` — the migration does not promote an accident into a decision.
        m.is_primary = matches!(declared_primary, MountPrimaryIndex::Declared(d) if d == i);
        m.symbol = Some(row.mount_symbol().to_string());
        m.interval = row.interval.clone();
        m.resolution_ts_ms = row.resolution_ts_ms;
        m.qty = row.qty;
        m.half_spread = row.half_spread;
        m.tick_size = row.tick_size;
        m.seed_cash = row.seed_cash;
        m.data_only = row.data_only;
        m.account = row.account.as_ref().and_then(|l| l.text().map(str::to_string));
        m.max_leverage = row.max_leverage;
        m.not_active_policy = row.not_active_policy;
        // The strategy FILE. A profile that loaded names no retired `name`/`rhai` (refused at load),
        // so the row's retired columns stay NULL.
        if let Some(s) = &row.strategy {
            m.strategy_file = s.file.clone();
            // One row per key; the value is `ParamValue`'s TOML rendering (a table inline).
            for (k, v) in &s.params {
                params.insert((ord, k.clone()), v.to_string());
            }
        }
        mounts.push(m);
    }
    let mut settings = BTreeMap::new();
    settings.insert("daemon.summary_ms".to_string(), profile.daemon.summary_ms.to_string());
    settings.insert(
        "daemon.shutdown_deadline_ms".to_string(),
        profile.daemon.shutdown_deadline_ms.to_string(),
    );
    Ok(ProfileRecord {
        row: ProfileRow {
            name: name.to_string(),
            kind: ProfileKind::Daemon,
            active: false,
            note: None,
        },
        mounts,
        params,
        settings,
        // A daemon profile has no recorder body, and this states it by COLUMN SET rather than by
        // kind word — `read_recorder` asks the table, so the two can never disagree.
        recorder: None,
    })
}

/// **Store rows back into a `ProfileDaemon`, THROUGH THE EXISTING PARSER.**
///
/// 0057's *What is LOST* section requires exactly this: *"Store each value as the TOML rendering of
/// one scalar, assemble a synthetic document, and run it through the existing parse-and-apply path.
/// No second validator is written."* So this function renders a document — through
/// [`vike_secrets::profile_store::render_daemon_toml`], the ONE renderer — and hands it to
/// `ProfileDaemon::from_toml_str`, which means every refusal the file path has (the symbol
/// mutual-exclusion, the strategy-file selection, the Rhai numeric rule, the duplicate-mount-id
/// check, `deny_unknown_fields`, the two-declared-primaries refusal) applies to a row-loaded
/// profile unchanged.
///
/// ⚠ **The rendering MOVED DOWN into `vike-secrets` and this is now two lines**, which is not a
/// tidy-up: `vike-trader` links no `vike-tradehub`, so a migration that writes daemon rows could not
/// reach a renderer up here — and without one it cannot run the round-trip fence that makes writing
/// this body safe. The single-mount spelling that the moved renderer now emits (and the
/// state-sidecar defect that made it mandatory) is argued at [`render_daemon_toml`].
///
/// ⚠ **One refusal is this function's own, before the render: a mount row whose RETIRED `interval_ms` column
/// disagrees with its interval** ([`refuse_a_disagreeing_interval_ms`]). The bar width has one spelling now, the
/// interval's (`BarInterval::step_ms`), so the renderer emits the column no more and no writer fills it.
///
/// # Errors
///
/// A row whose `interval_ms` is not its interval's width; whatever the renderer refuses (a `profile_setting` path
/// outside `daemon.`), or whatever the loader refuses, verbatim.
pub fn rows_to_daemon_profile(stored: &ProfileRecord) -> Result<ProfileDaemon, String> {
    refuse_a_disagreeing_interval_ms(stored)?;
    ProfileDaemon::from_toml_str(&render_daemon_toml(stored)?)
}

/// **A stored mount row's `interval_ms`, judged once and otherwise unread.** The column stays in the DDL (no DDL
/// touches `vike.db`, which holds the credentials) and no writer fills it. A NULL is the common case; a value equal to
/// the interval's width (`1m` unset or named, 60 000) states the same bar and loads; any other value used to cut the
/// mount's bars at a width other than its label's, and is refused naming the profile and the row.
fn refuse_a_disagreeing_interval_ms(stored: &ProfileRecord) -> Result<(), String> {
    use vike_marketdata::interval::BarInterval;
    for m in &stored.mounts {
        let Some(ms) = m.interval_ms else { continue };
        let interval = m.interval.as_deref().unwrap_or("1m");
        let width = BarInterval::from_word(interval).and_then(BarInterval::step_ms);
        if width != Some(ms) {
            return Err(crate::refusals::RefusalTradehubMountProfile::IntervalMsDisagrees {
                profile: stored.row.name.clone(),
                row: m.ord,
                venue: m.venue.clone(),
                interval: interval.to_string(),
                ms,
                width: width.map_or_else(|| "none".to_string(), |w| format!("{w} ms")),
            }
            .to_string());
        }
    }
    Ok(())
}

/// **The write-ahead journal's ROWS** — `config.journal_dir` and `config.journal_snapshot_every`,
/// as this daemon's ONE boot resolved them. The directory row is the journal's switch and its only
/// directory (decision 0111, amended 2026-10-11): a run profile tunes the journal it names
/// ([`journal_config_for`]) and can neither turn it on, point it elsewhere nor turn it off.
///
/// Built once in `crate::tradehub_cli`'s `run` and handed to every consumer (the paper core, the
/// live arm), so two resolutions can never name two directories.
/// Rows only (decision 0111): the `VIKE_JOURNAL_DIR` / `VIKE_JOURNAL_SNAPSHOT_EVERY` variables are
/// refused at startup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalRung {
    /// `config.journal_dir`: the WAL directory. `None` — no row — is journaling OFF.
    pub dir: Option<std::path::PathBuf>,
    /// `config.journal_snapshot_every`: the snapshot cadence, in commands. `None` keeps
    /// `vike_core::JournalConfig::at`'s default; a run profile's `sinks.journal.snapshot_every`
    /// beats it.
    pub snapshot_every: Option<u64>,
}

/// **Who keeps the journal's stages open across a crash of this process** (journal fix C,
/// `vike_core::CoreConfig::journal_stage_holder`): this executable's `journal-stage-holder` verb whenever a journal is
/// on and the daemon's entry point chose to hold (`crate::stage_holder`'s module doc: a test core holds nothing). The
/// paper core and the live arm each call this over the journal [`journal_config_for`] resolved, so they cannot
/// disagree.
#[must_use]
pub fn journal_stage_holder_for(
    journal: Option<&vike_core::JournalConfig>,
) -> Option<vike_journal::StageHolder> {
    journal.and_then(|_| crate::stage_holder::this_process())
}

/// **The WAL sink**: the directory from the `config.journal_dir` row ([`JournalRung`]), the tuning
/// from the resolved run profile's `[sinks.journal]` over the cadence row
/// (`vike_tradehub_core::journal_config_from` carries the layering). No directory row is journaling OFF,
/// whatever the profile says — so this daemon's core and its execution-stream publisher read one
/// directory by construction (the datahub reads no journal, decision 0295).
///
/// ⚠ **The daemon calls this ONCE and hands the answer to the paper core**
/// (`vike_tradehub_core::StrategyCorePaperConfig::journal`, which resolves nothing of its own); the live arm
/// computes it over the same two inputs.
#[must_use]
pub fn journal_config_for(
    profile: Option<&ProfileRun>,
    rung: &JournalRung,
) -> Option<vike_core::JournalConfig> {
    vike_tradehub_core::journal_config_from(profile, rung.dir.clone(), rung.snapshot_every)
}
