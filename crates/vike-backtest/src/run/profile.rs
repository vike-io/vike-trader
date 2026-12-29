//! `ProfileBacktest` — the TOML config for the backtest harness (`BacktestNode`-lite).
//!
//! A profile names a venue/symbol/interval data slice, the account, the exchange, the run and the report
//! (`[account]`, `[exchange]`, `[run]`, `[report]`, with the risk rules in `[risk]`: decision 0325 split the
//! old `[engine]` section by role, and a profile that still writes it is refused as an unknown field, as
//! `[sweep]` is), and a
//! strategy (its FILE under the project's `strategies/` folder + arbitrary TOML params:
//! [`ProfileStrategy`]). `from`/`to` accept a bare epoch-ms integer (as a string), a
//! `YYYY-MM-DDTHH` UTC hour label (the convention of `vike_model::time::hours_in_range`) or a
//! plain `YYYY-MM-DD` UTC date (its midnight); each is resolved to epoch-ms by
//! [`ProfileBacktest::range`] (`vike_data::store::hist::parse_timestamp`).
//!
//! # Profile widening (`cheap_np` port backlog G4/G6/G7)
//!
//! Three knobs the engine already had but TOML could not reach, added without changing any
//! existing profile's meaning:
//!
//! * **G4 — cross-venue / multi-series slices.** [`ProfileData`] accepts EITHER the frozen
//!   `venue = "…"` + `symbols = [ … ]` single-venue pair OR an `[[data.series]]` array whose
//!   entries each carry their own `venue`/`symbol`/`kind`. Exactly one of the two forms must be
//!   present — mixing them is a validation error, not a silent precedence rule.
//! * **G6 — binary-resolution settlement.** `[exchange.resolution]` builds the
//!   [`vike_simulator::StrategyEngineConfig::resolution`] source (and its `resolution_end_timestamp`) that
//!   `OrderBrokerSimulator::settle_at_payout` has always consumed but no profile could configure.
//! * **The costs are the strategy's, not the profile's** (the owner's ruling of 2026-11-18): a run's
//!   commission and slippage are strategy PARAMETERS (`[strategy.params] commission`, `slippage`, …),
//!   defaulting to what the file states, else (the commission, 2026-12-25) the venue's table by each symbol's
//!   kept row, else none (`crate::run::costs`). The run-level `[engine.fee]`, `engine.fee_rate` and `[engine.slippage]`
//!   are refused in words naming the param. A file that needs a shape no unit names (Deribit's
//!   option commission on its underlying, a maker and taker split, a per-share floor and cap) states it as
//!   its own `vike_model::Strategy::commission_stated`.
//!
//! ```toml
//! [data]
//! kind = "tick"
//! from = "1775000000000"
//! to   = "1775002000000"
//!
//! [[data.series]]                       # the reference series: quotes only, its own venue
//! venue = "binance"
//! symbol = "BTCUSDT"
//! kind = "quote"
//!
//! [[data.series]]                       # the tradeable outcome tokens: the taker tape only
//! venue = "polymarket"
//! symbol = "btc-updown-5m-1775001600#0"
//! kind = "trade"
//!
//! [account]
//! initial_capital = 1000.0
//!
//! [exchange.resolution]
//! kind = "binary_outcome"
//! [exchange.resolution.winners]
//! "btc-updown-5m-1775001600" = 0
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::StrategySource;
use crate::HarnessError;
use crate::run::refusals::RefusalBacktestProfile;
use vike_data::TimestampRange;
use vike_model::ProfileExchange;
use vike_model::params::Params;
use vike_model::run_request::decide::DecideMode;
use vike_strategy::file::StrategyFileHeader;
use vike_strategy::file::scan::{self, StrategyFileLanguage, StrategyRoots};

#[cfg(doc)]
use super::report;

mod account_config;
mod data_cfg;
mod events;
mod exchange_config;
mod mounts_config;
mod permutation_config;
mod report_config;
mod resolution_config;
mod risk_config;
mod run_config;
mod sizer_config;
mod trading_status_config;
mod validate;
mod walkforward_config;

pub(crate) use account_config::resolve_ledger_currency;
pub use account_config::{ProfileAccount, resolve_conversions};
pub use data_cfg::{BarSource, ProfileData, ProfileDataOptions};
pub use events::{EventsDoor, EventsEngine};
pub(crate) use events::{engine_mode, refuse_unbuilt_events};
pub(crate) use exchange_config::{fill_model_kind, in_bar_rules, queue_model_kind, quotes_maker};
pub use mounts_config::ProfileMount;
pub use permutation_config::ProfilePermutation;
pub(crate) use report_config::BENCHMARK_BASKET;
pub use report_config::ProfileReport;
pub use resolution_config::resolution_build;
pub use risk_config::ProfileBacktestRisk;
pub(crate) use risk_config::checked_margin_call;
pub(crate) use run_config::ATTACH_DATED_TICKS_KEY;
pub use run_config::ProfileBacktestRun;
pub use sizer_config::{MAX_SIZER_DEPTH, ProfileRunSizer, SizerKind};
pub use trading_status_config::ProfileTradingStatus;
pub use walkforward_config::{ProfileWalkforward, WalkforwardWindowForm};

#[cfg(feature = "profile-schema")]
use crate::run::profile_surface::ParamsTable;

