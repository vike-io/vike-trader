//! The backtesthub wire protocol: the request/response schema of the verbs that RUN something, over
//! the length-prefixed `serde_json` frames of `vike_hub_protocol::frame`.
//!
//! # Compute-to-data contract
//!
//! A client ships a small CONFIG next to where the data lives and gets back a compact ANSWER, never a
//! raw upstream data slice:
//!
//! - [`Request::RunBacktest`] ships a profile as its TOML text and gets a [`Response::Report`] (the run's results,
//!   typed: [`crate::report::ReportKindWire::Backtest`]).
//! - [`Request::RunParamscanProfile`] / [`Request::RunWalkforwardProfile`] are its search and walk-forward
//!   siblings: the profile's TOML text crosses verbatim and the SERVER parses it with
//!   `ProfileBacktest::from_toml_str` before running `vike_backtest::search::paramscan::run_paramscan` /
//!   `walkforward::runner::run_walkforward`, so EVERY run section applies (`[account]`, `[exchange]`, `[run]`, `[report]` and `[risk]`) — the `fee` SCHEDULE,
//!   the impact model's coefficients, `[exchange.resolution]`, `[risk]`, `snap_to_properties`, tick mode, cross-venue
//!   `[[data.series]]` — under ONE parser.
//!
//! ⚠ **ONE run request: the profile** (the research-cloud plan's row 5.4, the owner's "yes" of 2026-12-09). The
//! Studio's own three verbs (`RunSlice`, `RunParamscan`, `RunWalkforward`, with their slice and spec DTOs) and the
//! scan-point read `ReadPoint` are retired: a Studio writes its slice as a profile and runs a strategy FILE (an
//! unsaved editor buffer is saved as a draft first, `vike_strategy::file::draft`). No daemon advertises their feature
//! strings, and one answers an older Studio that still sends one with `vike_hub_protocol::plane::retired_verb`'s
//! refusal in words, keeping the connection.
//!
//! # One handshake, two daemons, two enums
//!
//! The handshake's frames (`Hello`, `Auth` and their replies) are `vike_hub_protocol::handshake`'s, the one
//! spelling every hub shares, and this schema carries no copy of them (decision 0288's amendment of
//! 2026-11-21, the same bytes). `Ping` and its `Pong` are spelled here and in `vike_datahub_client::proto`
//! with the same bytes, because both daemons answer them. Every other tag is this enum's alone. A verb of the DATA plane does not decode here,
//! and the daemon answers it with `vike_hub_protocol::plane`'s named refusal rather than a parse failure.
//!
//! **Decode-vs-drop.** A server reads with `vike_hub_protocol::frame::read_frame_raw` so a well-framed body
//! that fails to decode into a known [`Request`] variant (an unknown verb from a newer client) is
//! answered with [`Response::Error`] and the connection SURVIVES. A decode error is a bad *request*, not
//! a bad *connection*.
//!
//! The wire tags are the Rust names: the `paramscan` verbs carry no `#[serde(rename)]` since the
//! owner's ruling 20 (phase 4) put the word on the wire too.

use serde::{Deserialize, Serialize};
use vike_model::run_request::search_methods::DEFAULT_SEARCH_METHOD;

use crate::report::ReportWire;
use crate::sdk_source::{WireSdkFile, WireSdkListing};
use crate::study::{
    WirePrunableRuns, WireRunArtifact, WireRunList, WireRunTagged, WireStudyListing,
    WireStudyReport,
};
use crate::summary::{
    CurvePageWire, ParamscanProfileSummaryWire, ParamscanRowsPageWire, RunSummaryWire,
    TradesPageWire, WalkforwardSummaryWire,
};
use crate::wire_studio::{TradingRecordWire, WalkforwardResultsWire};

mod features;
mod verbs;

pub use features::{
    FEATURE_BUILD_STRATEGY_FILE, FEATURE_HOME_FILES, FEATURE_JOBS, FEATURE_LIST_STRATEGIES,
    FEATURE_MIGRATE_STRATEGY_FILE, FEATURE_PARAMSCAN_PROFILE_SUMMARY, FEATURE_QUOTA,
    FEATURE_RHAI_AUTHORING, FEATURE_RUN_CURVE, FEATURE_RUN_FILES, FEATURE_RUN_FROM_SAVED,
    FEATURE_RUN_PARAMSCAN_PROFILE, FEATURE_RUN_PRICE, FEATURE_RUN_READS, FEATURE_RUN_SUMMARY,
    FEATURE_RUN_WALKFORWARD_PROFILE, FEATURE_SDK_SOURCE, FEATURE_SEARCH_METHOD,
    FEATURE_STRATEGY_FILES, FEATURE_STRATEGY_SDK, FEATURE_STUDY, FEATURE_STUDY_FILES,
    FEATURE_WALKFORWARD_PROFILE_SUMMARY,
};
pub use verbs::{
    command_roles, is_run, may_answer_from_saved, reply_wait, request_kind, required_scope,
};

