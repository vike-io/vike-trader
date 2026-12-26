//! The `Welcome.features` strings a backtesthub advertises and its client negotiates on.
//!
//! An additive verb is negotiated by one of these strings, never by a `PROTO_VERSION` bump, and has
//! three legs: the server advertises it exactly when it serves the verb, the client refuses LOCALLY
//! without sending when it is absent, and an older server answers the unknown variant with
//! `Response::Error` and KEEPS the connection:
//! `docs/decisions/0112-an-additive-verb-is-negotiated-by-a-feature-string-never-by-a-version-bump.md`.
//!
//! The plane sentinels and the `auth` string both hubs push are `vike_hub_protocol`'s, and so is the msgpack switch
//! every hub advertises (`vike_hub_protocol::features::FEATURE_WIRE_MSGPACK`; here it also carries a whole report
//! without JSON inside JSON, `crate::msgpack_body`).

// ⚠ The Studio verbs' strings stood here and are RETIRED with their verbs (the research-cloud plan's row 5.4):
// `run_slice` (the Studio runners' sentinel), `run_paramscan`, `run_walkforward`, and the four that gated their DTOs'
// fields, `walkforward_search`, `slippage_model`, `attach_funding` and `rhai_parameters`. No daemon advertises them,
// so an older Studio refuses what it checks locally, and the daemon refuses a retired verb it is sent anyway in words
// (`vike_hub_protocol::plane::retired_verb`). A Studio writes the same knobs into a profile now, whose parser refuses
// a key it does not know.

/// The VERB-NAME capabilities, each a frozen token naming the verb it says is served: the backtesthub
/// advertises all three unconditionally (`crates/vike-backtesthub/src/backtesthub_server/dispatch.rs`'s
/// `served_features`), and an operator's probe (`vike-trader backend ping`) reads them. Unlike the
/// capabilities below they guard no field an older daemon would drop.
///
/// [`Request::ListStrategies`](super::Request::ListStrategies) is served.
pub const FEATURE_LIST_STRATEGIES: &str = "list_strategies";

/// [`Request::RunParamscanProfile`](super::Request::RunParamscanProfile) is served
/// ([`FEATURE_LIST_STRATEGIES`]' doc).
pub const FEATURE_RUN_PARAMSCAN_PROFILE: &str = "run_paramscan_profile";

/// [`Request::RunWalkforwardProfile`](super::Request::RunWalkforwardProfile) is served
/// ([`FEATURE_LIST_STRATEGIES`]' doc).
pub const FEATURE_RUN_WALKFORWARD_PROFILE: &str = "run_walkforward_profile";

/// Gates the compiled STUDY runner ([`Request::RunStudy`](super::Request::RunStudy) /
/// [`Response::StudyReport`](super::Response::StudyReport)) — `vike-backend study`'s wire half and what
/// `vike-trader research study` negotiates on (ruling 16 of
/// `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md`); negotiated per decision 0112.
///
/// ⚠ **The backtesthub (`vike-backend backtesthub --addr`) advertises it, never the data server**: a
/// study runs an engine, and ruling 7 of that spec puts every such verb on the backtest plane.
///
/// ⚠ **Unconditional on a daemon of this tree, and still a negotiated capability.**
/// `vike_backtesthub::backtesthub_server`'s `served_features` pushes it on every daemon now: the runner is
/// `vike-studio-core`'s and the server calls it directly. It was a MOUNT fact — pushed ONLY when a
/// `StudyRunFn` was handed in by a composition root, so `vike-backend backtesthub --addr` served a study
/// and a bare backtesthub bin refused it BY NAME — and an OLDER peer still behaves that way, which is why
/// the client keeps checking for the string. The client refuses BY NAME with nothing sent when it is
/// absent ([`crate::BacktesthubClient::run_study`]); `crates/vike-trader/src/cmd/research/study.rs` prints the richer
/// refusal with the `vike-backend study` escape hatch, and
/// `crates/vike-trader/tests/shipped_cli/study_report_refusal_cli.rs` drives it against the data daemon.
pub const FEATURE_STUDY: &str = "study";