/// The top-level backtest profile: what data to run, the account, the exchange, the run and the report,
/// and which strategy to run. Unknown top-level keys are a hard parse error (typos should not silently
/// no-op).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
// The fields serde never reads, each with the first paragraph of its doc (the schema leaves them out).
#[cfg_attr(feature = "profile-schema", schemars(extend("x-skipped-fields" = [
    {"field": "base_dir", "why": "Directory the profile FILE was read from — set by \
        [`ProfileBacktest::from_path`], `None` for a profile parsed from a string. Relative paths \
        inside the profile (today just `[exchange.resolution].path`) resolve against it, so a profile + \
        its sidecar CSV move together instead of depending on the caller's CWD. Never a TOML key \
        (`#[serde(skip)]`)."},
    {"field": "kept", "why": "**The KEPT instrument rows the run reads its per-symbol facts from**: an \
        input's market class (its coverage's closed-time rule), a symbol's fiat quote (the ledger \
        guard) and an inverse contract's face (the coin ledger). Asked of the datahub ONCE per run by \
        the door that resolves the profile ([`ProfileBacktest::read_kept_rows`]: the backtesthub's \
        verbs, its local CLI, the Studio and a study; a sandboxed child asks its hub for them). Empty \
        (no door asked: a test, an in-process caller) reads every fact as before the lists reached a \
        backtest. Never a TOML key (`#[serde(skip)]`)."}
])))]
#[serde(deny_unknown_fields)]
pub struct ProfileBacktest {
    /// Free-form label (logs/report titles only — not used for lookup).
    #[serde(default)]
    pub name: Option<String>,
    pub data: ProfileData,
    /// The account the run trades: its initial capital, ledger, margin mode and contract multipliers.
    pub account: ProfileAccount,
    /// How the simulated exchange fills. Absent, every key is at its default.
    #[serde(default)]
    pub exchange: ProfileExchange,
    /// How the run goes. Absent, every key is at its default.
    #[serde(default)]
    pub run: ProfileBacktestRun,
    /// What the report carries. Absent, every key is at its default.
    #[serde(default)]
    pub report: ProfileReport,
    /// The one strategy the run trades. A profile names exactly one of this and [`Self::mounts`]
    /// (`ProfileBacktest::mount_refusals`); a door that runs one strategy reads it through
    /// [`ProfileBacktest::one_strategy`], every other door through [`ProfileBacktest::strategies`].
    #[serde(default)]
    pub strategy: Option<ProfileStrategy>,
    /// A PORTFOLIO: several strategy files over the run's one simulated account, dispatched in list
    /// order, as the live drain dispatches a node's mounts ([`ProfileMount`]). Empty (the default) is
    /// the one-mount run of [`Self::strategy`], byte-identical to a profile written before the key.
    #[serde(default)]
    pub mounts: Vec<ProfileMount>,
    /// The risk rules: the pre-trade `RiskGate` limits, in the live `[risk]` table's keys and through the
    /// SAME converter (`vike_model::ProfileRisk::to_risk_limits`, reached by [`ProfileBacktestRisk::limits`]),
    /// so a limit proven here carries unchanged into paper and live; and the rules only a backtest states
    /// (the liquidation watchdog, the margin call, the open-position ceilings, the run's mount leverage cap).
    /// Absent (the default), or stating none of the gate's keys, arms no gate
    /// ([`vike_simulator::StrategyEngineConfig::risk_limits`] stays `None`), byte-identical to a profile
    /// written before the gate existed.
    ///
    /// ONE FIELD IS REJECTED, not silently ignored: `risk.orders_per_window_max` is a WALL-CLOCK
    /// order-rate throttle, and sim time is not wall time (`build_risk_gate` always disarms it
    /// live-side too, for the identical reason) — see [`ProfileBacktest::validate`]. Every other
    /// gate limit is honored exactly as the live gate honors it.
    #[serde(default)]
    pub risk: ProfileBacktestRisk,
    /// Optional PARAMETER-SEARCH grid: each key is a `strategy.params` field name, each value an
    /// array of TOML values to cross-product over (expansion lives in
    /// [`crate::search::paramscan::expand_paramscan`]). Absent or empty means "not a parameter search".
    ///
    /// # `[paramscan]` is the name, and the only one
    ///
    /// Ruling R2 of `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md` renamed the
    /// SECTION: nineteen competitor CLIs were measured and exactly one uses the word "sweep" (an
    /// npm package), while QuantRocket calls it `paramscan`, LEAN `optimize` and Freqtrade
    /// `hyperopt` — the last of which would LIE here, because it names Bayesian search specifically
    /// and this engine has grid, euler, tpe and genetic.
    ///
    /// ⚠ The rename first landed as a serde alias, so a `[sweep]` profile kept loading. The owner's
    /// ruling 20 (phase 4, 2026-11-12) removed it with the wire's `sweep` tags: one word for one
    /// thing. [`ProfileBacktest`] is `#[serde(deny_unknown_fields)]`, so a profile that still writes
    /// `[sweep]` is REFUSED at load with "unknown field `sweep`" (announced once); rename the table.
    ///
    /// The section is read by serde STRAIGHT into [`Params`] (the strategy-parameter vocabulary,
    /// `vike_model::params`), so a `paramscan = 5` scalar is a LOAD refusal (a parse error), not a
    /// grid that silently expands to nothing.
    #[cfg_attr(feature = "profile-schema", schemars(with = "Option<ParamsTable>"))]
    #[serde(default)]
    pub paramscan: Option<Params>,
    /// Optional anchored WALK-FORWARD config — the `[paramscan]` sibling: present means this profile
    /// can ALSO be run through [`crate::walkforward::runner::run_walkforward`] over
    /// `walkforward.n_splits` out-of-sample windows. Absent (the default) is byte-identical to
    /// every profile written before this field existed, and `run_backtest`/`run_paramscan` ignore the
    /// section entirely — exactly as they ignore a `[sweep]` table they were not asked to expand.
    ///
    /// It lives IN the profile (rather than riding a wire field) because [`ProfileBacktest`] is
    /// `deny_unknown_fields`: a profile carrying `[walkforward]` must parse for the whole TOML to
    /// be shippable verbatim to a remote runner, which is the point of the compute-to-data
    /// `RunWalkforwardProfile` verb.
    #[serde(default)]
    pub walkforward: Option<ProfileWalkforward>,
    /// Optional Monte Carlo PERMUTATION TEST of this profile (`[permutation]`,
    /// [`ProfilePermutation`]): present, the run is the real history scored against permuted ones
    /// (`crate::permutation::run_permutation_profile`, which the backtesthub's
    /// `RunBacktest` runs for such a profile); absent (the default) is byte-identical to every
    /// profile written before this field existed.
    #[serde(default)]
    pub permutation: Option<ProfilePermutation>,
    /// The account's TRADING STATUS over the run (decision 0305's backtest half): each row of this array
    /// of tables is the status from its `at` on, `active` before the first, every order is judged at it by
    /// the live predicate first, and each change is answered by `not_active_policy`. Absent (the default) is
    /// always active, byte-identical.
    #[serde(default)]
    pub trading_status: Vec<ProfileTradingStatus>,
    /// What the run's strategy, every mount of a portfolio, has done for it on each change of the
    /// `trading_status` rows, the live mount's policy: `pause` (the default: its own opening orders
    /// cancelled), `stop` (that, then its `on_stop` and no hook after it) or `keep_running` (nothing), and of a
    /// portfolio mount on its loss-budget latch, which takes the mount out of `Active` as live's does. Stated only
    /// where it can act: beside a schedule, or with a mount's `max_loss`.
    #[cfg_attr(feature = "profile-schema", schemars(with = "Option<String>"))]
    #[serde(default)]
    pub not_active_policy: Option<vike_model::NotActivePolicy>,
    /// Optional REMAP of the series the strategy reads by name (decision 0271): each row is
    /// `"<the name the strategy's code writes>" = "<the series to read instead>"`, both in the input
    /// grammar, `VENUE:SYMBOL:INTERVAL` or `LANE:VENUE:SYMBOL:INTERVAL` (a user's CSV import is the
    /// lane `user-<label>`). A name the code writes works without a row, so absent (the default) reads
    /// every input as its code names it, and a profile written before this table is byte-identical. A
    /// row naming no input the strategy reads is refused when the run builds it
    /// (`crate::run::data_plan::resolve_inputs`).
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// Directory the profile FILE was read from — set by [`ProfileBacktest::from_path`], `None`
    /// for a profile parsed from a string. Relative paths inside the profile (today just
    /// `[exchange.resolution].path`) resolve against it, so a profile + its sidecar CSV move
    /// together instead of depending on the caller's CWD. Never a TOML key (`#[serde(skip)]`).
    #[serde(skip)]
    pub base_dir: Option<PathBuf>,
    /// **The KEPT instrument rows the run reads its per-symbol facts from**: an input's market class (its coverage's
    /// closed-time rule), a symbol's fiat quote (the ledger guard) and an inverse contract's face (the coin ledger).
    /// Asked of the datahub ONCE per run by the door that resolves the profile ([`ProfileBacktest::read_kept_rows`]:
    /// the backtesthub's verbs, its local CLI, the Studio and a study; a sandboxed child asks its hub for them).
    /// Empty (no door asked: a test, an in-process caller) reads every fact as before the lists reached a
    /// backtest. Never a TOML key (`#[serde(skip)]`).
    #[cfg_attr(feature = "profile-schema", schemars(skip))]
    #[serde(skip)]
    pub kept: super::KeptRows,
}