/// The backtesthub wire protocol version, negotiated by the `Hello` / `Welcome`
/// handshake (`vike_hub_protocol::handshake`): the client fails the connection with a legible, both-numbers error on a mismatch. It
/// changes ONLY for a change an old peer cannot DECODE; an additive verb, field or advertisement is
/// negotiated by a `Welcome.features` string instead
/// (`docs/decisions/0112-an-additive-verb-is-negotiated-by-a-feature-string-never-by-a-version-bump.md`).
///
/// The number is the one this plane shipped under while it shared a schema with the data daemon
/// (`vike_datahub_client::proto::PROTO_VERSION` carries the history), and the mac signs it, so a change
/// here is a change for every deployed peer.
///
/// - `1` — Hello/Ping/RunBacktest.
/// - `2` — the Studio's `RunSlice` + [`Response::RunResult`].
/// - `3` — the Studio's `RunParamscan` / `RunWalkforward` + their results.
/// - `5` — [`Request::ListStrategies`] + [`Response::Strategies`].
/// - `6` — the OPTIONAL `params` field on `RunParamscan` / `RunWalkforward` (`#[serde(default)]`, so an
///   old frame decodes as `None`).
/// - `7` — [`Request::RunParamscanProfile`] / [`Request::RunWalkforwardProfile`] + their reports.
/// - still `7`, each negotiated per decision 0112: the `search` selector and `"multi"`, `RunStudy`, the
///   Studio walk-forward `search`, the named run (deleted on `9` with no bump: its two verbs were negotiated by
///   the `named_run` feature string, which no daemon advertises now, so an older client refuses them locally,
///   nothing sent; a tag crosses by NAME in both bodies, so no other verb moved), the strategy-file list and read
///   ([`FEATURE_STRATEGY_FILES`]), and (on `8`) the Studio's Build ([`FEATURE_BUILD_STRATEGY_FILE`])
///   and the summarized Studio runs ([`FEATURE_RUN_SUMMARY`]: [`Request::Summarized`],
///   [`Request::ReadTrades`], `ReadPoint` and their four replies, all additive), and the whole
///   curve on request ([`FEATURE_RUN_CURVE`]: [`Request::ReadCurve`], [`Response::CurvePage`] and a
///   summarized [`Request::RunBacktest`], additive too), and (on `9`) the server's studies and runs
///   ([`FEATURE_STUDY_FILES`]: [`Request::ListStudies`] and `RunStudy`'s tier and recipe name;
///   [`FEATURE_RUN_FILES`]: [`Request::ListRuns`], [`Request::ReadRunArtifact`]; all additive), and the
///   versioned strategy SDK's source ([`FEATURE_SDK_SOURCE`]: [`Request::ListSdks`],
///   [`Request::ReadSdkFile`], additive too), and a profile's summarized parameter search
///   ([`FEATURE_PARAMSCAN_PROFILE_SUMMARY`]: [`Request::Summarized`] around [`Request::RunParamscanProfile`],
///   [`Request::ReadParamscanRows`] and their two replies, additive), and a profile's summarized walk-forward
///   ([`FEATURE_WALKFORWARD_PROFILE_SUMMARY`]: [`Request::Summarized`] around [`Request::RunWalkforwardProfile`],
///   answered [`Response::WalkforwardSummary`], additive), and (still on `9`, no bump) the Studio's three verbs and
///   `ReadPoint` RETIRED (the research-cloud plan's row 5.4): a tag crosses by NAME, so no other verb moved; no daemon
///   advertises their strings, and one refuses a frame naming one in words (this module's doc).
/// - `8` — the phase-4 renames the owner ruled (P4.5c): the four `paramscan` tags
///   (`RunParamscan`/`RunParamscanProfile`/`ParamscanResult`/`ParamscanReport`) and the `paramscan` key
///   of the Studio's `RunParamscan` are their Rust names on the wire, where they used to be spelled `sweep`
///   by a serde rename (ruling 20), and the report JSON's renamed keys. A peer from before them could not
///   decode those frames, so an old peer is refused at the handshake, naming both numbers
///   (`proto_tests.rs`'s `a_daemon_from_before_the_phase_four_renames_is_refused_at_the_handshake`).
///   `crates/vike-backtesthub-client/tests/wire_tag_fixtures.rs` round-trips the re-recorded frames.
/// - `9` — the walk-forward results through the shared `vike_analytics::results::TradingResults`
///   (package 2 step 4): [`Response::WalkforwardResult`]'s [`WalkforwardResultsWire`] and
///   [`Response::WalkforwardSummary`] carry `steps` (each its own results), `overall`,
///   `equity_curve` and `profitable_step_share`, where they carried `windows` and the four numbers
///   `out_of_sample_return`, `out_of_sample_sharpe`, `out_of_sample_equity_curve` and
///   `walkforward_consistency`. A peer from before cannot decode them, so the desktop and the
///   backtesthub deploy together and an old one is refused at the handshake, naming both numbers
///   (`proto_tests.rs`'s `a_daemon_from_before_the_walkforward_results_is_refused_at_the_handshake`).
///   The walk-forward lines of `fixtures/datahub_wire/v7_backtest_plane_responses.jsonl` were
///   re-captured with it.
/// - `10` — the backtest plane carries ids and numbers where it carried words (the owner's answers of 2026-12-13,
///   `docs/decisions/0324-the-backtest-plane-carries-ids-on-protocol-ten-and-saved-runs-keep-their-words.md`):
///   [`Response::RunSummary`] carries no rendered `rows` (its `results` does), its `source_label`, `invalid` and
///   `data_warnings` are notes (`vike_errors::KeptError`) and its `refused` one typed list; a cost stamp's
///   `not_modelled` are ids, on [`Response::WalkforwardSummary`] and the child's whole answers too; a profile
///   search summary's `data_warnings` are notes, and its rows (and [`Response::ParamscanRows`]' page) name their
///   overrides once (`axes`), each row its values by position; a strategy file's `build` is its typed state
///   ([`StrategyFileBuildWire`]) and a migrate's `reached` a note; the saved runs' times are epoch ms
///   (`started_ms`, `finished_ms`, `marked_ms`), a whole page's documents a bitset and an artifact page's bytes a
///   msgpack `bin`; an SDK carries no `name`, its number names it; a study's report and the five whole reports
///   ([`Response::Report`], [`Response::ParamscanReport`], [`Response::WalkforwardReport`],
///   [`Response::CombinatorialWalkforwardReport`], [`Response::PermutationReport`]) are the one typed report
///   ([`ReportWire`]), where they were JSON text; and every refusal the plane declares is the
///   refusal frame ([`Response::Refused`]) to every client, no `Reads` asked. The typed forms ARE the forms (no word asks for them, none rides
///   beside them), so a peer from before is refused at the handshake, naming both numbers (`proto_tests.rs`'s
///   `a_daemon_from_before_the_typed_backtest_plane_is_refused_at_the_handshake`), and the desktop and the
///   backtesthub deploy together. A saved run keeps its words on disk (`crate::document`).
/// - `11` — a research-cloud tariff counts CPU UNITS measured per job (the owner's decision of 2026-12-15,
///   `docs/decisions/0330-a-research-cloud-tariff-counts-cpu-units-measured-per-job-and-each-job-stops-at-its-cap-or-its-users-last-unit.md`):
///   [`Response::Quota`]'s tariff states units left, units per credit, its typed period, jobs at once, the cap of one
///   job and the units in use (`crate::job::TariffLeftWire`, no paper count); [`Response::RunPrice`] is an estimate
///   in units with its basis (`crate::price::RunPrice`), each instrument's `passes` where it had `runs`;
///   [`Response::Job`] carries `units_estimate` and `unit_cap`; the tariff's refusals (`backtest.quota.exhausted`'s
///   `estimate` and `available`, `backtest.quota.ran_out`, `backtest.job.unit_cap`, `backtest.job.over_unit_cap`,
///   `backtest.quota.unmetered`, `backtest.job.unmetered`). The fields' MEANING changed (runs became units), which
///   decision 0112's feature strings, for additive verbs, do not cover, so a peer from before is refused at the
///   handshake, naming both numbers (`proto_tests.rs`'s `a_daemon_from_before_units_is_refused_at_the_handshake`).
/// - `12` — the runs list carries each run's numbers (the owner's decisions of 2026-12-15 for the web Studio,
///   `docs/decisions/0331-the-runs-list-carries-each-runs-numbers-a-run-keeps-its-strategy-text-and-the-server-tests-its-library.md`):
///   [`Request::ListRuns`] takes a filter and a sort (`vike_runs::RunFilter`, `vike_runs::RunSort`; left out of a
///   default request, whose bytes are unchanged), and [`Response::Runs`] is a [`crate::study::WireRunList`]: its
///   `total` counts what the filter holds, its runs come in the asked order (newest first by default, where they came
///   oldest first within a page), unfinished runs included, and each run is a [`crate::study::WireListedRun`] whose
///   `kind` is a number (`vike_runs::RunKind`, where it was the manifest's word), with its state, window, units,
///   numbers, curve, tags, baseline and kept text. An 11 server would drop the filter and answer the wrong rows in the
///   old order, so a peer from before is refused at the handshake, naming both numbers (`proto_tests.rs`'s
///   `a_daemon_from_before_the_runs_list_numbers_is_refused_at_the_handshake`).
/// - `13` — the trade size is a strategy setting (the trade-size spec of 2026-12-17, sdk-17): a run's
///   `[strategy.params] size` is a table of one kind (`size = { order_value = 1000 }`, `vike_model::TradeSize`), a
///   `[paramscan]` axis of it is `size.<kind>` or `size.atr`, `[run.sizer]` is refused when a run starts, and a
///   report carries the size an entry stating none took (`vike_analytics::results::TradingResults::trade_size`). A 12
///   server would read such a run's `size` as an undeclared key or a bare number, so a peer from before is refused at
///   the handshake, naming both numbers. [`Response::StrategyCatalog`] carries this number
///   ([`WireStrategyCatalog::proto_version`]), by which the site's Studio picks its spelling of the size. The same
///   step carries #4525's change of the binary form (msgpack): a refusal's catalog id crosses as its number
///   (`vike_hub_protocol::catalog_id`), and the daemon status block and an error param's kind tag as codes; the JSON
///   form keeps the words.
/// - `14` — a trade's charge is «commission» (the owner's rule of 2026-12-23, journal format 50): a report's trades
///   carry `commissions` (where `fees`), a cost stamp `commissions_paid` (where `fees_paid`), the extended metrics
///   `total_commissions` (where `total_fees`) and the realism stamp `charged.commissions`. A body is written with its
///   field names, so a renamed key is a change an old peer cannot decode (decision 0112's verdict 1, the step P4.5c's
///   renames took): a peer from before is refused at the handshake, naming both numbers (`proto_tests.rs`'s
///   `a_daemon_from_before_the_commission_names_is_refused_at_the_handshake`).
pub const PROTO_VERSION: u32 = 14;