/// Gates a parameter search that names its own SEARCH METHOD —
/// [`Request::RunParamscanProfile`](super::Request::RunParamscanProfile)'s `search` field and the
/// `rank_by` value `"multi"`. An optional field an old server would silently ignore, so it has its own
/// string (decision 0112, verdict 3).
///
/// ⚠ **The field alone is the DEFECT.** [`Request`](super::Request) has no `deny_unknown_fields`, so a
/// daemon predating `search` decodes the frame, drops it, runs the exhaustive grid and answers a normal
/// [`Response::ParamscanReport`](super::Response::ParamscanReport). The client cannot tell a Bayesian
/// search from a grid by looking at one — the silent downgrade #1750 ended when it retired `--search`.
/// So:
///
/// - the backtesthub advertises it UNCONDITIONALLY — a BUILD fact, because
///   `vike_backtesthub::backtesthub_server` is a DEFAULT-build module and every build that links the crate
///   has the arm. ⚠ [`FEATURE_STUDY`] is advertised unconditionally too now; it was a MOUNT fact,
///   conditional on a runner injected from a crate above that daemon, until it was called directly;
/// - the client refuses LOCALLY, WITHOUT SENDING, when the request needs it
///   ([`SearchSelectionWire::needs_capability`](super::SearchSelectionWire::needs_capability));
/// - a server predating the FIELD still decodes the frame and keeps the connection, so the refusal
///   is a client-side courtesy rather than the only guard against a desync.
pub const FEATURE_SEARCH_METHOD: &str = "search_method";

/// Gates the strategy-FILE verbs a Studio lists, opens and saves a file with (the owner's ruling of
/// 2026-11-13: the backtesthub manages the strategy files):
/// [`Request::ListStrategyFiles`](super::Request::ListStrategyFiles) (each file of the daemon's
/// `strategies/` folder with its states),
/// [`Request::ReadStrategyFile`](super::Request::ReadStrategyFile) (one file's text) and
/// [`Request::SaveStrategyFile`](super::Request::SaveStrategyFile) (write one); negotiated per
/// decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`): the verbs
///   serve the folder every build has (a key-less daemon refuses the SAVE in words);
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent
///   ([`crate::BacktesthubClient::list_strategy_files`],
///   [`crate::BacktesthubClient::read_strategy_file`],
///   [`crate::BacktesthubClient::save_strategy_file`]);
/// - an older daemon answers either verb `Error` and keeps the connection. Its `ListStrategies` is
///   no fallback: before plan 2b that verb named compiled strategies, which no file names.
pub const FEATURE_STRATEGY_FILES: &str = "strategy_files";

/// Gates [`Request::BuildStrategyFile`](super::Request::BuildStrategyFile): a Studio's Build, which this
/// daemon forwards to the strategy builder it alone dials (decision 0288's amendment of 2026-11-16: no
/// person holds the builder's key any more); negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`): a daemon started
///   with no builder (outside `vike-backend`) answers the verb with a refusal in words, and a key-less
///   one refuses it outright;
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent
///   ([`crate::BacktesthubClient::build_strategy_file`]).
pub const FEATURE_BUILD_STRATEGY_FILE: &str = "build_strategy_file";

/// Gates the SDK a Studio Build names for its `.rs` file (decision 0296, the owner's yes of 2026-11-19):
/// [`Request::BuildStrategyFile`](super::Request::BuildStrategyFile)'s `sdk` (a run names its SDK in its profile's
/// `[strategy] sdk`, which an older daemon's parser refuses rather than drops). An optional field an older
/// daemon would silently drop and build the file's own SDK (decision 0112, verdict 3), so:
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client refuses LOCALLY, WITHOUT SENDING, a request that names an SDK when it is absent
///   (`crate::BacktesthubClient`'s `refuse_unserved_sdk`);
/// - a request naming none needs nothing: its bytes are an older client's.
pub const FEATURE_STRATEGY_SDK: &str = "strategy_sdk";

/// Gates the server's in-memory MIGRATE of a strategy file's text (decision 0296's amendment of
/// 2026-12-10): [`Request::MigrateStrategyFile`](super::Request::MigrateStrategyFile), and a
/// [`Request::BuildStrategyFile`](super::Request::BuildStrategyFile) that asks `migrate`; negotiated per
/// decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`): a daemon handed no
///   SDK reader or no builder answers the verb with a refusal in words, and a key-less one refuses it outright;
/// - the client refuses the verb LOCALLY, WITHOUT SENDING, when it is absent
///   ([`crate::BacktesthubClient::migrate_strategy_file`]), and asks no `migrate` of a Build
///   ([`crate::BacktesthubClient::build_or_migrate_strategy_file`]): an older daemon would drop the field and
///   answer the pin's refusal, which is what it answers then.
pub const FEATURE_MIGRATE_STRATEGY_FILE: &str = "migrate_strategy_file";

/// Gates the SUMMARIZED runs (decision 0078's amendment of 2026-11-16): [`Request::Summarized`](super::Request::Summarized)
/// and [`Request::ReadTrades`](super::Request::ReadTrades) (and the retired Studio scan's `ReadPoint`); negotiated per
/// decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent
///   ([`crate::BacktesthubClient::read_trades`]): such a daemon is older than the summary, and the desktop and the
///   backtesthub ship together;
/// - an older daemon answers the verb `Error` and keeps the connection.
pub const FEATURE_RUN_SUMMARY: &str = "run_summary";