/// Strategy selection: the strategy FILE plus the params table it reads.
///
/// `params` is the [`Params`] table serde reads straight out of `[strategy.params]`; a non-table
/// `params = 5` is a LOAD refusal (a parse error) rather than a bag every reader sees as empty.
/// The retired selection keys `name` and `rhai` are refused before the typed read, with the fix
/// ([`refuse_retired_selection`]).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
// The fields serde never reads, each with the first paragraph of its doc (the schema leaves them out).
#[cfg_attr(feature = "profile-schema", schemars(extend("x-skipped-fields" = [
    {"field": "builder", "why": "How the strategy is built where this process does not build the file \
        itself: set by the door that owns one (a Studio editor buffer, the sandboxed child running a \
        `.rs` file); `ProfileStrategy::build` reads it first. Never a TOML key (`#[serde(skip)]`)."},
    {"field": "source", "why": "The file as a door read it (`ProfileStrategy::read_file`): its text and \
        sha256, which every result records. Never a TOML key (`#[serde(skip)]`)."}
])))]
#[serde(deny_unknown_fields)]
pub struct ProfileStrategy {
    /// The strategy file: its path under the project's `strategies/` folder (`trend/momentum.rs`).
    /// A `.rhai` file runs in this process; a `.rs` file runs in a sandboxed child process. The one
    /// selection key of the backtest and the daemon profile.
    pub file: String,
    #[cfg_attr(
        feature = "profile-schema",
        schemars(with = "ParamsTable", extend("x-default-function" = "default_params"))
    )]
    #[serde(default = "default_params")]
    pub params: Params,
    /// The SDK a `.rs` file is built against for THIS backtest (decision 0296): set, it overrides the
    /// file's own `[strategy] sdk` pin and the box's newest SDK, so one file runs against two SDKs
    /// (`vike-trader strategy sdk-diff`). Absent (the default) builds as the file says. A backtest key
    /// only: a daemon mount follows its file. Refused beside a `.rhai` file, which runs on this vike's
    /// own code.
    #[serde(default)]
    pub sdk: Option<u32>,
    /// How the strategy is built where this process does not build the file itself: set by the
    /// door that owns one (a Studio editor buffer, the sandboxed child running a `.rs` file);
    /// `ProfileStrategy::build` reads it first. Never a TOML key (`#[serde(skip)]`).
    #[cfg_attr(feature = "profile-schema", schemars(skip))]
    #[serde(skip)]
    pub builder: Option<super::strategy_builder::StrategyBuilder>,
    /// The file as a door read it (`ProfileStrategy::read_file`): its text and sha256, which every
    /// result records. Never a TOML key (`#[serde(skip)]`).
    #[cfg_attr(feature = "profile-schema", schemars(skip))]
    #[serde(skip)]
    pub source: Option<StrategySource>,
}

impl ProfileStrategy {
    /// A table naming `file` with `params` and nothing a door sets.
    pub fn new(file: impl Into<String>, params: Params) -> Self {
        ProfileStrategy { file: file.into(), params, sdk: None, builder: None, source: None }
    }

