//! The run directory's document TYPES — what each document and section holds, and the manifest's common half.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use vike_model::OrderDrop;

#[cfg(doc)]
use super::{
    CONFIG_SECTION, DAY_STAMPS_SECTION, EQUITY_CURVE_SECTION, EQUITY_LOG_SECTION, FORECASTS_FILE,
    ID_FINGERPRINT_LEN, KEPT_SECTION, MANIFEST_SCHEMA, MAX_EQUITY_SAMPLES, POINTS_SECTION,
    REPORT_FILE, RunWriter, SCRIPT_OUTPUT_FILE, SERIES_FILE, SERIES_SCHEMA, TRADES_FILE,
    TRADES_SECTION, create_run_dir, decimate, run_id_at, write_run_with,
};
use super::{FORECASTS_SCHEMA, MAX_FORECASTS, MAX_TRADES, TRADES_SCHEMA};

/// What the PRODUCING BINARY can say about its own build — the parameter shape that lets a library
/// record a commit it cannot resolve itself.
///
/// ⚠ **A parameter rather than a `vike-buildinfo` dependency, and that is an argued decision rather
/// than an omission.** `vike-buildinfo` resolves its facts at COMPILE time from its own build
/// script, which reruns whenever HEAD moves — so a normal dependency from this crate would rebuild
/// the simulator and everything stacked on it on every commit, with the cost landing on the inner
/// loop. `crates/vike-buildinfo/tests/identity_adoption.rs`'s `WITHOUT_IDENTITY` declares that
/// exemption and states that reason. `crates/vike-study-runner/src/study_run.rs`'s
/// `StudyRunRequest` already solves the same problem the same way.
///
/// ⚠ Shelling `git rev-parse` here instead would answer about the WORKING DIRECTORY rather than
/// about the binary — exactly the confusion `vike-buildinfo` exists to end.
///
/// Both halves are `Option` because a producer can know one and not the other, and because
/// `vike_buildinfo::GIT_SHA` is not always a commit: it is the literal `"unknown"` when it could not
/// be resolved, and the literal `"frozen"` in a CI or verification-lane DEBUG build under the
/// freeze switch (`crates/vike-buildinfo/build.rs`'s module doc). A caller converts BOTH to `None`
/// rather than writing either word into a manifest field a reader would take for a commit —
/// `crates/vike-backend/src/lib.rs`'s `manifest_git_sha` is that filter for the one producer that links the
/// identity crate.
#[derive(Clone, Copy, Debug, Default)]
pub struct BuildStamp<'a> {
    /// The commit, short form. Fills [`RunManifest::git_sha`] — the COMMON field a listing renders
    /// a column from.
    pub git_sha: Option<&'a str>,
    /// The whole identity line — commit, tree state, build timestamp, rustc and target. Nests under
    /// [`RunManifest::detail`], because only the sha is a question every kind answers.
    pub summary: Option<&'a str>,
}

/// Which config produced a run — the identity question every listing asks and no kind can answer
/// for another. Both halves are optional: a producer driven by flags alone has no file to name, and
/// a config file need not carry a label.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunConfig {
    /// The config FILE, spelled as the operator spelled it on the command line — deliberately NOT
    /// canonicalized. A canonical path answers about the box the run happened on; the operator's
    /// own spelling is what they can paste back to reproduce it.
    pub path: Option<String>,
    /// A short human label for that config when it carries one (a backtest profile's `name`).
    pub name: Option<String>,
}