// ⚠ `STRATEGIES`, the compiled native roster, stood here until plan 2b: no strategy is compiled
// into the backtesthub, and `Request::ListStrategies` answers the scan of its `strategies/` folder
// (`vike_backtesthub::backtest_cli`'s `strategy_roster`).

/// A parameter search's SEARCH SELECTION as it crosses the wire: which method, and that method's
/// own knobs, carried as the operator's own TOKENS.
///
/// ⚠ **Strings, not typed scalars, and that is the whole point.** The one authority for what
/// `"128"` means as a `--trials` value — including the refusal text for `"abc"` — is
/// `vike_backtest::search::select`, on the SERVER. `vike-trader` has no `vike-backtest` dependency, so
/// typed fields would force a second parser with its own messages; these `String`s buy one parser
/// and one message on both routes.
///
/// ⚠ Not the grid: this is the METHOD that walks a grid, and the grid stays in the profile's `[paramscan]`
/// table. The method cannot live in the
/// profile: `vike_backtest::run::profile::ProfileBacktest` is `#[serde(deny_unknown_fields)]`, and every
/// key of its parameter-grid table is an AXIS. The sibling `Request::RunWalkforwardProfile` carries
/// no selector: a second place to say "optimize" is a second place for the two to disagree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct SearchSelectionWire {
    /// One of [`SEARCH_METHODS`](vike_model::run_request::search_methods::SEARCH_METHODS). `None` =
    /// [`DEFAULT_SEARCH_METHOD`].
    #[serde(default)]
    pub optimizer: Option<String>,
    /// euler's halving depth. Refused under any other method, by the server.
    #[serde(default)]
    pub euler_depth: Option<String>,
    /// tpe's trial budget. Refused under any other method, by the server.
    #[serde(default)]
    pub trials: Option<String>,
    /// The reproducibility seed tpe and genetic both take. Refused under any other method.
    #[serde(default)]
    pub seed: Option<String>,
}

impl SearchSelectionWire {
    /// Nothing was selected at all — the shape a caller sends as `None` rather than as an empty
    /// struct, so an ordinary grid search's frame is byte-identical to the one shipped before this
    /// field existed.
    pub fn is_empty(&self) -> bool {
        self.optimizer.is_none()
            && self.euler_depth.is_none()
            && self.trials.is_none()
            && self.seed.is_none()
    }

    /// Whether a daemon that does not advertise [`FEATURE_SEARCH_METHOD`] would answer this
    /// selection DIFFERENTLY from what it asks for — the predicate
    /// [`crate::BacktesthubClient::run_paramscan_profile`] refuses on.
    ///
    /// An explicit `grid` and nothing else is `false`: an old daemon drops the field and runs the
    /// grid, which is what was asked, so refusing it would be a false refusal. Anything else is
    /// `true` — including a knob written UNDER the grid, because the refusal that argv deserves
    /// (`--trials is a tpe or genetic flag`) is one an old daemon cannot produce.
    pub fn needs_capability(&self) -> bool {
        self.euler_depth.is_some()
            || self.trials.is_some()
            || self.seed.is_some()
            || self
                .optimizer
                .as_deref()
                .is_some_and(|m| !m.eq_ignore_ascii_case(DEFAULT_SEARCH_METHOD))
    }
}

/// One STUDY run as it crosses the wire: which study (its folder's name on the backend's box) in which
/// tier, its recipe (TEXT, or the name of a recipe file in that folder), and the window.
///
/// ⚠ **A client's recipe travels as TEXT and never as a PATH**: the backend is typically a different
/// machine, so a path would resolve against ITS filesystem (`crates/vike-trader/src/cmd/research/study.rs`'s
/// module doc argues it; the same division [`Request::RunBacktest`] draws over profile TOML). A recipe
/// FILE of the server's own study folder is named by its file name ([`Self::recipe`]), which the
/// server checks against that folder's listing.
///
/// ⚠ **`from`/`to` are the operator's own strings and are NOT parsed here.** The backend owns that
/// grammar — `YYYY-MM-DD`, `YYYY-MM-DDTHH`, or bare unix SECONDS — and a client parser would be a
/// second answer to what the string means ([`SearchSelectionWire`]'s rule).
///
/// ⚠ **No store root and no trainer path, deliberately**: both name paths on the BACKEND's box;
/// `cmd/research/study.rs`'s `parse` refuses `--store` and `--lightgbm` BY NAME for that reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct StudyRunRequestWire {
    /// The study's folder name under the backend's `<project>/users/local/research/studies/<tier>/`.
    /// Validated only by the backend, the one side that can see the folder.
    pub study: String,
    /// The recipe's TEXT — one of that study folder's `.toml` files, read on the CLIENT.
    pub recipe_toml: String,
    /// The window's start, as typed. EMPTY is unbounded on that side (the Studio's "whole store"
    /// window); an older server refuses an empty bound in words.
    pub from: String,
    /// The window's end, as typed; empty is unbounded, as [`Self::from`].
    pub to: String,
    /// Answer a run whose result could not be SAVED with its numbers
    /// ([`crate::study::WireStudyReport::not_saved`]) rather than with `Response::Error`. Opt-in, so
    /// a client that predates the field (and would read any `StudyReport` as a saved run) keeps getting
    /// the error. No feature string: a server that predates it answers the error, which is that client's
    /// correct and readable answer (decision 0112's verdict 3 asks for one only for a field an old server
    /// would drop and answer WRONG). `false` is not written, so a default request's bytes are the ones
    /// shipped before it (`tests/backtest_plane_wire_pin.rs`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub report_unsaved_result: bool,
    /// Which tier the study is in: a Rhai study runs inside the server, a Rust study FILE in its
    /// sandboxed child. `None` is the Rust tier, what every request before this field meant.
    /// Negotiated by [`FEATURE_STUDY_FILES`]: an older server would drop it and run the Rust study of
    /// that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<crate::study::StudyTierWire>,
    /// A recipe by its FILE NAME in the study's folder on the server (one of
    /// [`crate::study::WireListedStudy::recipes`]), read there. Refused beside a non-empty
    /// [`Self::recipe_toml`]: one run, one recipe. Negotiated by [`FEATURE_STUDY_FILES`], like `tier`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<String>,
}

impl StudyRunRequestWire {
    /// Whether an older server would answer this request DIFFERENTLY from what it asks (it would
    /// drop [`Self::tier`] or [`Self::recipe`]): the predicate
    /// [`crate::BacktesthubClient::run_study`] refuses on without [`FEATURE_STUDY_FILES`].
    pub fn needs_study_files(&self) -> bool {
        self.tier.is_some() || self.recipe.is_some()
    }
}