    /// Which language [`Self::file`] is written in, or the refusal of a path that is not a
    /// strategy file inside the `strategies/` folder (`vike_strategy::file::scan::resolve`'s rule:
    /// empty, absolute, climbing out with `..`, or neither `.rs` nor `.rhai`).
    pub fn language(&self) -> Result<StrategyFileLanguage, HarnessError> {
        let path = self.path_under(Path::new(""))?;
        // `resolve` refused every path `language_of` cannot name; Rust is the side never run here.
        Ok(scan::language_of(&path).unwrap_or(StrategyFileLanguage::Rust))
    }

    /// [`Self::file`] as a path under `strategies_dir`, refused as [`Self::language`] says.
    fn path_under(&self, strategies_dir: &Path) -> Result<std::path::PathBuf, HarnessError> {
        scan::resolve(strategies_dir, &self.file)
            .map_err(|e| HarnessError::from(RefusalBacktestProfile::StrategyFilePathRefused { e }))
    }

    /// Read [`Self::file`] into [`Self::source`] from the first of `roots` that holds it (the user's
    /// own folder, then the library: `StrategyRoots::resolve`). A file that cannot be read, or whose
    /// header does not parse, is refused naming the file, never run as another.
    pub fn read_file(&mut self, roots: &StrategyRoots) -> Result<(), HarnessError> {
        let path = roots.resolve(&self.file).map_err(|e| {
            HarnessError::from(RefusalBacktestProfile::StrategyFilePathRefused { e })
        })?;
        // The folder scan lists a link unread; a run reads none either (a wire profile names this).
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(HarnessError::from(RefusalBacktestProfile::StrategyFileIsLink {
                file: self.file.clone(),
            }));
        }
        let text = std::fs::read_to_string(&path).map_err(|e| {
            HarnessError::from(RefusalBacktestProfile::StrategyFileUnreadable {
                file: self.file.clone(),
                path: path.display().to_string(),
                e: e.to_string(),
            })
        })?;
        self.accept_text(text)
    }

    /// [`Self::read_file`] over a text already read: the header's checks over the params, then the text
    /// as [`Self::source`]. The sandboxed child's door, which reads no folder: the hub read the file and
    /// sent its text, and the checks and the recorded sha256 are the same either side. A `.rhai` file's
    /// value its script never reads ([`vike_rhai::param_read_by_script`]: a declared `text` param's) is
    /// refused after the header's checks, never dropped while the script runs its own default.
    pub fn accept_text(&mut self, text: String) -> Result<(), HarnessError> {
        let language = self.language()?;
        let (source, header) = StrategySource::read(text, language).map_err(|e| {
            HarnessError::from(RefusalBacktestProfile::StrategyFileHeaderRefused {
                file: self.file.clone(),
                e,
            })
        })?;
        let refused = refused_params(&header, &self.params);
        if !refused.is_empty() {
            return Err(HarnessError::from(RefusalBacktestProfile::StrategyParamsRefused {
                file: self.file.clone(),
                refused: refused.join("; "),
            }));
        }
        if language == StrategyFileLanguage::Rhai
            && let Some((key, value)) =
                self.params.iter().find(|(k, v)| !vike_rhai::param_read_by_script(k, v))
        {
            let (file, key, value) = (self.file.clone(), key.clone(), value.clone());
            return Err(RefusalBacktestProfile::StrategyParamsValueNotNumberForRhai {
                file,
                key,
                value,
            }
            .into());
        }
        self.source = Some(source);
        Ok(())
    }

    /// **A `[paramscan]` axis is judged by the header as a `[strategy.params]` key is** ([`refused_params`]): an axis
    /// the file does not declare varies nothing, so every row would be one run and its ranking noise; each VALUE, as a
    /// point writes it ([`Self::with_overrides`]), is judged for its type and range, so no point runs a value the file
    /// refuses. A `.rhai` file's value it never reads ([`vike_rhai::param_read_by_script`]) varies nothing either.
    /// Refused before any point runs, in that order, naming the axis. An axis is its param's (`commission.percent` and
    /// `size.order_units` are `commission`'s and `size`'s). A table no door read (a test's stand-in) has no header to
    /// judge by.
    pub(crate) fn refuse_unfit_axes(&self, sweep: &Params) -> Result<(), HarnessError> {
        let Some(header) = self.source.as_ref().and_then(|s| s.header.as_deref()) else {
            return Ok(());
        };
        fn param_of(axis: &str) -> &str {
            axis.split_once('.').map_or(axis, |(param, _)| param)
        }
        let axes = crate::search::paramscan::paramscan_axes(sweep);
        let params: Params =
            axes.iter().map(|(axis, values)| (param_of(axis), (*values).clone())).collect();
        if let Some(refused) = undeclared_params(header, &params) {
            let file = self.file.clone();
            return Err(RefusalBacktestProfile::ParamscanAxisNotDeclared { file, refused }.into());
        }
        let rhai = matches!(self.language(), Ok(StrategyFileLanguage::Rhai));
        let (mut refused, mut unread) = (Vec::new(), None);
        for (axis, values) in &axes {
            let param = param_of(axis);
            for value in values.as_array().into_iter().flatten() {
                let point = self.with_overrides(&[(axis.clone(), value.clone())]);
                let written: Params =
                    point.params.get(param).map(|v| (param, v.clone())).into_iter().collect();
                refused.extend(refused_params(header, &written));
                if rhai && unread.is_none() && !vike_rhai::param_read_by_script(param, value) {
                    unread = Some((axis.clone(), value.clone()));
                }
            }
        }
        // an axis's values refused alike (`fast = [1.5, 2.5]` for an integer) say it once
        refused.dedup();
        let file = self.file.clone();
        if !refused.is_empty() {
            let refused = refused.join("; ");
            return Err(RefusalBacktestProfile::ParamscanAxisValueRefused { file, refused }.into());
        }
        match unread {
            None => Ok(()),
            Some((key, value)) => {
                Err(RefusalBacktestProfile::ParamscanAxisValueNotNumberForRhai { file, key, value }
                    .into())
            }
        }
    }

    /// The size an entry stating none takes in this run, and where it came from: its params' `size`, else the
    /// file header's `[params.size] default`, else 10% of equity (`vike_model::TradeSize::resolve`). A table no
    /// door read (a stand-in built in this process) and a file that declares no `[params.size]` of `type = "size"`
    /// take 10% of equity. `Err` for a `size` that is no size ([`Self::accept_text`] refused it before a run, and an
    /// undeclared one too).
    pub fn trade_size(&self) -> Result<vike_model::TradeSizeChosen, vike_model::RefusalTradeSize> {
        match self.source.as_ref().and_then(|s| s.size_param.as_ref()) {
            Some(default) => {
                vike_model::TradeSize::resolve(self.params.get("size"), default.as_ref())
            }
            None => vike_model::TradeSize::resolve(None, None),
        }
    }

    /// The sha256 a result records: the file's as read, or empty where no door read one (a
    /// stand-in built in this process).
    pub fn sha256(&self) -> &str {
        self.source.as_ref().map_or("", |s| s.sha256.as_str())
    }

    /// The SDK the file's artifact was BUILT against ([`StrategySource::sdk`], read off the artifact the
    /// sandboxed child loaded), `None` where none was recorded: what a result records beside
    /// [`Self::sha256`]. Not [`Self::sdk`], the SDK a profile ASKS for.
    pub fn built_sdk(&self) -> Option<u32> {
        self.source.as_ref().and_then(|s| s.sdk)
    }

    /// A `.rhai` file no door read: this process was handed a path, never its text.
    pub(crate) fn unread_file(&self) -> HarnessError {
        HarnessError::from(RefusalBacktestProfile::StrategyFileNotRead { file: self.file.clone() })
    }

    /// A `.rhai` file whose script does not compile.
    pub(crate) fn rhai_compile_error(&self, error: &str) -> HarnessError {
        HarnessError::from(RefusalBacktestProfile::StrategyFileRhaiCompileError {
            file: self.file.clone(),
            error: error.to_string(),
        })
    }

    /// A `.rs` file reached a door that has no sandboxed child to run it in. The seam the sandbox
    /// route fills: that door hands the run to a child, whose own harness is given the builder.
    pub(crate) fn no_sandbox_route(&self) -> HarnessError {
        HarnessError::from(RefusalBacktestProfile::StrategyFileNoSandboxRoute {
            file: self.file.clone(),
        })
    }

    /// Whether this table is a `.rs` file no door handed a builder: every build of it in this process is
    /// [`Self::no_sandbox_route`] (`Self::build_on`, `Self::build_core`), so nothing it declares (its inputs) is
    /// ever named here. A hub's door: the file runs in its sandboxed child, which is handed the builder.
    pub(crate) fn built_elsewhere(&self) -> bool {
        self.builder.is_none() && matches!(self.language(), Ok(StrategyFileLanguage::Rust))
    }
}