/// The counters that tell a ZERO-TRADE run apart from a BROKEN one.
///
/// ⚠ These are the half a "keep the curve and the ledger" record would silently throw away, and
/// they are the half an operator actually needs: every one of them exists because the engine's
/// answer ("no trades") is identical whether the strategy never signalled, the tape never printed,
/// the venue was closed, the warm-up never completed or a gate refused every order. They are
/// already computed and already carried on the result; today they die when `run` returns.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunDiagnostics {
    /// The warm-up requirement the run GATED on, in bars/ticks; `0` = none. The EFFECTIVE number
    /// — the engines resolve `max(configured floor, Strategy::warmup())` once and gate on that —
    /// so a profile-declared warm-up reads here as well as a strategy-declared one.
    #[serde(default)]
    pub warmup: usize,
    /// SL+TP both-hit resolutions (event engines only).
    #[serde(default)]
    pub intrabar_both_hit: u32,
    /// Market orders the stale-price wait discipline DEFERRED rather than filling against stale
    /// data. Always `0` when that knob is unset.
    #[serde(default)]
    pub stale_deferrals: u64,
    /// Fills at which a CONFIGURED impact model charged nothing because the market context it
    /// needs could not be measured from the series — the engine falls back to flat slippage, so the
    /// run comes back priced without the model and nothing says so.
    #[serde(default)]
    pub impact_unpriced: u64,
    /// Fills the session gate skipped because the venue was closed.
    #[serde(default)]
    pub session_deferrals: u64,
    /// Reversals refused for falling below the instrument's minimum size.
    #[serde(default)]
    pub below_min_reversals: u64,
    /// Every gate-dropped order, in the order the engine pushed them.
    #[serde(default)]
    pub dropped: Vec<OrderDrop>,
    /// When each of [`Self::dropped`] was refused, epoch ms, aligned by index
    /// (`vike_analytics::TradingRecordSimulator::dropped_at`). Absent from a record written before
    /// 2026-11-19, and when the engine stamped none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped_at: Vec<i64>,
    /// Order fills the engine booked as MAKER, and its taker twin below — the REALISED maker/taker
    /// mix, and the only thing on disk that can tell a commission schedule that MATTERED from one that was
    /// resolved and never touched.
    ///
    /// ⚠ It records the classification the COMMISSION was charged under, which the engines set from the
    /// order KIND rather than from crossing aggressiveness. Reporting a second derivation would be
    /// a second opinion about a number already spent. `0` for every vector-kernel run.
    #[serde(default)]
    pub maker_fills: u64,
    /// Order fills the engine booked as TAKER — the other half of [`Self::maker_fills`].
    #[serde(default)]
    pub taker_fills: u64,
    /// TOTAL per-fill commission charged, in cash units, signed (a rebate-bearing schedule
    /// contributes negative terms). Summed from what the engine debited, never recomputed — so a
    /// reader comparing it against a claimed commission schedule is reading what the run charged.
    ///
    /// Distinct from the run report's funding figure, which is a CARRY cashflow and not a
    /// commission, and from the per-trade `fees` apportioned across closed round-trips (empty when
    /// a kernel ran with `build_trades = false`). `fees_paid` in a series a build before the commission rename saved.
    #[serde(default, alias = "fees_paid")]
    pub commissions_paid: f64,
}

/// A run's EQUITY SERIES and its diagnostic counters — [`SERIES_FILE`]'s content.
///
/// # The invariant, and why it is checkable rather than conventional
///
/// [`Self::equity`] and [`Self::equity_timestamp`] are parallel vectors, which is the shape that produces
/// silently-misaligned artifacts. So the document declares ONE rule and [`Self::is_aligned`] lets
/// any reader check it: `equity_timestamp` is either the SAME LENGTH as `equity` or EMPTY. Empty is a real
/// state — `vike_analytics::TradingRecord::equity_timestamp` is documented as "empty when not
/// tracked", which the vector kernels are — and it is a different answer from "timestamped at
/// zero".
///
/// # Per-bar returns are DERIVED, never stored
///
/// `vike_analytics::metrics::returns` SKIPS zero-denominator steps, so a returns vector is NOT
/// index-alignable with either vector above: `returns(&c).len()` is not `c.len() - 1` in general.
/// Persisting it beside timestamps of a different length would be a misaligned artifact by
/// construction, and persisting it WITH its own timestamps would be a third copy of information the
/// curve already carries exactly. A reader derives returns from [`Self::equity`] with the same
/// function the report's Sharpe was computed through, which is also the only way the two can be
/// guaranteed to agree.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunSeries {
    /// [`SERIES_SCHEMA`] at write time; `0` in a document written before the field existed.
    #[serde(default)]
    pub schema: u32,
    /// The kept equity samples. Thinned by [`decimate`] when the run exceeded
    /// [`MAX_EQUITY_SAMPLES`] — see [`Self::stride`].
    pub equity: Vec<f64>,
    /// The timestamp of each kept sample, or EMPTY — see this type's invariant.
    #[serde(default)]
    pub equity_timestamp: Vec<i64>,
    /// Per-symbol cumulative PnL curves, thinned at the SAME stride so their indices still line up
    /// with [`Self::equity`]. Empty for a single-symbol or vector run.
    #[serde(default)]
    pub per_symbol_equity: Vec<(String, Vec<f64>)>,
    /// The equity of the benchmark the profile named (`report.benchmark`, `vike_analytics::TradingRecord::benchmark_curve`),
    /// thinned at the SAME stride so its indices line up with [`Self::equity`] too. Empty, and left out of the document,
    /// for a run that named none, so its series is byte-identical.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub benchmark_equity: Vec<f64>,
    /// The stride [`decimate`] used. `1` means the curve is WHOLE and a statistic recomputed from
    /// it is exact; anything higher means it was thinned and a recomputed drawdown can be shallower
    /// than [`REPORT_FILE`]'s. `0` means nothing was kept.
    pub stride: usize,
    /// How many samples the run actually produced, before thinning.
    pub source_len: usize,
    /// See [`RunDiagnostics`].
    #[serde(default)]
    pub diagnostics: RunDiagnostics,
}