/// A client-to-server request.
///
/// The profile verbs ([`Request::RunBacktest`] and its sweep / walk-forward siblings) carry the profile
/// as **TOML text**, not the `vike_backtest` structs: the server parses it with
/// `ProfileBacktest::from_toml_str` — the path a `.toml` file takes — so the wire schema stays decoupled
/// from `vike-backtest`'s internal serde surface across engine refactors.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum Request {
    /// Liveness probe — answered by [`Response::Pong`].
    Ping,
    /// Run one backtest, given the profile as its **TOML text**. The server parses+validates it via
    /// `ProfileBacktest::from_toml_str`, runs it next to the data, and replies with
    /// [`Response::Report`] (or [`Response::Error`]). A profile that declares a `[paramscan]` grid or a
    /// `[walkforward]` table is refused naming the verb that runs it (the research-cloud plan's u16: no
    /// client runs the wrong kind silently).
    RunBacktest(String),
    /// Run a parameter SWEEP from the profile's own `[paramscan]` table, given the profile as its
    /// **TOML text** — the sweep sibling of [`Request::RunBacktest`]. The server parses it with
    /// `ProfileBacktest::from_toml_str`, runs
    /// `vike_backtest::search::paramscan::run_paramscan` next to the data and replies with
    /// [`Response::ParamscanReport`], server-RANKED: every run section applies and the client
    /// needs no profile→DTO mapping and no metric math. Served on EVERY build (DataFusion-free).
    ///
    /// The tag on the wire is this name (it was `RunSweepProfile` until the owner's ruling 20).
    RunParamscanProfile {
        /// The profile's TOML text, shipped verbatim. Must carry a `[paramscan]` table (the
        /// `[sweep]` spelling still loads — see `vike_backtest::run::profile::ProfileBacktest`).
        profile_toml: String,
        /// Which ranking orders the rows — `"sharpe"` / `"return"` / `"max_dd"` / `"equity"` or any metric id of
        /// the catalog (`vike_analytics::paramscan::RankMetric::from_rank_word`, case-insensitive) or `"multi"`,
        /// the COMPOSITE objective.
        /// `None` = `"sharpe"`, the `backtest --rank-by` default. An unrecognized name is a
        /// [`Response::Error`], never a silent fallback.
        ///
        /// ⚠ **`"multi"` needs [`FEATURE_SEARCH_METHOD`] too**: a daemon predating it resolves this
        /// through `RankMetric::from_str_ci`, whose four arms have no `multi`, and answers an error
        /// naming a four-name set this client advertises five of. One refusal for one capability
        /// beats two.
        #[serde(default)]
        rank_by: Option<String>,
        /// Which SEARCH METHOD walks the grid, and its knobs ([`FEATURE_SEARCH_METHOD`]). `None` =
        /// the exhaustive grid, which is what an omitted field decodes to.
        ///
        /// ⚠ **`#[serde(default)]` makes an OLD client's frame decode; it does NOT make a NEW
        /// client's frame safe against an OLD server**, which drops the field silently — the client
        /// must refuse before sending ([`FEATURE_SEARCH_METHOD`] carries the argument).
        #[serde(default)]
        search: Option<SearchSelectionWire>,
    },
    /// Run an anchored WALK-FORWARD from the profile's own `[walkforward]` table, given the profile
    /// as its **TOML text** — the walk-forward sibling of [`Request::RunBacktest`]. The server runs
    /// `vike_backtest::walkforward::runner::run_walkforward` (bar mode, ONE series, `WalkforwardMode::Anchored`) and
    /// replies with [`Response::WalkforwardReport`]. Served on EVERY build.
    RunWalkforwardProfile {
        /// The profile's TOML text, shipped verbatim. Must carry a `[walkforward]` table (the
        /// split count lives IN the profile — there is no wire override).
        profile_toml: String,
    },
    /// Run one study of the daemon's study folder over its own hist store and leave a run behind
    /// THERE ([`FEATURE_STUDY`]; its tier and recipe name, [`FEATURE_STUDY_FILES`]).
    ///
    /// ⚠ **BOXED**: four `String`s inline widen every
    /// [`Request`] value on every connection for a variant almost none of them carry.
    ///
    /// ⚠ **A COMPUTE verb, not a fourth plane on the wire.** Ruling R1 of
    /// `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md` makes `research` a CLI
    /// plane; that spec's own fence says giving it its own DAEMON reopens ruling 7. A study opens
    /// the hist store and runs an engine, so it is served where every such verb is: `vike-backend
    /// backtesthub --addr`.
    RunStudy(Box<StudyRunRequestWire>),
    /// Enumerate the strategy FILES the daemon's project holds: the scan of its `strategies/`
    /// folder, each a path a profile's `[strategy] file` can name. Answered by
    /// [`Response::Strategies`] (or [`Response::Error`]). No strategy is compiled into the daemon, so
    /// the folder is the whole roster. Store-independent.
    ListStrategies,
    /// The strategy files of the daemon's `strategies/` folder WITH their states — what a Studio
    /// lists. Answered by [`Response::StrategyFiles`] (or [`Response::Error`]). Negotiated by
    /// [`FEATURE_STRATEGY_FILES`]; [`Request::ListStrategies`] stays the bare path list an older
    /// client asks for. Store-independent.
    ListStrategyFiles,
    /// One strategy file's TEXT, by its path under the daemon's `strategies/` folder — what a Studio
    /// opens into its editor. Answered by [`Response::StrategyFileText`] (or [`Response::Error`]: a
    /// path outside the folder, a symbolic link, a missing or non-UTF-8 file). Negotiated by
    /// [`FEATURE_STRATEGY_FILES`].
    ReadStrategyFile {
        /// The path under the folder, `/`-separated (`trend/momentum.rs`).
        file: String,
    },
    /// Write one strategy file of the daemon's `strategies/` folder (created or replaced
    /// atomically) — what a Studio's Save sends (the owner's ruling of 2026-11-13: the backtesthub
    /// manages the strategy files; the builder only compiles). Answered by
    /// [`Response::StrategyFileSaved`] (or [`Response::Error`]). `VerbScope::Write`, and a daemon
    /// with no hub keys refuses it outright. A file a LIVE mount trades is written only for a `trader`,
    /// an `admin` or the box's own key, and only with its `confirm_live`
    /// (`crate::strategy_save`'s table, the owner's ruling of 2026-12-10); a running mount keeps the code it
    /// opened until it restarts. Negotiated by [`FEATURE_STRATEGY_FILES`].
    SaveStrategyFile {
        /// The path under the folder, `/`-separated (`trend/momentum.rs`).
        file: String,
        /// The file's whole new text.
        text: String,
        /// The writer's person confirmed writing a file a live mount trades (`crate::strategy_save`). Absent
        /// (`false`) from every older client, which is then refused such a file in words.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_live: bool,
    },
    /// Build a Rust strategy file's TEXT — what a Studio's Build sends. The daemon forwards it to the
    /// strategy builder, which only the server's daemons reach (decision 0288's amendment of
    /// 2026-11-16), and answers [`Response::StrategyFileBuilt`] with the text's sha256 (or
    /// [`Response::Error`]: the compiler's diagnostics verbatim, or why the builder did not answer).
    /// Blocking for as long as the compile takes. `VerbScope::Write`: it hands source to a compiler,
    /// and a daemon with no hub keys refuses it outright. Negotiated by
    /// [`FEATURE_BUILD_STRATEGY_FILE`].
    BuildStrategyFile {
        /// The path the text is built as, under the `strategies/` folder (`trend/momentum.rs`).
        file: String,
        /// The text to build.
        text: String,
        /// The SDK to build against, over the text's own `[strategy] sdk` pin: the Studio's SDK
        /// picker (decision 0296). `None` builds as the text says and writes no key; one is
        /// negotiated by [`FEATURE_STRATEGY_SDK`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sdk: Option<u32>,
        /// With no `sdk`: a text whose own pin this server no longer builds is MOVED to its newest SDK in
        /// memory ([`Request::MigrateStrategyFile`]'s walk) and that text built, the answer carrying it in
        /// [`Response::StrategyFileBuilt`]'s `migrated` (decision 0296's amendment of 2026-12-10). No file is
        /// written. Sent only to a daemon that advertises [`FEATURE_MIGRATE_STRATEGY_FILE`]; `false` writes
        /// no key, so its bytes are an older client's.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        migrate: bool,
    },
    /// Move a strategy file's TEXT to a newer SDK IN MEMORY (decision 0296's amendment of 2026-12-10): the
    /// server's walk, one SDK at a time, each step's renames applied and BUILT before it is kept (a `.rs`
    /// text), or the renamed Rhai names applied (a `.rhai` one), against the SDKs and rename tables THIS
    /// server holds. Answered [`Response::StrategyFileMigrated`] (or [`Response::Error`]: a text it moves
    /// nothing of, or refuses). It writes NOTHING: keeping the result is [`Request::SaveStrategyFile`], or
    /// the CLI's own write of a file on its machine. `VerbScope::Write`, as the Build it runs at each step,
    /// and a daemon with no hub keys refuses it outright. Negotiated by [`FEATURE_MIGRATE_STRATEGY_FILE`].
    MigrateStrategyFile {
        /// The path the text is built as (`trend/momentum.rs`): its extension says Rust or Rhai.
        file: String,
        /// The text to move.
        text: String,
        /// The SDK to move it to. `None`: the newest this server holds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<u32>,
    },
    /// Run a profile's [`Request::RunBacktest`], [`Request::RunParamscanProfile`] or
    /// [`Request::RunWalkforwardProfile`], and answer its SUMMARY ([`crate::summary`]): [`Response::RunSummary`],
    /// [`Response::ParamscanProfileSummary`] or [`Response::WalkforwardSummary`], or the inner verb's
    /// [`Response::Error`] (a data plan answers as it does alone). The daemon runs the inner request exactly
    /// as it would alone, then keeps a single run's trades for [`Request::ReadTrades`], its whole equity curve for
    /// [`Request::ReadCurve`], and a search's rows for [`Request::ReadParamscanRows`], under its job's id, in the run
    /// it saves and in memory in front of it. Any other inner request is refused in words.
    /// Negotiated by [`FEATURE_RUN_SUMMARY`] (a `RunBacktest` inside it by [`FEATURE_RUN_CURVE`] too, a
    /// `RunParamscanProfile` by [`FEATURE_PARAMSCAN_PROFILE_SUMMARY`], a `RunWalkforwardProfile` by
    /// [`FEATURE_WALKFORWARD_PROFILE_SUMMARY`]); its scope and reply wait are the inner request's.
    Summarized(Box<Request>),
    /// One page of a summarized run's trades ([`Response::TradesPage`]), in close order. `point` named a
    /// retired Studio scan's point and is `None` for every run a daemon holds now. Read by the saved run's
    /// id, the asking user's run alone: any other id is refused in words. Negotiated by [`FEATURE_RUN_SUMMARY`].
    ReadTrades {
        /// [`crate::summary::RunSummaryWire::run`] of the run.
        run: String,
        /// [`crate::summary::RunSummaryWire::point`] of the run.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<usize>,
        /// Which page, from 0.
        page: usize,
        /// Trades a page ([`crate::summary::TRADES_PAGE_SIZE`]; the daemon holds it at
        /// [`crate::summary::TRADES_PAGE_SIZE_MAX`]).
        page_size: usize,
    },
    /// One page of a summarized profile search's rows ([`Response::ParamscanRows`]), best first. `run` is
    /// [`crate::summary::ParamscanProfileSummaryWire::run`], read from the daemon's memory or from the run
    /// it saved; another id, or another user's, is refused in words. Negotiated by
    /// [`FEATURE_PARAMSCAN_PROFILE_SUMMARY`].
    ReadParamscanRows {
        /// [`crate::summary::ParamscanProfileSummaryWire::run`] of the search.
        run: String,
        /// Which page, from 0.
        page: usize,
        /// Rows a page ([`crate::summary::PARAMSCAN_ROWS_PAGE_SIZE`] when 0; the daemon holds it at
        /// [`crate::summary::PARAMSCAN_ROWS_PAGE_SIZE_MAX`]).
        page_size: usize,
    },
    /// One page of a summarized single run's WHOLE equity curve ([`Response::CurvePage`]), in step
    /// order, so no frame carries the whole curve and a run of any length reads back (decision 0078's
    /// amendment of 2026-11-18). `run` is [`crate::summary::RunSummaryWire::run`], the id of the run the
    /// daemon saved, read from its memory or from that run; another id, or another user's, is refused in
    /// words. Negotiated by [`FEATURE_RUN_CURVE`].
    ReadCurve {
        /// The saved run's id.
        run: String,
        /// Which page, from 0.
        page: usize,
        /// Steps a page ([`crate::summary::CURVE_PAGE_SIZE`]; the daemon holds it at
        /// [`crate::summary::CURVE_PAGE_SIZE_MAX`]).
        page_size: usize,
    },
    /// The studies of the server's study folder, both tiers, each with its recipe files
    /// ([`Response::Studies`]): what the Studio's Research pane lists, since studies run only on the
    /// server (the owner's ruling of 2026-11-19). Names only, never a file's text. Negotiated by
    /// [`FEATURE_STUDY_FILES`].
    ListStudies,
    /// One page of the server's saved runs that `filter` holds, in `sort`'s order ([`Response::Runs`]): the runs list
    /// (protocol 12). Negotiated by [`FEATURE_RUN_FILES`].
    ListRuns {
        /// Which page, from 0 (the first of `sort`'s order).
        page: usize,
        /// Runs a page ([`crate::study::RUNS_PAGE_SIZE`] when 0; the daemon holds it at
        /// [`crate::study::RUNS_PAGE_SIZE_MAX`]).
        page_size: usize,
        /// Each row its whole manifest and the documents it holds, and the page every mark: what a reader of the runs
        /// (`vike-trader backtest ls`, `show`, …) resolves a selector over. Off, the Studio's small rows. Negotiated by
        /// [`FEATURE_RUN_READS`]; absent from the frame when off.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        whole: bool,
        /// Which runs (a strategy file, a kind, a tag); every run when left out of the frame.
        #[serde(default, skip_serializing_if = "is_default")]
        filter: vike_runs::RunFilter,
        /// Their order; newest first when left out of the frame.
        #[serde(default, skip_serializing_if = "is_default")]
        sort: vike_runs::RunSort,
    },
    /// Bytes of one file of a saved run ([`Response::RunArtifact`]): one of the run's own documents (its manifest,
    /// report, series, trades, forecasts, config, tags: [`FEATURE_RUN_READS`]) or a file a study run's manifest
    /// declares as an artifact, never another path. Negotiated by [`FEATURE_RUN_FILES`].
    ReadRunArtifact {
        /// The run's id (its directory's name).
        run_id: String,
        /// The artifact's file name, as the run's manifest lists it.
        file: String,
        /// The first byte to read.
        offset: u64,
        /// How many bytes ([`crate::study::RUN_ARTIFACT_PAGE`] when 0, and never more).
        length: u64,
    },
    /// The versioned strategy SDKs the server holds, newest first, each with its number, commit,
    /// interface version and whether a strategy file builds against it there ([`Response::Sdks`]):
    /// what the Studio's SDK source view lists (decision 0296, verdict 3). Negotiated by
    /// [`FEATURE_SDK_SOURCE`].
    ListSdks,
    /// One file's text, or one folder's entries, of one SDK of the server ([`Response::SdkFile`]):
    /// the Studio's read-only SDK source view. Only a path under the SDK's
    /// [`crate::sdk_source::SDK_CRATES_FOLDER`] is served, a file only up to
    /// [`crate::sdk_source::SDK_FILE_MAX_BYTES`]; a path that leaves the SDK (`..`, an absolute path,
    /// a link) is refused. Negotiated by [`FEATURE_SDK_SOURCE`].
    ReadSdkFile {
        /// The SDK's name as [`crate::sdk_source::WireSdk::name`] lists it (`sdk-3`, `sdk-dev`).
        sdk: String,
        /// The path under the SDK's root, `/`-separated (`crates/vike-tactics/src/lib.rs`).
        path: String,
    },
    /// Run the wrapped request (a run verb, summarized or not) even when an IDENTICAL run's saved answer could answer
    /// it (decision 0078's amendment of 2026-11-20): a measurement, or a strategy the client knows answers otherwise
    /// each time. Answered as the wrapped request is, and saved as it is. Negotiated by [`FEATURE_RUN_FROM_SAVED`]
    /// (the client sends it only to a backtesthub that advertises it); its scope and reply wait are the inner
    /// request's.
    Fresh(Box<Request>),
    /// Compile a Rhai strategy's TEXT and run its top level once, exactly as a mount does
    /// (`vike_rhai::discover_params`), with the server's own host and user indicators: MCP's `validate_strategy`
    /// and `discover_params`. Answered by [`Response::RhaiChecked`], a compile error included; [`Response::Error`]
    /// only for a request that was not checked. `VerbScope::Write`: the script's top level RUNS here. A `.rs`
    /// text is checked by [`Request::BuildStrategyFile`]. Negotiated by [`FEATURE_RHAI_AUTHORING`].
    CheckRhai {
        /// The script's text.
        script: String,
        /// The `.rhai` path the text is saved and run under, when it runs as a FILE named by a profile: the check
        /// then also makes the run's own checks of that file (vike-backtest's `ProfileStrategy::accept_text`: its
        /// header, and each `param()` knob handed at its default as `[strategy.params]` would hand it), so what it
        /// calls valid a run does not refuse. A refusal is answered under the run's id, in
        /// [`Response::RhaiChecked`]'s `diagnostics` row `code`. Absent: the compile alone (an editor buffer the
        /// desktop runs as a DRAFT, whose header the draft writes), and from an older client.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// What a Rhai strategy may start from and call ON THIS SERVER, [`Response::StrategyCatalog`]: MCP's
    /// `list_templates` and `list_indicators`, and a Studio's gallery and indicator list. Negotiated by
    /// [`FEATURE_RHAI_AUTHORING`].
    StrategyCatalog,
    /// **The backtesthub's own status block** (`vike_hub_protocol::status::DaemonStatus`), [`Response::Status`]. Both
    /// data-plane daemons answer it, so it is on neither `vike_hub_protocol::plane` roster, like `Ping`. Negotiated by
    /// `vike_hub_protocol::features::FEATURE_DAEMON_STATUS`.
    Status,
    /// **Submit a run as a JOB** (decision 0078's amendment of 2026-12-10): answered AT ONCE by [`Response::Job`], its
    /// id and state, while the run goes on with no connection held; a closed connection no longer stops it. The
    /// wrapped request is a run verb (summarized or asked fresh), refused otherwise (`backtest.job.not_a_run`); the
    /// same request of the same user already running is answered that job's id (`JobWire::attached`). Its scope and
    /// role row are the wrapped run's. Negotiated by [`FEATURE_JOBS`].
    SubmitJob(Box<Request>),
    /// A job's state by its id, [`Response::Job`]; `backtest.job.unknown` for an id its user holds no job of.
    JobStatus {
        /// The id [`Request::SubmitJob`] answered.
        job: String,
    },
    /// **A job's answer by its id**: the very answer its run verb gives, at once when the job ended; until then
    /// [`Response::Progress`] frames, one at once and then at least one every `vike_hub_protocol::progress::PROGRESS_EVERY`.
    /// A connection that closes while waiting stops the WAIT, never the job, and any connection of its user may ask
    /// again.
    JobResult {
        /// The id [`Request::SubmitJob`] answered.
        job: String,
    },
    /// **Cancel a job by its id**: [`Response::Job`], its state now (a run stops at its next point, series load or
    /// window; a `.rs` file's sandboxed child is killed). Cancelling an ended job changes nothing.
    CancelJob {
        /// The id [`Request::SubmitJob`] answered.
        job: String,
    },
    /// **Label a saved run** (`vike-trader backtest tag`): tags and a note into the run's own sidecar
    /// (`vike_runs::add_tags`), and a MARK pointed at it (`vike_runs::write_mark`, the move recorded), the one write of
    /// a reader of the runs. [`Response::RunTagged`]. `VerbScope::Write`; a run of the daemon's runs folder, which is
    /// its user's. Negotiated by [`FEATURE_RUN_READS`].
    TagRun {
        /// The finished run, by id.
        run_id: String,
        /// Labels to add (a set: one already there is not doubled).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        add: Vec<String>,
        /// A note to append, to the run's sidecar and to the mark's move when a mark is asked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        /// The mark to point at the run (`baseline/momentum`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mark: Option<String>,
    },
    /// The saved runs this daemon's retention (`config.saved_runs_per_strategy`) would remove after its next save
    /// (`vike-trader backtest prune --dry-run`), [`Response::PrunableRuns`]. It removes nothing. Negotiated by
    /// [`FEATURE_RUN_READS`].
    ListPrunableRuns,
    /// **Who this connection is and what its tariff leaves it** (the research-cloud plan's row 4.6), [`Response::Quota`]:
    /// MCP's and the Studio's "units left". It changes nothing. Negotiated by [`FEATURE_QUOTA`].
    Quota,
    /// **The ESTIMATE of the wrapped run, in CPU units, and nothing run** (the research-cloud plan's row 4.7, in units
    /// since protocol 11): [`Response::RunPrice`], the same estimate a metered submit is checked by
    /// (`crate::price`'s module doc), so a Studio or MCP shows it before the run starts. The wrapped request is a
    /// profile run verb ([`Request::RunBacktest`], [`Request::RunParamscanProfile`],
    /// [`Request::RunWalkforwardProfile`]) or a [`Request::RunStudy`], plain, summarized or asked fresh, refused in
    /// words otherwise. Its scope and role row are the wrapped run's; it waits bounded (a plan reads the store's series
    /// facts, never a bar). Negotiated by [`FEATURE_RUN_PRICE`].
    PriceRun(Box<Request>),
    /// **The ONE file service of the connection's user's home** (`crate::home_files`, the cloud plan's row 11.5): list a
    /// folder, read, write or delete a file of `users/<id>/`. [`Response::HomeFile`], or a refusal frame. Its scope
    /// is `VerbScope::Write` for every operation (a home is a person's who may run, and a read reaches saved runs);
    /// a write or delete is refused by a daemon with no hub keys. Negotiated by [`FEATURE_HOME_FILES`].
    HomeFile(crate::home_files::HomeFileRequest),
}