/// **The keys of `params` the file's header does not declare**, in a refusal's words naming what it reads; `None`
/// when it declares them all. The cost params every file has, and their retired keys, are the run's, judged where
/// they are read (`super::costs`, whose grammar refuses a retired key with its new form), never here. The one law of
/// a key's NAME that `[strategy.params]` ([`ProfileStrategy::accept_text`]) and a `[paramscan]` axis
/// ([`ProfileStrategy::refuse_unfit_axes`]) are judged by.
fn undeclared_params(header: &StrategyFileHeader, params: &Params) -> Option<String> {
    let mut unknown = header.unknown_params(params);
    unknown.retain(|key| !vike_model::is_cost_key(key));
    (!unknown.is_empty()).then(|| {
        let (unknown, reads) = (unknown.join(", "), header.readable_keys());
        format!("{unknown} not declared by the file's header (it reads {reads})")
    })
}

/// **The header's load-time refusals over `params`** (`vike_strategy::file`'s format note), each in its own words: a
/// `size` that is no size or that the header does not declare (taken out of the checks after it once refused, so they
/// never say it twice), a key it does not declare ([`undeclared_params`]), a value of the wrong type, a value outside
/// its range. An unmet `needs` is reported by the live mount, never refused (today's gate rule). A header declares no
/// cost param, so the type and range checks never judge one. The one law of a VALUE that `[strategy.params]`
/// ([`ProfileStrategy::accept_text`]) and each `[paramscan]` axis value ([`ProfileStrategy::refuse_unfit_axes`]) are
/// judged by.
fn refused_params(header: &StrategyFileHeader, params: &Params) -> Vec<String> {
    let mut params = params.clone();
    let mut refused: Vec<String> = Vec::new();
    if let Err(size) = header.trade_size(&params) {
        refused.push(size.to_string());
        params.remove("size");
    }
    refused.extend(undeclared_params(header, &params));
    refused.extend(header.mistyped_params(&params).iter().map(ToString::to_string));
    refused.extend(header.out_of_range_params(&params).iter().map(ToString::to_string));
    refused
}

/// The keys the trading names renamed (`vike_model::PROFILE_KEY_RENAMES`) that a backtest profile
/// carries — `[risk]`, `[account]`, `[exchange.resolution]` and `[report]` — whose dotted path names a value in
/// `doc`.
fn renamed_keys_in(
    doc: &toml::Table,
) -> impl Iterator<Item = (&'static vike_model::ProfileKeyRename, &toml::Value)> {
    vike_model::PROFILE_KEY_RENAMES
        .iter()
        .filter(|rename| {
            ["risk.", "account.", "exchange.", "report."]
                .iter()
                .any(|table| rename.old.starts_with(table))
        })
        .filter_map(move |rename| {
            let mut keys = rename.old.split('.');
            let mut value = keys.next().and_then(|key| doc.get(key));
            for key in keys {
                value = value.and_then(|v| v.get(key));
            }
            value.map(|value| (rename, value))
        })
}

/// A renamed key's number as TOML wrote it, the text `vike_model::ProfileKeyRename::new_value` moves.
fn number_text(value: &toml::Value) -> String {
    match value {
        toml::Value::Float(f) => f.to_string(),
        other => other.to_string(),
    }
}