impl RunSeries {
    /// The document's one invariant: `equity_timestamp` is either the same length as `equity` or empty.
    /// A reader asserts this rather than trusting it, because two parallel vectors of different
    /// lengths are the failure mode this shape exists to make visible.
    pub fn is_aligned(&self) -> bool {
        self.equity_timestamp.is_empty() || self.equity_timestamp.len() == self.equity.len()
    }
}

/// A run's closed-trade LEDGER — [`TRADES_FILE`]'s content, and [`TRADES_SECTION`]'s (which may keep more than
/// [`MAX_TRADES`] of them).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunTrades {
    /// [`TRADES_SCHEMA`] at write time; `0` in a document written before the field existed.
    #[serde(default)]
    pub schema: u32,
    /// The kept trades, a CHRONOLOGICAL PREFIX when [`Self::source_len`] exceeds this length.
    /// Never a sample — [`MAX_TRADES`] carries the argument.
    pub trades: Vec<vike_model::Trade>,
    /// How many trades the run actually closed.
    pub source_len: usize,
}

impl RunTrades {
    /// The ledger of a run that closed `trades`, bounded to [`MAX_TRADES`] as a chronological prefix: the one bound the
    /// engine's `persist_run`, the daemon's saved run and the ledger a sandboxed run's hub makes from its held trades
    /// all apply.
    pub fn bounded(trades: &[vike_model::Trade]) -> Self {
        RunTrades {
            schema: TRADES_SCHEMA,
            trades: trades.iter().take(MAX_TRADES).cloned().collect(),
            source_len: trades.len(),
        }
    }
}

/// The forecasts a run's strategy PUBLISHED (book W35, `vike_model::OrderBroker::publish_forecast`) —
/// [`FORECASTS_FILE`]'s content. A producer writes it only when there is one: a run whose strategy
/// published none leaves no file, so its directory is what it always was.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RunForecasts {
    /// [`FORECASTS_SCHEMA`] at write time.
    #[serde(default)]
    pub schema: u32,
    /// The kept forecasts in publishing order, a CHRONOLOGICAL PREFIX when [`Self::source_len`]
    /// exceeds this length, never a sample: [`MAX_FORECASTS`] carries the argument.
    pub forecasts: Vec<vike_model::ForecastRow>,
    /// How many forecasts the run published.
    pub source_len: usize,
}

impl RunForecasts {
    /// The document of a run that published `forecasts`, bounded to [`MAX_FORECASTS`] as a chronological
    /// prefix; `None` when it published none (such a run writes no [`FORECASTS_FILE`]). The one bound both
    /// backtest producers apply (the engine's `persist_run`, the daemon's saved run).
    pub fn bounded(forecasts: &[vike_model::ForecastRow]) -> Option<Self> {
        (!forecasts.is_empty()).then(|| RunForecasts {
            schema: FORECASTS_SCHEMA,
            forecasts: forecasts.iter().take(MAX_FORECASTS).cloned().collect(),
            source_len: forecasts.len(),
        })
    }
}