/// What a Rhai strategy may start from and call on one server ([`Response::StrategyCatalog`]), everything in
/// full: a reader narrows it, the server never does. A field added later reads as empty from an older server.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireStrategyCatalog {
    /// The starter strategies, the `.rhai` files of the server's library marked `starter = true` (`vike_strategy::file::scan::starters`),
    /// each `(name, code)` in path order: the name is the file's path under the library (`trend/sma_cross.rhai`), the name a
    /// backtest runs it by. Empty from a server with no library.
    pub templates: Vec<(String, String)>,
    /// Every indicator the host binds, in registry order, each the full row `vike-trader indicators --json` prints
    /// (`vike_rhai::indicator_rows::detail_row`: name, pretty, category, params, outputs, accessors, bare_call).
    pub indicators: Vec<serde_json::Value>,
    /// Every registry indicator no spelling reaches, `(name, the host's reason)`: a script naming one compiles and
    /// then fails on every bar.
    pub held_back: Vec<(String, String)>,
    /// The server's own user indicators (`users/local/indicators`), each in full
    /// (`vike_rhai::indicator_rows::user_detail_row`).
    pub user_indicators: Vec<serde_json::Value>,
    /// The language reference a strategy is written against, one for both languages (`vike_rhai::reference::rows`:
    /// the hooks, the bar reads, the knobs, a Rust rule's indicator reads, the `strategy` object's verbs, their
    /// options and its reads, then the low level a few Rust files drive the broker in), grouped by `kind` in that
    /// order, each row spelled in every language that writes it. Empty from a server older than the field (a reply
    /// field: decision 0112, verdict 3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference: Vec<WireReferenceRow>,
    /// The answering backtesthub's own [`PROTO_VERSION`]: what spelling of a run its reader writes (from `13`, the
    /// size a strategy setting, `{ percent_of_equity = 10 }`). `0` from a server older than the field, which a reader
    /// takes for `12`.
    #[serde(default, skip_serializing_if = "is_zero_version")]
    pub proto_version: u32,
}