/// Gates the WHOLE curve on request (decision 0078's amendment of 2026-11-18): a summarized single run's
/// whole equity curve held on the daemon and paged by [`Request::ReadCurve`](super::Request::ReadCurve),
/// and [`Request::Summarized`](super::Request::Summarized) over a profile's `RunBacktest`; negotiated per
/// decision 0112, beside [`FEATURE_RUN_SUMMARY`].
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent
///   ([`crate::BacktesthubClient::read_curve`], [`crate::BacktesthubClient::run_backtest_summary`]): an
///   older daemon holds no whole curve, and refuses a summarized `RunBacktest` in words;
/// - an older daemon answers `ReadCurve` as an undecodable frame, an `Error`, and keeps the connection.
pub const FEATURE_RUN_CURVE: &str = "run_curve";

/// Gates the SUMMARIZED parameter search of a profile (decision 0078's amendment of 2026-11-19, the owner's "do
/// 1-7"): [`Request::Summarized`](super::Request::Summarized) around
/// [`Request::RunParamscanProfile`](super::Request::RunParamscanProfile), answered
/// [`Response::ParamscanProfileSummary`](super::Response::ParamscanProfileSummary) (each point's overrides and metric
/// table, no trade and no curve, its first page), and [`Request::ReadParamscanRows`](super::Request::ReadParamscanRows),
/// the later pages; negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client asks for the summary only from a backtesthub that advertises it and asks an older one for the
///   whole report ([`crate::BacktesthubClient::run_paramscan_profile_answer`]);
///   [`crate::BacktesthubClient::read_paramscan_rows`] refuses LOCALLY, nothing sent, without it;
/// - an older backtesthub refuses a summarized search in words (its summarizer has no arm for it) and answers
///   `ReadParamscanRows` as an undecodable frame, an `Error`, keeping the connection.
pub const FEATURE_PARAMSCAN_PROFILE_SUMMARY: &str = "paramscan_profile_summary";

/// Gates the SUMMARIZED walk-forward of a profile (the research-cloud plan's row 5.2):
/// [`Request::Summarized`](super::Request::Summarized) around
/// [`Request::RunWalkforwardProfile`](super::Request::RunWalkforwardProfile), answered
/// [`Response::WalkforwardSummary`](super::Response::WalkforwardSummary), the Studio walk's own summary (its stitched
/// curve thinned with each kept sample's time, which the JSON report drops, and its cost stamp); negotiated per
/// decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - a client with another route reads it before it sends; [`crate::BacktesthubClient::run_walkforward_profile_summary`]
///   itself sends regardless, its one text a refusal of the far side's (no local refusal text joins the string-built
///   failure ratchet ahead of this plane's typed refusals);
/// - an older backtesthub refuses a summarized profile walk in words BEFORE it walks (its summarizer has no arm for
///   it) and keeps the connection.
pub const FEATURE_WALKFORWARD_PROFILE_SUMMARY: &str = "walkforward_profile_summary";

/// Gates the answer FROM A SAVED RUN (decision 0078's amendment of 2026-11-20, the owner's "do"): a backtesthub that
/// advertises it may answer a run request IDENTICAL to one it saved from that saved run, saying so (a summary's
/// `answered_from_saved_run`, a text report's last key of that name), and reads
/// [`Request::Fresh`](super::Request::Fresh), which runs the wrapped request even then; negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client wraps a run in `Fresh` only toward a backtesthub that advertises it
///   ([`crate::BacktesthubClient::set_fresh`]): an older one answers nothing from a saved run, so the plain request
///   already recomputes there, and it could not decode the wrapper;
/// - an older client never sends `Fresh` and ignores the new field and key.
pub const FEATURE_RUN_FROM_SAVED: &str = "run_from_saved";

/// Gates the server's STUDY FOLDER (studies run only on the server, the owner's ruling of 2026-11-19):
/// [`Request::ListStudies`](super::Request::ListStudies), and `RunStudy`'s
/// [`tier`](super::StudyRunRequestWire::tier) and [`recipe`](super::StudyRunRequestWire::recipe) name;
/// negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent
///   ([`crate::BacktesthubClient::list_studies`], and [`crate::BacktesthubClient::run_study`] for a
///   request that names a tier or a recipe file): an older daemon would drop the two fields and run the
///   Rust study of that name, an answer to a different question;
/// - an older daemon answers `ListStudies` `Error` and keeps the connection.
pub const FEATURE_STUDY_FILES: &str = "study_files";

/// Gates the server's SAVED RUNS as the Studio reads them: [`Request::ListRuns`](super::Request::ListRuns)
/// and [`Request::ReadRunArtifact`](super::Request::ReadRunArtifact); negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent
///   ([`crate::BacktesthubClient::list_runs`], [`crate::BacktesthubClient::read_run_artifact`]);
/// - an older daemon answers either verb `Error` and keeps the connection.
pub const FEATURE_RUN_FILES: &str = "run_files";