/// The optional parts a producer writes BESIDE its report, each its own section or file of the run.
///
/// A struct rather than a parameter each so [`write_run_with`] keeps the ONE transaction — every part with the
/// manifest — instead of handing a producer a side door it could call afterwards.
#[derive(Default)]
pub struct RunExtras<'a> {
    /// The resolved config, verbatim. See [`CONFIG_SECTION`].
    pub config_toml: Option<&'a str>,
    /// See [`RunSeries`].
    pub series: Option<&'a RunSeries>,
    /// See [`RunTrades`] and [`TRADES_SECTION`]: every trade a summarized run's reads page, or a whole run's bounded
    /// ledger.
    pub trades: Option<&'a RunTrades>,
    /// See [`RunForecasts`]: `None` for a run that published none.
    pub forecasts: Option<&'a RunForecasts>,
    /// See [`RunEquityCurve`]: `None` for a run that keeps no whole curve.
    pub equity_curve: Option<&'a RunEquityCurve>,
    /// [`EQUITY_LOG_SECTION`]'s bytes: `None` for a run that keeps no event log (every run but a summarized single bar
    /// run the log covers, which keeps no [`Self::equity_curve`] then).
    pub equity_log: Option<&'a [u8]>,
    /// [`DAY_STAMPS_SECTION`]'s bytes: `None` for a run that keeps no event log.
    pub day_stamps: Option<&'a [u8]>,
    /// [`KEPT_SECTION`]'s bytes: `None` for a run that may not answer again.
    pub kept: Option<&'a [u8]>,
    /// [`POINTS_SECTION`]'s bytes: `None` for a run that holds no summarized point.
    pub points: Option<&'a [u8]>,
    /// [`SCRIPT_OUTPUT_FILE`]'s bytes: `None` for a run whose script wrote nothing.
    pub script_output: Option<&'a [u8]>,
    /// What the runs list shows of the run ([`crate::RunWriter::listing`]): `None` lists its numbers absent.
    pub listing: Option<&'a crate::RunListing>,
    /// The text of the strategy file the run ran ([`RunWriter::strategy_text`], read as [`crate::SOURCE_FILE`]): `None`
    /// for a run whose producer holds none (a portfolio, a study).
    pub strategy_text: Option<&'a str>,
    /// A study's ARTIFACTS, each a file of the run by its name (`model.txt`, `model.onnx`, …): empty for every other
    /// run. A name in [`crate::RESERVED_FILES`] is the producer's to refuse first.
    pub artifacts: &'a [(&'a str, &'a [u8])],
}

/// A run's WHOLE equity curve — [`EQUITY_CURVE_SECTION`]'s content: every step's equity and, when the run
/// tracked them, its timestamp (empty otherwise), never thinned.
///
/// On disk ([`Self::to_bytes`]): the eight bytes of [`Self::MAGIC`], the two lengths as little-endian `u64`,
/// every timestamp as a little-endian `i64`, then every equity's `f64` bits little-endian. Sixteen bytes a
/// step where JSON spends about thirty-four, and it reads back bit for bit, a NaN included.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunEquityCurve {
    /// Equity after each step.
    pub equity: Vec<f64>,
    /// Each step's timestamp, aligned to [`Self::equity`], or empty when the run tracked none.
    pub timestamp: Vec<i64>,
}

impl RunEquityCurve {
    /// The file's first eight bytes: its name and the format's version (`1`).
    pub const MAGIC: &'static [u8; 8] = b"vikeeqc1";