/// `skip_serializing_if` for [`WireStrategyCatalog::proto_version`]: serde hands the predicate a `&u32`.
fn is_zero_version(version: &u32) -> bool {
    *version == 0
}

/// One row of [`WireStrategyCatalog::reference`]: a name, its family and its spelling per language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireReferenceRow {
    /// The name, the same in every language (`entry`, `close`, `on_bar`).
    pub name: String,
    /// The family, one of `hook` (a hook the strategy defines and the host calls), `read`, `knob`, `indicator`,
    /// `strategy-verb`, `strategy-option` (chained onto the verb that made the order), `strategy-read` or `low-level`
    /// (`vike_tactics::reference::ReferenceKind::word`).
    pub kind: String,
    /// A Rhai script's spelling; none for a row a Rust rule alone writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhai: Option<WireSpelling>,
    /// A Rust rule's spelling; none for a row a Rhai script alone writes. Where both are, its `note` is empty when
    /// the `rhai` note means both, and says the whole row in Rust's terms where Rust differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rust: Option<WireSpelling>,
}

/// How one language writes a [`WireReferenceRow`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireSpelling {
    /// The call form, argument names included: what a reader copies (`strategy.entry(name)`, `fn on_bar(strategy)`).
    pub call: String,
    /// What comes back, in the types that language sees (`f64 or ()`); `nothing` for a verb and a hook.
    pub returns: String,
    /// One line on what it means, or what it refuses.
    pub note: String,
}