/// Gates the versioned strategy SDK's SOURCE as the Studio reads it (decision 0296, verdict 3; the owner's
/// approval of 2026-11-19): [`Request::ListSdks`](super::Request::ListSdks) and
/// [`Request::ReadSdkFile`](super::Request::ReadSdkFile); negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`): a daemon started
///   outside `vike-backend` reads no SDK and answers either verb with a refusal in words;
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent
///   ([`crate::BacktesthubClient::list_sdks`], [`crate::BacktesthubClient::read_sdk_file`]);
/// - an older daemon answers either verb `Error` and keeps the connection.
pub const FEATURE_SDK_SOURCE: &str = "sdk_source";

/// Gates the Rhai AUTHORING reads MCP's strategy tools ask the server (the owner's "server, not PC" of
/// 2026-11-25: a check passes or fails as the server that runs the strategy says):
/// [`Request::CheckRhai`](super::Request::CheckRhai) (compile a script and run its top level once) and
/// [`Request::StrategyCatalog`](super::Request::StrategyCatalog) (the templates and the callable indicators);
/// negotiated per decision 0112. A Studio may ask them too.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`): the Rhai host is in every
///   build;
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent (`crate::client::RefusalBacktesthubAuthoring`);
/// - an older daemon answers either as undecodable, an `Error`, and keeps the connection.
pub const FEATURE_RHAI_AUTHORING: &str = "rhai_authoring";

/// Gates the JOBS (decision 0078's amendment of 2026-12-10): [`Request::SubmitJob`](super::Request::SubmitJob),
/// [`Request::JobStatus`](super::Request::JobStatus), [`Request::JobResult`](super::Request::JobResult) (its answer
/// preceded by `vike_hub_protocol::progress::HubProgress` frames) and
/// [`Request::CancelJob`](super::Request::CancelJob); negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`): every daemon runs every run as
///   a job;
/// - the client submits and then waits for a run toward a daemon that advertises it, and sends the run verb itself to
///   an older one (`crate::BacktesthubClient`'s `run_request`); a job verb asked of an older one is refused LOCALLY,
///   WITHOUT SENDING (`vike_hub_protocol::call::HubCallError::NotOffered`);
/// - an older daemon answers a job verb as undecodable, an `Error`, and keeps the connection.
pub const FEATURE_JOBS: &str = "jobs";

/// Gates the saved runs as a READER of them needs them (the cloud plan's row 4.5: `vike-trader backtest ls/show/diff/gate/
/// tag/prune` read and write saved runs through the server, as the Studio does): a [`Request::ListRuns`](super::Request::ListRuns)
/// page asked `whole` (each row its manifest and its documents, the page the marks),
/// [`Request::ReadRunArtifact`](super::Request::ReadRunArtifact) of a run's own documents (`report.json`, …) as well as
/// a study's artifacts, [`Request::TagRun`](super::Request::TagRun) and
/// [`Request::ListPrunableRuns`](super::Request::ListPrunableRuns); negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent ([`crate::BacktesthubClient::list_runs_whole`],
///   [`crate::BacktesthubClient::tag_run`], [`crate::BacktesthubClient::prunable_runs`]);
/// - an older daemon reads a `whole` page as a plain one (it ignores the key), answers a run's own document and the
///   two new verbs `Error`, and keeps the connection.
pub const FEATURE_RUN_READS: &str = "run_reads";

/// Gates [`Request::Quota`](super::Request::Quota), who the connection is and what its tariff leaves it (the
/// research-cloud plan's row 4.6); negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`): a daemon with no tariff table
///   answers it too, with no quota;
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent ([`crate::BacktesthubClient::quota`]);
/// - an older daemon answers it as undecodable, an `Error`, and keeps the connection.
pub const FEATURE_QUOTA: &str = "quota";

/// Gates [`Request::PriceRun`](super::Request::PriceRun): a run's estimate in CPU units, asked before it runs (the
/// research-cloud plan's row 4.7; units since protocol 11); negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent ([`crate::BacktesthubClient::run_price`]);
/// - an older daemon answers the verb as undecodable, an `Error`, and keeps the connection.
pub const FEATURE_RUN_PRICE: &str = "run_price";

/// Gates [`Request::HomeFile`](super::Request::HomeFile), the ONE file service of a user's home (the cloud plan's row
/// 11.5); negotiated per decision 0112.
///
/// - the backtesthub advertises it unconditionally, a BUILD fact (`served_features`);
/// - the client refuses LOCALLY, WITHOUT SENDING, when it is absent ([`crate::BacktesthubClient::home_file`]);
/// - an older daemon answers the verb as undecodable, an `Error`, and keeps the connection.
pub const FEATURE_HOME_FILES: &str = "home_files";