    /// The curve as [`EQUITY_CURVE_SECTION`] holds it (this type's doc).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + 8 * (self.equity.len() + self.timestamp.len()));
        out.extend_from_slice(Self::MAGIC);
        out.extend_from_slice(&(self.equity.len() as u64).to_le_bytes());
        out.extend_from_slice(&(self.timestamp.len() as u64).to_le_bytes());
        for t in &self.timestamp {
            out.extend_from_slice(&t.to_le_bytes());
        }
        for e in &self.equity {
            out.extend_from_slice(&e.to_bits().to_le_bytes());
        }
        out
    }

    /// [`Self::to_bytes`]'s curve back, or why `bytes` are not one: another file, another version, or
    /// lengths that disagree with the size.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let word = |at: usize| -> [u8; 8] { bytes[at..at + 8].try_into().unwrap_or([0; 8]) };
        if bytes.len() < 24 || &bytes[..8] != Self::MAGIC {
            return Err("not a whole equity curve (its first bytes are not the format's)".into());
        }
        let (n_equity, n_timestamp) = (u64::from_le_bytes(word(8)), u64::from_le_bytes(word(16)));
        let size = n_equity.checked_add(n_timestamp).and_then(|n| n.checked_mul(8));
        if size.and_then(|s| s.checked_add(24)) != Some(bytes.len() as u64) {
            return Err(format!(
                "{} bytes do not hold {n_equity} equities and {n_timestamp} timestamps",
                bytes.len()
            ));
        }
        let ends = 24 + 8 * n_timestamp as usize;
        Ok(Self {
            timestamp: (24..ends).step_by(8).map(|at| i64::from_le_bytes(word(at))).collect(),
            equity: (ends..bytes.len())
                .step_by(8)
                .map(|at| f64::from_bits(u64::from_le_bytes(word(at))))
                .collect(),
        })
    }
}