/// One file of the daemon's `strategies/` folder as [`Response::StrategyFiles`] lists it: its path
/// and the states `vike_strategy::file::scan` read off it, in that scan's words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireStrategyFile {
    /// The path under the folder, `/`-separated (`trend/momentum.rs`): the file's identity.
    pub file: String,
    /// A readable `.rs` file's build state (protocol 10); `None` for a `.rhai` file and for a file that could not be
    /// read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<StrategyFileBuildWire>,
    /// Why the file is listed broken (its header, or why it could not be read). Empty when it is not.
    #[serde(default)]
    pub broken: String,
    /// The file differs from the release's shipped copy of the same path (information only).
    #[serde(default)]
    pub edited: bool,
}

/// A `.rs` strategy file's build state ([`WireStrategyFile::build`]): `vike_strategy::file::scan::StrategyFileBuildState`
/// mirrored, since this crate links no strategy library. The backtesthub converts one into the other
/// (`crates/vike-backtesthub/src/studio_run/strategy.rs`'s `build_wire`), and
/// `crates/vike-backtesthub/src/studio_run/tests/strategy.rs`'s `a_build_state_crosses_as_its_mirror_in_the_same_words`
/// holds the two `Display`s to the same words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum StrategyFileBuildWire {
    /// No artifact and no failure for the file's sha256.
    NotBuilt,
    /// The build folder holds the artifact of this sha256 (shown by its first 8 characters).
    Built { sha256: String },
    /// The build folder holds the compiler's message for it (the compiler's words).
    BuildFailed { message: String },
    /// This box cannot run a Rust file, and why (the sandbox probe's words).
    CannotRunHere { why: String },
}

impl std::fmt::Display for StrategyFileBuildWire {
    /// The scan's words: `not built`, `built <sha8>`, `build failed: <message>`, `cannot run here: <why>`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotBuilt => f.write_str("not built"),
            Self::Built { sha256 } => write!(f, "built {}", sha256.get(..8).unwrap_or(sha256)),
            Self::BuildFailed { message } => write!(f, "build failed: {message}"),
            Self::CannotRunHere { why } => write!(f, "cannot run here: {why}"),
        }
    }
}

/// A strategy file's text as the server's migrate walk left it ([`Request::MigrateStrategyFile`], and a
/// Build that asked `migrate`): computed in memory, never written. Keeping it is the client's act.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireMigratedStrategyFile {
    /// The text the walk reached: the original when nothing moved.
    pub text: String,
    /// What [`Self::text`] is (protocol 10: its note, `backtesthub.migrate.reached.*`, the SDK a param): `SDK 7`, `the
    /// renames through SDK 7`, or step 0's carried rules, in the screens' words.
    #[serde(with = "vike_errors::code_serde")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "vike_errors::KeptError"))]
    pub reached: vike_errors::KeptError,
    /// The changed lines, each change under `@@ line N @@` (N in the new text), `-` the old line and `+`
    /// the new one. Empty when nothing changed.
    pub diff: String,
    /// What the walk did, one line each: every step, its edits, its hints (a line it left as it is).
    #[serde(default)]
    pub log: Vec<String>,
    /// Why the walk ended before the SDK asked for, the text being the last step that built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
}