/// **A key the trading names renamed, refused BY NAME before the typed read** (the
/// `crate::run::costs::refuse_run_level_costs` pattern): the words name the new key and its number,
/// moved where the scale changed (`required_free_buying_power_percent = 0.05` is told to write
/// `equity_reserve_percent = 5`). The old key is never read and no alias is kept; a SAVED run's
/// profile is moved instead ([`renamed_profile_text`]).
pub(crate) fn refuse_renamed_keys(doc: &toml::Table) -> Result<(), HarnessError> {
    let Some((rename, value)) = renamed_keys_in(doc).next() else { return Ok(()) };
    let text = number_text(value);
    let scale = match rename.times_pow10 {
        2 => " (a percent now: the old fraction × 100)",
        3 => " (milliseconds now: the old seconds × 1000)",
        _ => "",
    };
    Err(HarnessError::from(RefusalBacktestProfile::ProfileKeyRenamed {
        old: rename.old.to_string(),
        new: rename.new.to_string(),
        value: rename.new_value(&text).unwrap_or(text),
        scale: scale.to_string(),
    }))
}

/// **A SAVED run's profile text with every renamed key moved to its new name** — what a run saved
/// before the trading names is re-read through (`crate::run::equity_log::rebuild_curve`), so it stays
/// readable as it was; every NEW run is refused instead ([`refuse_renamed_keys`]). Each number is moved
/// by `vike_model::ProfileKeyRename::new_value` (a decimal shift, never a float product). Borrowed
/// when the text carries no old key (or does not parse: the reader refuses it in its own words). A saved run's
/// lower-case `account.margin_mode` is NOT moved: it is a word no mode has, so the rebuild refuses it in words
/// ([`account_config::refuse_unknown_margin_mode`]), as a new run's.
pub(crate) fn renamed_profile_text(text: &str) -> std::borrow::Cow<'_, str> {
    let Ok(mut doc) = text.parse::<toml::Table>() else { return text.into() };
    let moves: Vec<(&vike_model::ProfileKeyRename, toml::Value)> = renamed_keys_in(&doc)
        .map(|(rename, value)| {
            let moved = rename.new_value(&number_text(value)).and_then(|now| {
                if now.contains('.') {
                    now.parse().ok().map(toml::Value::Float)
                } else {
                    now.parse().ok().map(toml::Value::Integer)
                }
            });
            (rename, moved.unwrap_or_else(|| value.clone()))
        })
        .collect();
    if moves.is_empty() {
        return text.into();
    }
    for (rename, value) in moves {
        let (table_path, old_key) = rename.old.rsplit_once('.').unwrap_or(("", rename.old));
        let new_key = rename.new.rsplit_once('.').map_or(rename.new, |(_, key)| key);
        let mut table = Some(&mut doc);
        for key in table_path.split('.') {
            table = table.and_then(|t| t.get_mut(key)).and_then(toml::Value::as_table_mut);
        }
        if let Some(table) = table {
            table.remove(old_key);
            table.insert(new_key.to_string(), value);
        }
    }
    toml::to_string(&doc).map_or(text.into(), Into::into)
}

/// The retired selection keys, refused BEFORE the typed read so the refusal carries the fix
/// rather than serde's "unknown field": `[strategy] name` (a registry name; `"rhai"` with an
/// inline `src`) and `[strategy] rhai` (the daemon's old script path). One key, `file`, selects
/// a strategy now. `roots`, where a door knows them, are scanned for the file the old name meant.
pub(crate) fn refuse_retired_selection(
    doc: &toml::Table,
    roots: Option<&StrategyRoots>,
) -> Result<(), HarnessError> {
    let Some(strategy) = doc.get("strategy").and_then(toml::Value::as_table) else {
        return Ok(());
    };
    if let Some(name) = strategy.get("name") {
        let name = name.as_str().unwrap_or_default();
        if name == "rhai" {
            return Err(HarnessError::from(RefusalBacktestProfile::StrategyNameRhaiNoLongerRead));
        }
        let found = roots.and_then(|roots| retired_name_file(roots, name));
        let file = found.unwrap_or_else(|| format!("<folder>/{name}.rs"));
        return Err(HarnessError::from(RefusalBacktestProfile::StrategyNameNoLongerRead {
            name: name.to_string(),
            file,
        }));
    }
    if let Some(path) = strategy.get("rhai") {
        let path = path.as_str().unwrap_or_default();
        return Err(HarnessError::from(RefusalBacktestProfile::StrategyRhaiNoLongerRead {
            path: path.to_string(),
        }));
    }
    Ok(())
}

/// The file of `roots` a retired `name` meant: the first one the scan lists whose file name is
/// `<name>.rs` or `<name>.rhai`.
fn retired_name_file(roots: &StrategyRoots, name: &str) -> Option<String> {
    let wanted = [format!("{name}.rs"), format!("{name}.rhai")];
    roots.scan(None, None).files.into_iter().map(|entry| entry.path).find(|path| {
        let file = path.rsplit('/').next().unwrap_or(path);
        wanted.iter().any(|w| w == file)
    })
}

fn default_params() -> Params {
    Params::new()
}

impl ProfileBacktest {
    /// Parse + validate a profile from a TOML string. A key the trading names renamed is refused
    /// first, in words naming the new key and its number (`refuse_renamed_keys`); the run-level
    /// cost keys a strategy param replaced are refused next, in words naming the param (`crate::run::costs`'s
    /// `refuse_run_level_costs`), rather than as the type error the typed read would give them, and so
    /// are a heard stream's negative `delay_ms` (`data_cfg`'s `refuse_invalid_delays`) and a
    /// `[strategy]` table beside `[[mounts]]` (`mounts_config`'s `refuse_strategy_beside_mounts`).
    pub fn from_toml_str(s: &str) -> Result<Self, HarnessError> {
        Self::parse(s, None)
    }

    /// [`Self::from_toml_str`] for a process holding a project: a retired `name` is answered with
    /// the file the scan of `roots` finds. The door then reads the strategy file itself
    /// ([`ProfileStrategy::read_file`]), or hands a builder where it builds a `.rs` file another way.
    pub fn from_toml_str_in(s: &str, roots: &StrategyRoots) -> Result<Self, HarnessError> {
        Self::parse(s, Some(roots))
    }