/// The COMMON half of a run directory: what every producer of every kind writes identically, so a
/// listing renders a row without knowing which kind it is holding.
///
/// # `run_id` cannot collide, and the FILESYSTEM is what guarantees it
///
/// The id is `<unix-seconds>-<address|pid>-<seq>` — [`run_id_at`] is the one spelling of it.
/// Seconds say WHEN, which is what a human sorting a directory wants and what keeps a plain name
/// sort chronological; `seq` breaks the rest.
///
/// The MIDDLE segment is the INPUT ADDRESS ([`Self::fingerprint`], truncated to
/// [`ID_FINGERPRINT_LEN`]) for a producer that can compute one, and the PID for a producer that
/// cannot. The address is the more useful of the two — it says at a glance which runs are
/// comparable — and the pid form is what every producer without one keeps, so the study producer
/// and every run minted before addressing existed read and sort exactly as they did.
///
/// ⚠ This paragraph said `<unix-seconds>-<pid>-<seq>` flatly until the address landed, and
/// `crates/vike-runs/src/scan.rs`'s module doc cites it BY NAME for the sort rule — so
/// the two are corrected together, and only the SECONDS prefix was ever load-bearing for that sort.
///
/// ⚠ **None of those parts is the guarantee.** Two processes in different pid namespaces sharing
/// one bind-mounted project can hold the same pid at the same instant, and a discriminator drawn
/// from a clock is a probability rather than a rule. The guarantee is that [`create_run_dir`] mints
/// the id by ADDING its row: the runs database's insert of a taken id adds nothing (`INSERT OR IGNORE` on
/// the primary key, inside one write transaction), so the first creator of a given id owns it and every
/// later one is told to try the next `seq`. The id is not checked and then used — checking and then using
/// is the race. Creating IS the check (a directory's `create_dir` was, before the runs database).
///
/// The research producer minted its `run_id` from a bare unix-seconds clock read
/// (`crates/vike-research/src/bin/research.rs`'s `now_secs`), so two of its runs starting in the
/// same second collided. That rule is deliberately NOT inherited: this namespace is shared, and a
/// producer arriving second must be able to mint into it without asking what the first one did.
/// ⚠ That binary is GONE — it went with the research crate, and the citation is kept as the
/// evidence for the rule rather than as a file to go and read (it is filed in
/// `crates/vike-ops/tests/docs/citation_gate/dead_paths.rs`'s `DEAD_PATH_EXCEPTIONS`). The rule outlived it: the
/// producer that did arrive, `crates/vike-study-runner/src/study_run.rs`'s `run_study_with`, mints
/// through [`create_run_dir`] and inherits the guarantee instead of a clock.
///
/// # Fields are public and there is no constructor
///
/// A struct literal cannot omit a field. That is the point: when this manifest gains a common
/// field, every producer stops compiling until it decides what to put there — exactly the review a
/// shared shape needs, and exactly what a `new()` with a default would have hidden.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunManifest {
    /// [`MANIFEST_SCHEMA`] at write time; `0` in a document written before this field existed.
    ///
    /// ⚠ **`#[serde(default)]` is load-bearing and must not be removed.** Every other field here is
    /// REQUIRED, and `crates/vike-runs/src/scan.rs`'s `scan_runs` turns a parse failure
    /// into a dropped row — so a required version field would have made every manifest already on
    /// disk vanish from the listing on the day this shipped.
    #[serde(default)]
    pub schema: u32,
    /// The run's id, its row's key in the runs database. Duplicated INTO the document on purpose: a listing
    /// that has read the manifest should not have to re-derive identity from where it read it, and a manifest
    /// copied out of its run should still say which run it is.
    pub run_id: String,
    /// What KIND of run this was — `"backtest"` for this producer. The one field a reader may
    /// branch on, and a plain string rather than an enum because the set of kinds grows in crates
    /// that cannot see each other; a reader that does not recognise a kind still renders every
    /// field above and beside it.
    pub kind: String,
    /// The BINARY that produced the run, spelled literally. Not `CARGO_PKG_NAME`, which is the
    /// PACKAGE (`vike-backtest`) rather than the binary (`backtest`) — the same distinction
    /// `backtest --version` makes, for the same reason: a name the operator never invoked is a name
    /// a bug report cannot use.
    pub produced_by: String,
    /// When the run STARTED, RFC-3339 UTC to the second (`2026-08-24T09:15:04Z`) — see
    /// [`utc_rfc3339`](vike_model::time::utc_rfc3339), which is the one spelling so two producers cannot
    /// disagree about the format of a common field. A string rather than a number because a
    /// manifest is a document a human opens and every language a listing could be written in parses
    /// RFC-3339 in one line. Derived from the SAME clock read that minted [`Self::run_id`], so the
    /// two can never disagree about when the run began.
    pub started_at: String,
    /// When the run FINISHED, same format. Read after the work and before the result is printed, so
    /// it measures the run rather than the terminal.
    pub finished_at: String,
    /// The commit the producing binary was BUILT from, or `None` when the producer cannot name one.
    ///
    /// ⚠ **Always serialized, `null` included** — never skipped. A listing renders a column off a
    /// key set it can rely on, and "this producer could not name a build" is an answer worth
    /// showing; a missing key would make it indistinguishable from a manifest written before the
    /// field existed.
    ///
    /// ⚠ **Which producer can fill it is a property of the BINARY, not of this crate** — see
    /// [`BuildStamp`], which is how it arrives. `crates/vike-backend/src/main.rs`'s `backtesthub_main` fills
    /// it (that root already depends on `vike-buildinfo` for its own `--version`); the standalone
    /// `crates/vike-backtesthub/src/bin/backtesthub.rs` writes `None`, because that bin lives IN the
    /// `vike-backtest` package and so could only name `vike-buildinfo` if the PACKAGE did — which
    /// `crates/vike-buildinfo/tests/identity_adoption.rs`'s `WITHOUT_IDENTITY` refuses on
    /// build-cost grounds. That asymmetry is real and SHIPPED:
    /// `crates/vike-trader/src/cmd/engine.rs`'s search order makes the standalone engine the rung that
    /// answers on an ordinary Linux install, so the COMMON path still records `null` here.
    ///
    /// ⚠ This doc said flatly that "`backtest` writes `None`", and stopped being true when the
    /// stamp became a parameter one of the two roots fills. The dependency fact below is still
    /// true and is kept, because it is what a reader will otherwise re-derive: naming a commit
    /// means `vike-buildinfo`, whose
    /// `build.rs` resolves it at COMPILE time rather than shelling `git rev-parse` at runtime (which
    /// would answer about the working directory instead of about the binary), and `vike-backtest`
    /// does not depend on that crate. A producer whose BINARY can answer fills this in —
    /// `crates/vike-study-runner/src/study_run.rs`'s `StudyRunRequest` takes the sha as a parameter
    /// for exactly that reason.
    pub git_sha: Option<String>,
    /// The numbered SDK the run's Rust strategy file was built against (decision 0296), beside
    /// [`Self::git_sha`]: the strategy's code is the SDK's and the engine is the host's, so a
    /// reproducible run names both. The run's `rustc` is the host's own (the loader refuses an
    /// artifact of another toolchain), in [`BuildStamp::summary`] under [`Self::detail`], and the
    /// file's text hash is the kind's `strategy_sha256` there.
    ///
    /// ⚠ **Skipped when `None`** (a `.rhai` file, a run with no strategy file, a development tree's
    /// build), unlike `git_sha`: a manifest of such a run keeps the bytes it was written with before
    /// this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_sdk: Option<u32>,
    /// The run's INPUTS as one address — **never its results and never its build.**
    ///
    /// `None` when the producer cannot compute one, written as `null` for the same reason
    /// [`Self::git_sha`] is: "cannot address its inputs" and "wrote no such field" are different
    /// answers. ⚠ It ALSO means "this producer's STORE could not be read" — the backtest producer
    /// refuses to address a run whose data slice it could not inventory rather than addressing it
    /// wrongly — and a reader holding the document alone cannot tell that apart from a producer
    /// that never computes one; the reason was named on stderr when the run happened and is not in
    /// the file. Lowercase hex, and this module neither computes nor validates it — the producer
    /// does, because what an input IS differs per kind
    /// (`crates/vike-backtesthub/src/run_fingerprint.rs`'s `input_fingerprint` is the backtest's).
    ///
    /// ⚠ **Why inputs and not inputs-plus-build.** The question this exists to answer is "did my
    /// engine edit change the result?" — which means finding the BASELINE run that had the same
    /// inputs and a DIFFERENT build. An address that included the build would never match across
    /// the commit boundary, so every run would be its own baseline and nothing could ever be
    /// compared. The build rides separately in [`Self::git_sha`] and under [`Self::detail`].
    ///
    /// ⚠ **Why not the results.** `docs/decisions/0032-transcendentals-come-from-the-libm-crate-not-the-platform.md`
    /// records that this workspace's equity fold still differs between MSVC and glibc at the last
    /// bit. An address over `(config, data)` is reproducible on both boxes; one over the curve is
    /// not.
    #[serde(default)]
    pub fingerprint: Option<String>,
    /// Which config drove the run. See [`RunConfig`].
    pub config: RunConfig,
    /// Everything KIND-SPECIFIC, nested so it cannot crowd the common fields above. `Null` for a
    /// producer with nothing to add. A reader that does not recognise [`Self::kind`] ignores this
    /// whole subtree and still renders a complete listing row — which is the entire argument for
    /// the nesting.
    #[serde(default)]
    pub detail: serde_json::Value,
    /// **The datahub's KEPT instrument rows the run read its per-symbol facts from** (a market's session class,
    /// a fiat quote, an inverse contract's face): each loaded series' and each strategy input's row, as the list
    /// held it when the run started (`docs/decisions/0062-a-venue-catalog-fetch-is-an-observe-verb-and-not-a-write.md`'s
    /// 2026-11-13 amendment). A rerun holding its own rows compares them with these to say whether the list changed
    /// under it. A COMMON field, typed, not a kind's: whatever kind of run reads a market's facts reads them from
    /// these lists, and a reader compares the rows without knowing the kind (the module doc's nesting rule is
    /// about fields a reader must know the kind to parse).
    ///
    /// ⚠ **Skipped when empty**, so a run that read no kept row (a producer no door handed the lists, a venue
    /// that keeps none) writes the bytes it always did, and a manifest written before this field reads as one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_rows: Vec<vike_model::Instrument>,
    /// **What the run COST** (the research-cloud plan's u26), measured once where its sandboxed child is reaped: a
    /// COMMON field for the reason [`Self::kept_rows`] is one. `None` where nothing was measured (a host that is not
    /// Linux, a run outside a job) and for every producer but the backtesthub's jobs (a backtest's, a study's).
    ///
    /// ⚠ **Skipped when `None`**, so a manifest of such a run keeps the bytes it was written with before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<RunCost>,
}