/// A server-to-client response. `Error` carries a server-side failure message so a client never has to
/// guess why a request did not produce its answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum Response {
    /// Reply to [`Request::Ping`].
    Pong,
    /// A single backtest's whole report, typed since protocol 10's step V7 ([`ReportWire`] of kind
    /// [`crate::report::ReportKindWire::Backtest`]: its `vike_analytics::results::TradingResults` and the forecasts its
    /// strategy published), or, for a profile that asks for its data plan (`data.explain`), the plan
    /// ([`crate::report::ReportKindWire::DataPlan`], `crate::data_plan::ExplainedDataPlan`). Its document ([`ReportWire::whole_text`]) is the JSON text this
    /// tag held before, the `backtest --json` shape, byte for byte: what the CLI and the MCP print.
    ///
    /// The five whole reports cross as their types on both bodies (`crate::report`'s module doc, "The whole reports"):
    /// a JSON body writes a non-finite number as `null` and reads it back as NaN (`crate::json_nan`).
    Report(Box<ReportWire>),
    /// A summarized [`Request::RunBacktest`]'s WHOLE answer, the rendered [`TradingRecordWire`] (the equity curve,
    /// closed trades, and the counters the Studio shows), which the daemon summarizes into [`Response::RunSummary`]
    /// before any client reads it. It was the retired Studio `RunSlice`'s reply; no daemon of this tree sends it on
    /// a client's connection. Boxed (the record is hundreds of bytes, the enum's other variants a pointer); serde
    /// writes a `Box` as its content, so the bytes are the same.
    RunResult(Box<TradingRecordWire>),
    /// A summarized [`Request::RunWalkforwardProfile`]'s WHOLE answer, the stitched [`WalkforwardResultsWire`] (every
    /// step's results, the walk's overall results and its stitched equity curve), which the daemon summarizes into
    /// [`Response::WalkforwardSummary`] before any client reads it. It was the retired Studio `RunWalkforward`'s
    /// reply. Boxed since protocol 9 (its `TradingResults` are kilobytes, the enum's other variants bytes); serde
    /// writes a `Box` as its content, so the bytes are the same.
    WalkforwardResult(Box<WalkforwardResultsWire>),
    /// Reply to [`Request::RunParamscanProfile`]: the RANKED sweep, typed ([`ReportWire`] of kind
    /// [`crate::report::ReportKindWire::Paramscan`], a `vike_analytics::paramscan::ParamscanReport`; its document the
    /// `backtest --sweep --json` shape). Rows arrive ordered best-first, each with its own `TradingResults`, so a
    /// client renders server-computed stats and never re-implements a metric.
    ///
    /// The tag on the wire is this name (it was `SweepReport` until the owner's ruling 20).
    ParamscanReport(Box<ReportWire>),
    /// Reply to [`Request::RunWalkforwardProfile`]: the stitched `vike_analytics::walkforward::WalkforwardResults`,
    /// typed ([`crate::report::ReportKindWire::Walkforward`]) — every step's results, the walk's overall results and
    /// the stitched equity curve. The tag keeps its stored word.
    WalkforwardReport(Box<ReportWire>),
    /// Reply to [`Request::RunWalkforwardProfile`] for a profile whose `[walkforward]` declares the
    /// COMBINATORIAL form (`groups`/`test_groups`): the `vike_analytics::walkforward::CombinatorialWalkforwardReport`,
    /// typed ([`crate::report::ReportKindWire::CombinatorialWalkforward`]), its paths each the whole walk-forward
    /// results. The profile picks it, as it picks the searched walk; an older daemon refuses the two keys at parse, so
    /// no feature string is needed.
    CombinatorialWalkforwardReport(Box<ReportWire>),
    /// Reply to [`Request::RunBacktest`] for a profile that declares a `[permutation]` table: the
    /// `vike_analytics::permutation::PermutationTestReport`, typed ([`crate::report::ReportKindWire::Permutation`]: the
    /// real score, every permuted one and the p-value). The profile picks it; an older daemon refuses the table at
    /// parse.
    PermutationReport(Box<ReportWire>),
    /// Reply to [`Request::RunStudy`]: the run now on the BACKEND's disk (or, to a client that asked, a result that
    /// could not be saved, with its numbers), typed since protocol 10 (the owner's "unified typized report" of
    /// 2026-12-14); its words are its document's (`crate::document::StudyReportDocument`, the JSON text it was before).
    /// Boxed: the report is hundreds of bytes, the enum's other variants a pointer.
    StudyReport(Box<WireStudyReport>),
    /// A hub-protocol text this plane does not own, in words (protocol 10): `vike_hub_protocol::handshake`'s
    /// `already_authenticated` and `vike_hub_protocol::plane`'s wrong-plane and retired-verb sentences. Every refusal
    /// the backtesthub declares is [`Response::Refused`].
    Error(String),
    /// Reply to [`Request::ListStrategies`]: the strategy files of the daemon's `strategies/` folder,
    /// each its path under that folder, in the scan's order.
    Strategies(Vec<String>),
    /// Reply to [`Request::ListStrategyFiles`]: every file of the daemon's `strategies/` folder, in
    /// the scan's order, broken ones included.
    StrategyFiles(Vec<WireStrategyFile>),
    /// Reply to [`Request::ReadStrategyFile`]: the file named and its text.
    StrategyFileText {
        /// The path asked for, as asked.
        file: String,
        /// The file's text.
        text: String,
    },
    /// Reply to [`Request::SaveStrategyFile`]: the saved text's sha256 (lowercase hex) and the
    /// file's states as the list now shows them.
    StrategyFileSaved {
        /// The sha256 of the text written.
        sha256: String,
        /// The file as [`Response::StrategyFiles`] would list it now.
        file: WireStrategyFile,
    },
    /// Reply to [`Request::BuildStrategyFile`]: the built text's sha256 (lowercase hex), which names
    /// its artifact.
    StrategyFileBuilt {
        /// The sha256 of the text built.
        sha256: String,
        /// Set only when the request asked `migrate` and the text's pin was moved: the text built (whose
        /// sha256 is `sha256`), the original untouched on the server. BOXED, as the wire shape allows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        migrated: Option<Box<WireMigratedStrategyFile>>,
    },
    /// Reply to [`Request::MigrateStrategyFile`]: the text the walk reached, nothing written.
    StrategyFileMigrated(WireMigratedStrategyFile),
    /// Reply to a [`Request::Summarized`] [`Request::RunBacktest`]: the run's summary. BOXED for
    /// `clippy::large_enum_variant`; the wire shape is unchanged.
    RunSummary(Box<RunSummaryWire>),
    /// Reply to a [`Request::Summarized`] [`Request::RunWalkforwardProfile`]: the walk with its stitched curve
    /// thinned.
    WalkforwardSummary(Box<WalkforwardSummaryWire>),
    /// Reply to [`Request::ReadTrades`]: one page of a held run's trades.
    TradesPage(TradesPageWire),
    /// Reply to a [`Request::Summarized`] [`Request::RunParamscanProfile`]: the search's header, its first page of
    /// rows (each point's overrides and metric table) and the run it was saved as. BOXED for
    /// `clippy::large_enum_variant`; the wire shape is unchanged.
    ParamscanProfileSummary(Box<ParamscanProfileSummaryWire>),
    /// Reply to [`Request::ReadParamscanRows`]: one page of a held search's rows.
    ParamscanRows(ParamscanRowsPageWire),
    /// Reply to [`Request::ReadCurve`]: one page of a run's whole equity curve.
    CurvePage(CurvePageWire),
    /// Reply to [`Request::ListStudies`]: the server's studies and its study folder.
    Studies(WireStudyListing),
    /// Reply to [`Request::ListRuns`]: one page of the server's saved runs.
    Runs(WireRunList),
    /// Reply to [`Request::ReadRunArtifact`]: the bytes asked for, base64.
    RunArtifact(WireRunArtifact),
    /// Reply to [`Request::ListSdks`]: the server's SDKs.
    Sdks(WireSdkListing),
    /// Reply to [`Request::ReadSdkFile`]: the file's text, or the folder's entries.
    SdkFile(WireSdkFile),
    /// Reply to [`Request::CheckRhai`]: the script's `param(name, default)` knobs in declaration order, or why it
    /// did not compile or its top level did not run (`error`, rhai's words; `params` is then empty). A script that
    /// compiled but whose `file` the run refuses carries both: its `params` and the refusal's `error`.
    RhaiChecked {
        /// Each knob as `(name, default)`.
        params: Vec<(String, f64)>,
        /// The script's error, when it has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The error at its line and column (u29): the one row shape a Rust Build's refusal carries too
        /// (`vike_hub_protocol::refusal::HubRefusal::diagnostics`), so a surface places both the same way. Empty
        /// with no `error`, and from an older server.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        diagnostics: Vec<vike_utility::errors::SourceDiagnostic>,
    },
    /// Reply to [`Request::StrategyCatalog`].
    StrategyCatalog(WireStrategyCatalog),
    /// Reply to [`Request::Status`]: the backtesthub's own status block. BOXED.
    Status(Box<vike_hub_protocol::status::DaemonStatus>),
    /// A refusal the backtesthub DECLARED with an id (`crate::refusals`, and the connection loop's own,
    /// `vike_hub_protocol::refusal::RefusalHubLoop`): the hubs' refusal FRAME, to every client since protocol 10. The
    /// client returns it as the shared call error (`crate::refusals::call_error`).
    Refused(vike_hub_protocol::refusal::HubRefusal),
    /// Reply to [`Request::SubmitJob`], [`Request::JobStatus`] and [`Request::CancelJob`]: the job.
    Job(crate::job::JobWire),
    /// A progress frame of [`Request::JobResult`] (`vike_hub_protocol::progress`): the job's answer, or another frame,
    /// follows within its `next_in_ms`.
    Progress(vike_hub_protocol::progress::HubProgress),
    /// Reply to [`Request::TagRun`]: what was written.
    RunTagged(WireRunTagged),
    /// Reply to [`Request::ListPrunableRuns`]: what the retention would remove.
    PrunableRuns(WirePrunableRuns),
    /// Reply to [`Request::Quota`]: the connection's user and its tariff's units left.
    Quota(crate::job::QuotaWire),
    /// Reply to [`Request::PriceRun`]: the wrapped run's estimate in CPU units.
    RunPrice(crate::price::RunPrice),
    /// Reply to [`Request::HomeFile`]: what the operation did.
    HomeFile(crate::home_files::HomeFileAnswer),
}

/// `serde`'s skip of a field left at its default, so a frame that asks nothing of it keeps the bytes it had before it.
fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[path = "proto_tests.rs"]
#[cfg(test)]
mod proto_tests;