    fn parse(s: &str, roots: Option<&StrategyRoots>) -> Result<Self, HarnessError> {
        if let Ok(doc) = s.parse::<toml::Table>() {
            refuse_renamed_keys(&doc)?;
            account_config::refuse_unknown_margin_mode(&doc)?;
            super::costs::refuse_run_level_costs(&doc)?;
            refuse_retired_selection(&doc, roots)?;
            mounts_config::refuse_strategy_beside_mounts(&doc)?;
            data_cfg::refuse_invalid_delays(&doc)?;
        }
        let profile: ProfileBacktest =
            toml::from_str(s).map_err(|e| HarnessError::Parse(e.to_string()))?;
        profile.validate()?;
        Ok(profile)
    }

    /// Parse + validate a profile from a file on disk, handing back the TEXT it was parsed from.
    ///
    /// Records the file's directory as [`Self::base_dir`] so relative sidecar paths (e.g.
    /// `[exchange.resolution].path`) resolve next to the profile rather than against the caller's CWD.
    ///
    /// ⚠ **The text is returned rather than discarded so a run record can store the bytes that
    /// actually drove the run.** Re-reading the file at persist time would be a different read: an
    /// operator editing a profile while a long backtest runs is ordinary, and a record holding
    /// bytes the run did NOT use is worse than no record, because it looks authoritative.
    pub fn from_path_with_text(path: &Path) -> Result<(Self, String), HarnessError> {
        let s = std::fs::read_to_string(path)
            .map_err(|e| HarnessError::Io(format!("{}: {e}", path.display())))?;
        let mut profile = Self::from_toml_str(&s)?;
        profile.base_dir = path.parent().map(Path::to_path_buf);
        Ok((profile, s))
    }

    /// Parse + validate a profile from a file on disk. [`Self::from_path_with_text`] when the
    /// caller also wants the text; this is the door for callers that do not, and it DELEGATES so
    /// there is one parse and one `base_dir` rule rather than two.
    pub fn from_path(path: &Path) -> Result<Self, HarnessError> {
        Self::from_path_with_text(path).map(|(profile, _)| profile)
    }

    /// Resolve `data.from`/`data.to` to an inclusive epoch-ms [`TimestampRange`]. An EMPTY bound is an
    /// open end, the shape of a Studio slice with no edge (`vike_studio_core::studio_profile`, which writes a Studio
    /// run's profile since the research-cloud plan's row 5.4).
    pub fn range(&self) -> Result<TimestampRange, HarnessError> {
        let bound = |s: &str| (!s.is_empty()).then(|| parse_timestamp(s)).transpose();
        Ok(TimestampRange { start: bound(&self.data.from)?, end: bound(&self.data.to)? })
    }
}

impl ProfileBacktest {
    /// True if `paramscan` is present and non-empty — the marker that this profile expands into a
    /// parameter grid ([`crate::search::paramscan::expand_paramscan`]) rather than running as a single backtest.
    ///
    /// ⚠ **NOT to be confused with `vike_data::store::removal::SeriesSelector::is_sweep`**, which is a
    /// different concept in a different crate and, until this rename, wore the identical bare name
    /// and call syntax: how broadly a data-store DELETION selector reaches. That one is a
    /// bulk-delete safety gate and KEEPS its name — `crates/vike-datahub/src/server/delete.rs`'s
    /// `delete_series_verb` still calls `selector.is_sweep()`, and a mechanical rename that took
    /// both would have silently re-scoped a bulk delete. This one is the parameter search, and
    /// renaming it is what disambiguates the two. Both spellings COMPILE at either site, so the
    /// only thing separating them is which meaning was intended.
    pub fn is_paramscan(&self) -> bool {
        self.paramscan.as_ref().is_some_and(|t| !t.is_empty())
    }

    /// **Ask `store` for the KEPT rows this run reads, once** ([`Self::kept`]), and for the operator's share splits:
    /// the door's call where it resolves the profile, before anything runs. Only the venues the run reads are asked
    /// (`crate::run::data_plan::kept_venues`), every venue's when they cannot be named here, and the rows remember
    /// which (`super::KeptRows::asked`): a lookup of any other venue is refused, never answered "no row". Of a venue
    /// whose lookups are named (`crate::run::data_plan::kept_venues_and_names`) the store hands only the rows those
    /// names read (`vike_catalog::kept_rows_of_names`). The profile's symbols are first read as decision 0290 reads a
    /// name, each becoming its STORE name (`super::KeptRows::store_name`). A run
    /// under `exchange.snap_to_properties` also reads each polymarket token's recorded facts, its row for the fill grid
    /// (`super::KeptRows::with_recorded_facts`, PM-2).
    ///
    /// # Errors
    /// [`HarnessError::Data`] for a symbol its venue's kept list names no instrument by, or a token's facts the store
    /// could not read.
    pub fn read_kept_rows(
        &mut self,
        store: &dyn vike_data::HistoryStore,
    ) -> Result<(), HarnessError> {
        let asked = crate::run::data_plan::kept_venues_and_names(self);
        let (kept, splits) = match &asked {
            Some((venues, names)) => store.kept_instruments_and_splits_of_names(venues, names),
            None => store.kept_instruments_and_splits(),
        };
        let venues = asked.map(|(venues, _)| venues);
        self.hold_kept_rows(kept, splits.as_ref().map(Option::as_deref))?;
        self.kept = std::mem::take(&mut self.kept).with_asked(venues.as_deref());
        if self.exchange.snap_to_properties {
            let series: Vec<(String, String)> =
                self.data.resolved_series().into_iter().map(|s| (s.venue, s.symbol)).collect();
            self.kept = std::mem::take(&mut self.kept).with_recorded_facts(store, &series).map_err(|e| {
                let words = format!(
                    "exchange.snap_to_properties is on and a polymarket token's recorded facts could not be \
                     read ({e}). Nothing ran"
                );
                HarnessError::store_read(&e, words)
            })?;
        }
        Ok(())
    }