/// What a run's sandboxed children cost ([`RunManifest::cost`]): read off each child after it exited and before its
/// reap (`vike_sandbox::cpu_ms`, `vike_sandbox::peak_rss_bytes`), the CPU summed over its children, the peak the
/// highest of theirs. Where the run had a cgroup of its own (`vike_sandbox::cgroup`, the research-cloud plan's row
/// 4.3b), that cgroup's count instead: every process of the run, its trainers too, the peak its `memory.peak`. Since
/// the research-cloud units spec (2026-12-15) the CPU also holds the backtesthub's own threads while they worked for
/// the run and the builds it waited for that compiled, and [`Self::events`] what it passed over: a strategy's CPU per
/// event-pass is read from these.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCost {
    /// CPU time, user and system, of every thread, in milliseconds.
    pub cpu_ms: u64,
    /// Peak resident memory (`VmHWM`), in bytes: the highest seen while the child lived, so a child that died on its
    /// own (its allocation refused at its cap) reads the last look before it.
    pub peak_rss_bytes: u64,
    /// The run's EVENT-PASSES, counted at its submit from its data plan (`vike_backtest::run::data_plan::run_passes`):
    /// each instrument's events in the window (a bar, a trade, a quote) times the passes over them (a search's
    /// variants, a walk's windows). 0 for a run that is no profile run (a study). ⚠ **Skipped at 0**, so a manifest
    /// written before it keeps its bytes and reads as 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub events: u64,
}

/// Whether `n` is 0: [`RunCost::events`]' skip.
fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl RunCost {
    /// `self` and `other`, a later child of the same run: the CPU added, the higher peak, the run's events kept (a
    /// child carries none of its own).
    #[must_use]
    pub fn and(self, other: RunCost) -> RunCost {
        RunCost {
            cpu_ms: self.cpu_ms.saturating_add(other.cpu_ms),
            peak_rss_bytes: self.peak_rss_bytes.max(other.peak_rss_bytes),
            events: self.events.max(other.events),
        }
    }
}

/// **One series a backtest loaded**, as its manifest's `detail.data.series` names it
/// (`crates/vike-backtesthub/src/backtest_cli/persist.rs`'s `run_detail_data`): written `{"venue": .., "symbol":
/// ..}`. A manifest written before that form names it as ONE text, `"<venue>:<symbol>"`, and reads back as the same
/// value (an untagged decode, split at the FIRST `:`: a venue word holds none), so a reader that compares two runs
/// compares the series, never their spelling (`crates/vike-trader/src/cmd/backtest/read/diff.rs`'s `manifest_doc`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RunDataSeries {
    /// The venue's word.
    pub venue: String,
    /// The symbol, as the profile named it.
    pub symbol: String,
}

impl<'de> Deserialize<'de> for RunDataSeries {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Typed { venue: String, symbol: String },
            Joined(String),
        }
        match Written::deserialize(d)? {
            Written::Typed { venue, symbol } => Ok(Self { venue, symbol }),
            Written::Joined(text) => match text.split_once(':') {
                Some((venue, symbol)) => Ok(Self { venue: venue.into(), symbol: symbol.into() }),
                None => {
                    // not-a-refusal: every writer joined a venue and a symbol; no `:` is a broken file
                    Err(serde::de::Error::custom(format!("the series {text:?} names no venue")))
                }
            },
        }
    }
}

/// A run that now EXISTS in its runs database (unfinished until its writer finishes it), and the id its creation
/// minted.
#[derive(Clone, Debug)]
pub struct RunDir {
    /// The minted id — [`RunManifest::run_id`] carries the rule and why it cannot collide.
    pub run_id: String,
    /// The run's ADDRESS, `<runs_root>/<run_id>`: the database and the id, no folder (`crate::store`'s module doc).
    pub path: PathBuf,
}