    /// [`Self::read_kept_rows`] over the store's two answers already in hand: what a host that asks once for many
    /// runs (a study's sims) resolves each run's profile with.
    ///
    /// An `account.multipliers` key naming a data symbol as the profile typed it follows that symbol to its store
    /// name, the exact name the engine matches a row by, and so does a `[[mounts]]` entry's slot (`SYMBOL` or
    /// `SYMBOL@account`, as the profile typed it). The profile is then validated again with the rows in hand,
    /// so a rule that reads a kept row (a stated multiplier against the catalog's unit: an ibkr stock's, decision
    /// 0290, is its row's) is answered, and the keys are judged against the store names.
    ///
    /// # Errors
    /// [`Self::read_kept_rows`]', and [`Self::validate`]'s first refusal over the store names and the held rows.
    pub fn hold_kept_rows(
        &mut self,
        lists: Result<Option<Vec<vike_model::Instrument>>, vike_data::HistoryStoreError>,
        splits: Result<Option<&[vike_model::StockSplit]>, &vike_data::HistoryStoreError>,
    ) -> Result<(), HarnessError> {
        let typed: Vec<(String, String)> =
            self.data.resolved_series().into_iter().map(|s| (s.leg_name(), s.symbol)).collect();
        super::kept_rows::read_store_names(
            &mut self.data,
            lists.as_ref().ok().and_then(Option::as_deref),
        )?;
        let resolved = self.data.resolved_series();
        let series: Vec<(String, String)> =
            resolved.iter().map(|s| (s.venue.clone(), s.symbol.clone())).collect();
        for ((_, typed), store) in typed.iter().zip(&resolved) {
            if *typed != store.symbol
                && let Some(multiplier) = self.account.multipliers.remove(typed)
            {
                self.account.multipliers.insert(store.symbol.clone(), multiplier);
            }
        }
        // A mount names a slot as the profile typed it, so it follows the slot to its store name too.
        for symbol in self.mounts.iter_mut().flat_map(|m| m.symbols.iter_mut()) {
            if let Some(at) = typed.iter().position(|(leg, _)| leg == symbol) {
                *symbol = resolved[at].leg_name();
            }
        }
        self.kept = super::KeptRows::answered(lists, &series).with_splits(splits);
        self.validate()
    }
}

/// Resolve [`ProfileBacktestRun::decide`] to the engine's own [`DecideMode`].
///
/// A FREE function taking the raw string rather than a `&self` method beside
/// a method on the section, for one mechanical reason worth stating so nobody "tidies" it
/// back: `crates/vike-backtest/tests/engine_cfg_reaches_the_engine.rs` requires the literal
/// `profile.<section>.<field>` to appear as a WHOLE identifier at each construction site, and
/// `profile.run.decide_mode()` is `decide` followed by `_` — not an identifier boundary, so the
/// gate reads the field as unreached and the only cure is a hand-written exemption row in a crate
/// this one cannot see. Passing the value (`decide_mode(profile.run.decide.as_deref())`) leaves
/// the read spelled the way the gate can check, at no cost to the parse.
///
/// Absent ⇒ [`DecideMode::Sequential`], byte-identical to before the key existed. An unrecognised
/// spelling is REFUSED rather than falling back: falling back would hand a typo the default and
/// report success, and the whole point of the key is that a run says out loud which of the two
/// cross-section answers it computed.
pub(crate) fn decide_mode(raw: Option<&str>) -> Result<DecideMode, HarnessError> {
    let Some(raw) = raw else {
        return Ok(DecideMode::Sequential);
    };
    let other = raw.trim().to_ascii_lowercase();
    DecideMode::from_word(&other)
        .ok_or(HarnessError::from(RefusalBacktestProfile::RunDecideUnknown { other }))
}

/// **The symbols the run judges by the spot law** (`vike_simulator::StrategyEngineConfig::cash_symbols`: a sale past the long is
/// refused, in the live engine's words), over [`ProfileAccount::margin_mode`] (the profile's parse read it, so a word that is
/// no mode never gets here). `Cash` stated: every symbol of `series`. `Cross` WRITTEN OUT: none, the old
/// margin account (a short on a spot pair fills). Absent (the spot rule, owner 2026-11-11: backtest, paper and live
/// apply one spot law): every series `vike_catalog::books_cash` names (a series whose NAME says spot, the rule the live
/// mount and the paper builders read, and every series of a venue whose ONLY margin mode is `Cash`: polymarket's
/// outcome tokens, which live never shorts), none for a run of derivatives only, byte-identical to before the rule.
/// `Isolated` is a mode vike does not run: `validate` refuses it at load, and a profile built by hand that
/// skipped `validate` is refused here, in the same words, never read as a margin account.
pub(crate) fn cash_symbols(
    mode: Option<vike_model::MarginMode>,
    series: &[crate::run::tick_replay::ProfileDataSeries],
) -> Result<Vec<String>, HarnessError> {
    account_config::refuse_isolated_margin(mode)?;
    match mode {
        Some(vike_model::MarginMode::Cash) => Ok(series.iter().map(|s| s.leg_name()).collect()),
        // `Isolated` never gets here: refused above.
        Some(vike_model::MarginMode::Cross | vike_model::MarginMode::Isolated) => Ok(Vec::new()),
        None => Ok(series
            .iter()
            .filter(|s| vike_catalog::books_cash(&s.venue, &s.symbol))
            .map(|s| s.leg_name())
            .collect()),
    }
}

/// Parse a `from`/`to` field, with this module's error: `vike_data::store::hist::parse_timestamp`'s grammar.
fn parse_timestamp(s: &str) -> Result<i64, HarnessError> {
    vike_data::store::hist::parse_timestamp(s).map_err(HarnessError::Parse)
}

#[cfg(test)]
use crate::run::tick_replay::SeriesKind;
#[cfg(test)]
use vike_fills::queue_model::QueueModelKind;
#[cfg(test)]
use vike_simulator::FillModelKind;

#[cfg(test)]
mod tests;
