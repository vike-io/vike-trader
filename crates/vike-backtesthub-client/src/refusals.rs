//! The backtesthub's refusals, declared once (`vike_errors::error_enum!`) in the crate the daemon and every reader of
//! its wire link, and sent as the hubs' refusal frame (`vike_hub_protocol::refusal::HubRefusal`,
//! [`crate::proto::Response::Refused`]) to EVERY client: since protocol 10 a client from before is refused at the
//! handshake, so none reads a bare `Error` in a frame's place. [`frame`] builds the frame of any family, its shown id
//! kept.
//!
//! What a refusal means for asking again is each id's `outcome` (`RefusalBacktesthubId::failure_outcome`), and
//! [`call_error`] turns a frame into the shared call error a client returns
//! (`vike_hub_protocol::call::HubCallError`): `NotNow` for "ask again later", `Refused` for a final no. Only the
//! hub-protocol texts this plane does not own stay `Response::Error` (`vike_hub_protocol::handshake`'s
//! `already_authenticated`, `vike_hub_protocol::plane`'s wrong-plane and retired-verb words).
//!
//! The plane's families, one each: [`RefusalBacktesthub`] (the jobs', a tariff's, and a read's `backtest.read.*`, so an
//! unknown run and an unknown job answer alike), [`RefusalBacktesthubRun`], [`RefusalBacktesthubRequest`],
//! [`RefusalBacktesthubStudy`], [`RefusalBacktesthubStrategyFile`], [`RefusalBacktesthubSdk`]. Each template writes,
//! byte for byte, the words its site wrote before it was typed. A refusal typed below keeps its own id (a `carries`
//! variant around a `vike_utility::errors::CarriedRefusal`, its frame under that id); foreign words are a text field.
//! Stored words with no id (a run saved before its ids were) ride [`RefusalBacktesthubLegacy`], never read back into
//! an id.

use vike_errors::{ErrorEnum, ErrorId, KeptError, KeptParam};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::refusal::HubRefusal;
use vike_utility::errors::{CarriedRefusal, Declared, FailureOutcome};
use vike_utility::fnv::fnv1a64;

vike_errors::error_enum! {
    /// A backtesthub refusal a client decides on: the jobs' (decision 0078's amendment of 2026-12-10) and a tariff's
    /// (in CPU units, decision 0330).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthub with ids RefusalBacktesthubId {
        /// No job of this id that the asking user may read: never submitted here, another user's, or one this daemon
        /// no longer holds (it holds the jobs since it started, and the newest `kept` that ended). Its run, when it
        /// saved one, stays a saved run of that id.
        JobUnknown { job: String, kept: usize } => "backtest.job.unknown":
            "no job {job:?} of yours on this backtesthub: it holds the jobs submitted since it started, the newest \
             {kept} ended ones among them. A run it saved is still listed by ListRuns under its id",
        /// The daemon already holds `limit` jobs, waiting or running: nothing was queued. Ask again once one has ended.
        JobsFull { limit: usize } => outcome NotNow, "backtest.job.full":
            "this backtesthub already holds {limit} jobs, waiting or running: nothing was queued. Submit it again \
             once one has ended",
        /// A research-cloud user already holds `limit` jobs, waiting or running: nothing was queued.
        UserJobsFull { limit: usize } => outcome NotNow, "backtest.job.user_full":
            "you already hold {limit} jobs, waiting or running: nothing was queued. Submit it again once one of \
             yours has ended",
        /// The research cloud's users together hold the `shared` places the job table keeps for them (the rest is
        /// the box owner's): nothing was queued.
        CloudJobsFull { shared: usize } => outcome NotNow, "backtest.job.cloud_full":
            "the research cloud's users already hold {shared} jobs, waiting or running: nothing was queued. Submit \
             it again shortly",
        /// The run is estimated at `estimate` units and the caller's `tariff` has `available` left beside its running
        /// jobs (decision 0330): nothing was queued. More are credited at `credit_at` (UTC); `Request::Quota` reads
        /// what is left.
        QuotaExhausted { estimate: u64, available: u64, tariff: String, credit_at: String }
            => outcome NotNow, "backtest.quota.exhausted":
            "this run is estimated at {estimate} units and your {tariff} tariff has {available} left beside your \
             running jobs: nothing was queued. More units are credited at {credit_at}",
        /// The job was stopped because its user's units ran out while it ran (`used` spent by it; decision 0330): it
        /// was charged what was left, and no report was built. More are credited at `credit_at` (UTC).
        UnitsRanOut { used: u64, credit_at: String } => outcome NotNow, "backtest.quota.ran_out":
            "your units ran out while this run spent {used} and it was stopped: no report was built, and it was \
             charged what was left. More units are credited at {credit_at}",
        /// The job spent its tariff's `cap` units, the most one job may (decision 0330), and was stopped: charged
        /// `cap`, no report built. The same run would spend it again.
        JobUnitCap { cap: u64 } => "backtest.job.unit_cap":
            "the run spent {cap} units, the most one job of your tariff may, and was stopped: no report was built. \
             The same run would spend it again: run fewer points, a shorter window or a lighter strategy",
        /// The run is estimated at `estimate` units, past its tariff's `cap` for one job (decision 0330): nothing was
        /// queued.
        JobOverUnitCap { estimate: u64, cap: u64 } => "backtest.job.over_unit_cap":
            "this run is estimated at {estimate} units, more than the {cap} one job of your tariff may spend: \
             nothing was queued. Run fewer points, a shorter window or a lighter strategy",
        /// A metered request this backtesthub would run in its own process (`why`), where nothing stops it at its
        /// tariff's cap (decision 0330): nothing was queued. A fault of the server's set-up, not of the request.
        Unmetered { why: String } => "backtest.quota.unmetered":
            "this backtesthub cannot meter the run ({why}), so it does not run it under a tariff: nothing was \
             queued. A fault of the server, not of the request",
        /// A metered job whose own cgroup could not be made, so nothing could count or stop it (decision 0330): it ran
        /// nothing and was charged nothing. A fault of the server.
        JobUnmetered => "backtest.job.unmetered":
            "the backtesthub could not make this job's own cgroup, so it could not count or stop it under your \
             tariff: nothing ran and nothing was charged",
        /// `SubmitJob` around a request that is no run (`verb`, its wire tag): only a run is a job.
        NotARun { verb: &'static str } => "backtest.job.not_a_run":
            "{verb} is no run: a job is a run verb (RunBacktest, RunParamscanProfile, RunWalkforwardProfile, \
             RunSlice, RunParamscan, RunWalkforward, RunStudy), summarized or asked fresh",
        /// The job was cancelled (`CancelJob`) before its run ended; `stopped` is where its run stopped.
        Cancelled { stopped: String } => "backtest.job.cancelled":
            "cancelled: the job was cancelled, so {stopped} and no report was built",
        /// The run passed its deadline (`seconds` from its start, its wait in the queue not counted) and was stopped as
        /// a cancel stops it. The same run would pass it again: shorten it (fewer points, a shorter window).
        Deadline { seconds: u64 } => "backtest.job.deadline":
            "the run passed its deadline of {seconds} s from its start and was stopped: no report was built. The \
             same run would pass it again: run fewer points or a shorter window",
        /// The run passed its memory cap of `mib`: a sandboxed child had an allocation refused under its address-space
        /// cap and died, or, where the run has a cgroup of its own, the kernel killed its processes there past its
        /// `memory.max`; the daemon goes on. The same run would hit it again.
        OverMemory { mib: u64 } => "backtest.job.memory":
            "the run's sandboxed processes passed their memory cap of {mib} MiB and were stopped: no report was \
             built. The same run would hit it again: hold less in the strategy, or run fewer symbols or a shorter \
             window",
        /// A job verb asked of a backtest server that does not advertise `jobs` (`crate::proto::FEATURE_JOBS`): it
        /// predates them, and the CLIENT refused, nothing sent.
        JobsUnserved => "backtest.job.unserved":
            "the backtest server does not advertise `jobs` (it predates them): deploy the server. Nothing was sent.",
        /// `TagRun` of a run that is not a FINISHED run of this daemon's runs folder (`why`: not a run id, no such
        /// directory, or no manifest yet): nothing was written.
        RunNotFinished { run: String, why: String } => "backtest.run.not_finished":
            "no finished run {run:?} on this backtesthub ({why}): nothing was written",
        /// `TagRun` whose tag or mark could not be written (`why`: the name is no mark name, or the file write
        /// failed); what was written before it stays.
        TagNotWritten { run: String, why: String } => "backtest.run.tag_not_written":
            "run {run}: {why}",
        /// `ListPrunableRuns` when what the retention would remove cannot be known (`why`: a mark that cannot be
        /// read, the runs folder unreadable): the retention removes nothing while it cannot know.
        PruneUnknowable { why: String } => "backtest.run.prune_unknowable":
            "what the saved-run retention would remove cannot be known: {why}",
        /// `PriceRun` asked of a backtest server that does not advertise `run_price` (`crate::proto::FEATURE_RUN_PRICE`):
        /// it predates run prices, and the CLIENT refused, nothing sent.
        PriceUnserved => "backtest.price.unserved":
            "the backtest server does not advertise `run_price` (it predates run prices): deploy the server. \
             Nothing was sent.",
        /// `PriceRun` around a request (`verb`, its wire tag) that is no run: only a profile run or a study has an
        /// estimate.
        PriceNotARun { verb: &'static str } => "backtest.price.not_a_run":
            "{verb} is no run, so it has no estimate: ask the estimate of RunBacktest, RunParamscanProfile, \
             RunWalkforwardProfile or RunStudy, summarized or asked fresh",
        /// `PriceRun` of a run whose estimate cannot be computed (`why`: its profile is refused, or its data plan or
        /// its windows cannot be made): the run itself would be refused the same way.
        PriceUnknown { why: String } => "backtest.price.unknown":
            "the run's estimate cannot be computed, and the run would be refused the same way: {why}",
        /// `HomeFile` of a path that is no file of the asking user's home (`why`: empty, absolute, a `..`, a folder the
        /// home does not hold, a link on the way or one that leads out): nothing was read or written.
        HomePath { path: String, why: String } => "backtest.home.path":
            "{path:?} is no file of your home: {why}. A path is `/`-separated under one of the home's folders: \
             strategies, indicators, research, runs, marks",
        /// `HomeFile` writing under `runs/` or `marks/`, which the backtesthub alone writes (a user reads and deletes
        /// them): nothing was written.
        HomeWrittenByTheServer { path: String } => "backtest.home.written_by_the_server":
            "{path:?} is a saved run's or a mark's file, which the backtesthub alone writes: read or delete it, \
             nothing was written",
        /// `HomeFile` whose file could not be read, written or removed (`why`: missing, a folder, not UTF-8, too big,
        /// the filesystem's error).
        HomeFileFailed { path: String, why: String } => "backtest.home.file":
            "{path:?}: {why}",
        /// `HomeFile` reading or saving a file bigger than `crate::home_files::HOME_FILE_MAX_BYTES` (`max`): nothing
        /// was read or written, so no save leaves a file the service cannot read back.
        HomeFileTooBig { path: String, bytes: u64, max: u64 } => "backtest.home.too_big":
            "{path:?} is {bytes} bytes, more than the {max} a home file may hold: nothing was read or written (a \
             saved run's documents are paged by ReadRunArtifact)",
        /// A queued job whose thread could not be started (`why`, the system's words): nothing ran.
        JobUnstarted { why: String } => "backtest.job.unstarted":
            "the backtesthub could not start a thread for this job ({why}): nothing ran",
        /// A job's run (`verb`) panicked inside the daemon (`text`, the panic's first 400 characters): a defect of the
        /// server.
        JobPanicked { verb: &'static str, text: String } => "backtest.job.panicked":
            "{verb} failed inside the backtesthub, which is a defect of the server, not of the request: it \
             panicked with \"{text}\" and produced no result",
        /// A read of a run (its trades, points, rows or curve) that is no summarized run of the reader's: never a run,
        /// another user's, one nothing saved that the daemon no longer holds (it holds the newest `held`). One text
        /// for all, so an id learns nothing.
        UnknownRun { run: String, held: usize } => "backtest.read.unknown_run":
            "the backtesthub has no summarized run {run} of yours: a run's trades, points, rows and whole curve \
             are read by the id its summary names (`run`), from the newest {held} runs it holds in memory or \
             from the run it saved; a run nothing saved is gone once newer runs or a restart replace it. Run it \
             again.",
        /// `ReadCurve` of a run that keeps no whole equity curve (`why`).
        NoCurve { run: String, why: RefusalBacktesthubCurve } => "backtest.read.no_curve":
            "the backtesthub holds no whole equity curve of run {run}: it keeps one for a single run in memory \
             and in the run it saved ({why}). Run it again.",
        /// A read of point `index` of a run of `points` points.
        NoPoint { run: String, points: usize, index: usize } => "backtest.read.no_point":
            "run {run} has {points} point(s); there is no point {index}",
        /// `ReadTrades` of a run whose profile kept no trade list (decision 0078's amendment of 2026-12-28): its
        /// statistics are over every trade, and the list itself was neither answered nor saved.
        NoTradeList { run: String } => "backtest.read.no_trade_list":
            "run {run} kept no list of its trades: its statistics count every trade, and the list is kept only \
             when its profile writes [report] closed_trades_list = true. Run it again with that key to read \
             its trades.",
        /// A page of a search's rows whose row `row` (from 0, of the page) names other overrides than its first row:
        /// a page sends its names once (protocol 10's `axes`), so it was not sent. A guard: one search runs one grid.
        ScanAxesMixed { row: usize } => "backtest.read.scan_axes_mixed":
            "row {row} of this page of the search names other parameters than its first row: a page of a \
             search's rows names its parameters once, so it was not sent",
    }
}

vike_errors::error_enum! {
    /// Why a run keeps no whole equity curve to read ([`RefusalBacktesthub::NoCurve`]).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubCurve with ids RefusalBacktesthubCurveId {
        /// The run is held as its event log, and this daemon has no store to rebuild its curve from.
        LogOnly => "backtest.read.curve_log_only":
            "it is held as its event log, and nothing here rebuilds a curve",
        /// The rebuild from the event log refused (`why`, its words: the data changed, or a read failed).
        NotRebuilt { why: String } => "backtest.read.curve_not_rebuilt":
            "its curve was not rebuilt from its event log: {why}",
        /// The run is a scan or a search, which keeps no single curve.
        ScanOrSearch => "backtest.read.curve_scan_or_search": "it is a scan or a search",
    }
}

vike_errors::error_enum! {
    /// Why a run the backtesthub was asked for produced no answer: its strategy, the harness, or its report.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubRun with ids RefusalBacktesthubRunId {
        /// A strategy FILE could not be run: its build, its load or its sandboxed child failed (`why`, their words).
        Strategy { why: String } => "backtest.run.strategy": "strategy: {why}",
        /// A `.rs` strategy's run on a daemon handed no build to state to its sandboxed child.
        SandboxUnstarted => "backtest.run.sandbox_unstarted":
            "strategy: the strategy sandbox was not started: this process was handed no build to state to its \
             child (it was started outside `vike-backend`, which hands it in)",
        /// The harness refused or failed the run (`vike_backtest::HarnessError`'s words); a typed profile refusal
        /// inside it keeps its own id.
        Failed { refusal: CarriedRefusal } => carries refusal, "backtest.run.failed": "{refusal}",
        /// The run's `report` (a data plan, a report, a search's) could not be written as JSON (`why`, serde's words).
        Unserialized { report: &'static str, why: String } => "backtest.run.unserialized":
            "{report} serialize failed: {why}",
        /// The saved run a summarized run left (its profile and the plain verb's whole report) is `bytes` long on its
        /// sandboxed child's pipe, past `limit`, the most one frame carries
        /// (`vike_hub_protocol::frame::MAX_FRAME_LEN`), so nothing of it was written and this was answered in the run's
        /// place (`vike_backtesthub`'s `strategy_sandbox::serve_child`), never a run answered and silently left
        /// unsaved. The same request would pass it again.
        SavedRunTooLarge { bytes: u64, limit: u64 } => "backtest.run.saved_run_too_large":
            "the run finished, but its saved run is {bytes} bytes, more than the {limit} one frame may carry, so it \
             was neither saved nor answered: run it over fewer symbols or a shorter range",
        /// A summarized search's row could not be handed on to its saver or its sandbox's pipe (`why`).
        RowNotHandedOn { why: String } => "backtest.run.row_not_handed_on":
            "a summarized search's row was not handed on: {why}",
        /// The run's answer is `bytes` long, past `limit`, the most one frame carries
        /// (`vike_hub_protocol::frame::MAX_FRAME_LEN`, on the client wire and on a sandboxed child's pipe alike), so
        /// this was sent in its place: by the child before it wrote the answer, by the hub before it answered the
        /// client (`crate::msgpack_body::write_reply`). A whole search's report grows past it; the summarized one sends
        /// its points one a frame. The same request would pass it again.
        AnswerTooLarge { bytes: u64, limit: u64 } => "backtest.run.answer_too_large":
            "the run's answer is {bytes} bytes, more than the {limit} one answer may carry, so it was not sent: \
             ask for the summarized report instead (`vike-trader backtest` without `--whole`), which sends a \
             search point by point",
    }
}

vike_errors::error_enum! {
    /// A request the backtesthub refuses before it runs anything: the wrong kind of run for its verb, a profile it
    /// may not run, a verb its connection does not admit, or one that panicked.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubRequest with ids RefusalBacktesthubRequestId {
        /// `RunBacktest` sent a grid: it runs ONE point.
        GridSentToSingle => "backtest.request.grid_sent_to_single":
            "profile has a [paramscan] table — a single backtest runs ONE point and would ignore the grid; run it \
             as a parameter search (RunParamscanProfile: `vike-trader backtest` routes it there, the MCP tool is \
             `run_sweep`), or drop the [paramscan] table",
        /// `RunParamscanProfile` sent no grid.
        NoGrid => "backtest.request.no_grid":
            "profile has no [paramscan] table — a parameter search needs a grid, e.g. `[paramscan]\nfast = [5, \
             10, 15]`",
        /// `RunBacktest` or `RunParamscanProfile` sent a walk: neither walks.
        WalkSentElsewhere => "backtest.request.walk_sent_elsewhere":
            "profile has a [walkforward] table — this verb runs no walk and would ignore it, answering one run \
             over the whole range; run it as a walk-forward (RunWalkforwardProfile: `vike-trader backtest` routes it \
             there, the MCP tool is `run_walk_forward`), or drop the [walkforward] table",
        /// `RunParamscanProfile` sent a permutation test: a search runs none.
        PermutationSentToSearch => "backtest.request.permutation_sent_to_search":
            "profile has a [permutation] table — a parameter search runs no permutation test and would ignore \
             it; run it as the test (RunBacktest: `vike-trader backtest` routes it there, the MCP tool is \
             `run_backtest`), or drop the [permutation] table",
        /// The wire profile does not parse or validate (the harness's words); a typed profile refusal keeps its id.
        ProfileUnreadable { refusal: CarriedRefusal } => carries refusal, "backtest.request.profile_unreadable":
            "profile parse/validate failed: {refusal}",
        /// The wire profile's strategy files or kept instrument rows refused it (the harness's words).
        ProfileRefused { refusal: CarriedRefusal } => carries refusal, "backtest.request.profile_refused":
            "profile refused: {refusal}",
        /// A served daemon's profile names a resolution file (`[exchange.resolution] path`): it may not open one.
        ResolutionFile => "backtest.request.resolution_file":
            "profile refused: `[exchange.resolution] path` names a file on this daemon's box, and a profile sent to \
             it may not open one. List the winners under `[exchange.resolution.winners]`, or run the profile file \
             where it lives: `vike-trader backtest run --local --profile <file>`.",
        /// A served daemon's profile names a data file (`data.file`): it may not open one.
        DataFile => "backtest.request.data_file":
            "profile refused: `data.file` names a file on this daemon's box, and a profile sent to it may not open \
             one. Import the file (`csv-bars`) and read its lane with `data.source`, or run the profile where the \
             file lives: `vike-trader backtest run --local --profile <file>`.",
        /// The search's method or ranking was refused (`vike_backtest::search::select`'s words).
        Search { why: String } => "backtest.request.search": "{why}",
        /// A summarized search's parts asked of a request that is none.
        NotASummarizedSearch => "backtest.request.not_a_summarized_search": "not a summarized search",
        /// The strategy-file build's answer asked of a request (`verb`) that is no Build and no migrate.
        NotABuild { verb: &'static str } => "backtest.request.not_a_build": "{verb} is no strategy-file build",
        /// A verb (`verb`, its wire tag) only the connection loop answers, sent inside another request.
        LoopVerb { verb: &'static str } => "backtest.request.loop_verb":
            "{verb} is answered by the backtesthub's connection loop, never inside another request",
        /// A home file write (`verb`) on a daemon with no hub keys, which authenticates nothing.
        SaveNeedsKeys { verb: &'static str } => "backtest.request.save_needs_keys":
            "{verb} refused: this backtesthub has no hub keys, so it authenticates nothing and a saved strategy \
             file would be open to any local process. Configure its hub keys (the `hub_key` rows `vike-trader \
             backend mint-missing` files) and save over a connection that authenticated with the Control key.",
        /// A Build or a migrate (`verb`) on a daemon with no hub keys, which authenticates nothing.
        BuildNeedsKeys { verb: &'static str } => "backtest.request.build_needs_keys":
            "{verb} refused: this backtesthub has no hub keys, so it authenticates nothing and would hand any \
             local process's source to the strategy builder. Configure its hub keys (the `hub_key` rows \
             `vike-trader backend mint-missing` files) and build over a connection that authenticated with the \
             Control key.",
        /// A request (`verb`) panicked inside the daemon (`text`, the panic's first 400 characters): a defect of the
        /// server.
        Panicked { verb: &'static str, text: String } => "backtest.request.panicked":
            "{verb} failed inside the backtesthub, which is a defect of the server, not of the request: it \
             panicked with \"{text}\" and produced no result. The connection is still open",
        /// `Summarized` around a request (`verb`) that has no summary.
        NoSummary { verb: &'static str } => "backtest.request.no_summary":
            "Summarized wraps a RunBacktest or a RunWalkforwardProfile (a RunParamscanProfile is summarized row \
             by row); {verb} has no summary",
    }
}

vike_errors::error_enum! {
    /// Why a study's backtest step answered no outcome (the backtesthub's `StudySim`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubStudy with ids RefusalBacktesthubStudyId {
        /// The study's profile does not write as TOML (`why`, its words).
        ProfileNotABacktest { why: String } => "backtest.study.profile_not_a_backtest":
            "profile does not describe a backtest: {why}",
        /// The backtest answered something other than a report (`answer`, its debug words).
        NotAReport { answer: String } => "backtest.study.not_a_report":
            "the backtest answered {answer}, not a report",
        /// The backtest's report is no JSON (`why`, serde's words). Not produced since protocol 10's step V7, which reads
        /// the report typed; its published id stays (an id never leaves the catalog).
        ReportUnreadable { why: String } => "backtest.study.report_unreadable":
            "the backtest's report does not read: {why}",
        /// The backtest's report lacks the number `key`. Not produced since step V7, as [`Self::ReportUnreadable`].
        ReportNumberMissing { key: &'static str } => "backtest.study.report_number_missing":
            "the backtest's report has no number `{key}`",
        /// The backtest's report lacks its trade count. Not produced since step V7, as [`Self::ReportUnreadable`].
        ReportTradesMissing => "backtest.study.report_trades_missing":
            "the backtest's report has no `n_trades`",
        /// `RunStudy` of a study `name` that is no folder under the user's `folder` (of tier `subdir`).
        NoStudy { subdir: &'static str, name: String, folder: String } => "backtest.study.no_study":
            "no {subdir} study called {name:?} on this server: a study is a FOLDER under {folder}, so copy it \
             there and run it again — nothing was run",
        /// The recipe text does not parse as TOML (`why`, its words).
        RecipeUnparsed { why: String } => "backtest.study.recipe_unparsed": "recipe TOML did not parse: {why}",
        /// A request naming a recipe `file` and carrying recipe text too.
        RecipeTwice { file: String } => "backtest.study.recipe_twice":
            "the request names the recipe file {file:?} AND carries recipe text: one run, one recipe",
        /// A recipe `file` the study's folder `dir` does not list (`recipes`, the ones it does, as a list).
        NoRecipe { study: String, file: String, dir: String, recipes: String } => "backtest.study.no_recipe":
            "study {study} has no recipe {file:?} in {dir} (its recipes: {recipes}) — nothing was run",
        /// A window bound that is no date, hour or unix seconds.
        WindowUnparsed => "backtest.study.window_unparsed":
            "--from/--to must be YYYY-MM-DD, YYYY-MM-DDTHH or unix seconds (empty: unbounded)",
        /// A window whose end is not after its start.
        WindowBackwards => "backtest.study.window_backwards": "--to must be after --from",
        /// `ReadRunArtifact` of a `file` that is neither one of the run's own `documents` nor an artifact it
        /// declares.
        NoArtifact { run: String, file: String, documents: String } => "backtest.study.no_artifact":
            "run {run} declares no artifact {file:?}: a run's own documents ({documents}) and a study run's \
             artifacts are read",
        /// A declared artifact whose name is not a valid artifact name (`why`).
        ArtifactName { file: String, why: String } => "backtest.study.artifact_name":
            "artifact name {file:?}: {why}",
        /// An artifact `path` that is a link or a folder, never read.
        NotARegularFile { path: String } => "backtest.study.not_a_regular_file":
            "{path}: not a regular file of the run (a link or a folder is never read)",
        /// An artifact `path` that could not be read (`why`, the system's words).
        ArtifactUnreadable { path: String, why: String } => "backtest.study.artifact_unreadable":
            "{path}: {why}",
        /// The study's sandboxed child took no start message (`why`).
        SandboxNoStart { why: String } => "backtest.study.sandbox_no_start":
            "the study sandbox took no start message ({why})",
        /// The study's sandboxed child sent a frame of an unknown `kind`.
        SandboxFrame { kind: u8 } => "backtest.study.sandbox_frame":
            "the study sandbox sent a frame of kind {kind}",
        /// The study's sandboxed child could not be spawned (`why`, the system's words).
        SandboxUnstarted { why: String } => "backtest.study.sandbox_unstarted":
            "the study sandbox could not be started: {why}",
        /// This program's own path, which the study's child runs, is unknown (`why`).
        ProgramUnknown { why: String } => "backtest.study.program_unknown":
            "the study sandbox could not be started: this program's path is unknown ({why})",
        /// The study's sandboxed child was spawned without its stdin, stdout and stderr.
        SandboxNoPipes => "backtest.study.sandbox_no_pipes": "the study sandbox started without its three pipes",
        /// A study child started with no artifact and handed no script: there is no study to run.
        Unnamed => "backtest.study.unnamed":
            "the study sandbox was named no study: no built file and no Rhai script",
        /// The study's sandboxed child ended without its answer (`why`).
        SandboxNoAnswer { why: String } => "backtest.study.sandbox_no_answer":
            "the study sandbox ended without an answer ({why})",
        /// A Rust study `name` in a program started with no strategy builder to build it.
        NoBuilder { name: String } => "backtest.study.no_builder":
            "study {name}: a Rust study file is built by the strategy builder before it runs, and this program \
             was started without one (run it through `vike-backend`)",
        /// The builder refused study `name` (`why`, its refusal with its id).
        Unbuilt { name: String, why: String } => "backtest.study.unbuilt":
            "study {name} could not be built: {why}",
        /// The study's sandboxed child could not load the study file (`why`, the jail's or the load's refusal with
        /// its id).
        Unloaded { why: String } => "backtest.study.unloaded": "the study file could not be loaded: {why}",
        /// The study runner, its recipe reader or its learner refused the run (`why`, their own words).
        Failed { why: String } => "backtest.study.failed": "{why}",
        /// A saved run `ReadRunArtifact` named could not be read (`why`, the runs folder's own words: not a run id,
        /// no such run, its manifest unreadable).
        RunUnread { why: String } => "backtest.study.run_unread": "{why}",
    }
}

vike_errors::error_enum! {
    /// Why a strategy file was not read or saved (`Request::ReadStrategyFile`, `Request::SaveStrategyFile`) or a
    /// file's model text was not handed in.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubStrategyFile with ids RefusalBacktesthubStrategyFileId {
        /// The save of `file` failed or was refused by the home's write guard (`why`): nothing was written.
        NotSaved { file: String, why: String } => "backtest.strategy_file.not_saved":
            "strategy file {file:?} is not saved: {why}",
        /// `file` could not be read (`why`, the system's words).
        Unreadable { file: String, why: String } => "backtest.strategy_file.unreadable":
            "strategy file {file:?}: cannot read it: {why}",
        /// `file` is a link, which is never read.
        Link { file: String } => "backtest.strategy_file.link":
            "strategy file {file:?} is a link, and a link is not read: copy the file itself into the strategies \
             folder",
        /// `file` leads out of the strategies folder through a linked folder.
        LeadsOut { file: String } => "backtest.strategy_file.leads_out":
            "strategy file {file:?} leads out of the strategies folder through a link, and is not read",
        /// A path that names no strategy file of the folder (`why`, `vike_strategy::file::scan::resolve`'s words:
        /// empty, absolute, a `..`, neither `.rs` nor `.rhai`).
        Path { why: String } => "backtest.strategy_file.path": "{why}",
        /// A Build the builder refused in words that carry no id of their own (`why`); a refusal with its id is sent
        /// under that id.
        NotBuilt { why: String } => "backtest.strategy_file.not_built": "{why}",
        /// A model key whose run the hub read no model text of.
        NoModel => "backtest.strategy_file.no_model":
            "the hub read no model for it (it reads the run's own params, so a sweep over a model key is not \
             supported)",
    }
}

vike_errors::error_enum! {
    /// Why the strategy SDKs' source was not read (`Request::ListSdks`, `Request::ReadSdkFile`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubSdk with ids RefusalBacktesthubSdkId {
        /// A daemon handed no SDK reader by its composition root.
        NoReader => "backtest.sdk.no_reader":
            "this backtest server reads no strategy SDK: it was started outside `vike-backend`, which hands it \
             the SDK reader. Run `vike-backend backtesthub --addr`.",
        /// The composition root's reader could not list the SDKs (`why`, its own words).
        SdksUnread { why: String } => "backtest.sdk.sdks_unread": "{why}",
        /// A daemon with no project above its working directory.
        NoProject => "backtest.sdk.no_project":
            "this backtest server found no project (no settings folder above its working directory), so it \
             holds no strategy SDK",
        /// An SDK `sdk` this server does not hold (`names`, the ones it does, as a list).
        NotHeld { sdk: String, names: String } => "backtest.sdk.not_held":
            "this server holds no SDK {sdk:?} (it holds {names})",
        /// A `path` of SDK `sdk` the trust-boundary walk refuses (`why`): nothing was read.
        PathRefused { sdk: String, path: String, why: String } => "backtest.sdk.path_refused":
            "{sdk} {path:?}: {why}; nothing was read",
        /// A `path` of SDK `sdk` that could not be read (`why`, the system's words).
        Unreadable { sdk: String, path: String, why: String } => "backtest.sdk.unreadable":
            "{sdk} {path:?}: {why}",
    }
}

vike_errors::error_enum! {
    /// The carrier of words with no id: a saved run's stored text from before its ids were stored, which renders back
    /// byte for byte and is never read back into an id.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubLegacy with ids RefusalBacktesthubLegacyId {
        /// The stored `words`, whole.
        Words { words: String } => "backtest.legacy.words": "{words}",
    }
}

impl RefusalBacktesthubLegacy {
    /// `words` a document stored with no id, as the [`KeptError`] they cross the wire as (protocol 10): the carrier,
    /// which renders back to `words` byte for byte. Never an id read off the words.
    #[must_use]
    pub fn carry(words: &str) -> KeptError {
        let carrier = Self::Words { words: words.to_string() };
        KeptError::from(carrier.checked_error().unwrap_or_else(|| carrier.error_code()))
    }

    /// The words a carrier ([`Self::carry`]) holds, read with no table; `None` for any other error.
    #[must_use]
    pub fn words_of(error: &KeptError) -> Option<&str> {
        let carrier = ErrorId(fnv1a64(RefusalBacktesthubLegacyId::Words.word().as_bytes()));
        match error.params() {
            [KeptParam::Text(words)] if error.id() == carrier => Some(words),
            _ => None,
        }
    }

    /// `note` as the id it crosses as: its own when it renders back to its words (decision 0319's gate), else its
    /// words carried ([`Self::carry`]).
    #[must_use]
    pub fn kept(note: &impl ErrorEnum) -> KeptError {
        note.checked_error().map_or_else(|| Self::carry(&note.to_string()), KeptError::from)
    }
}

/// Each family is answered as its frame ([`frame`]), so a site writes `Response::Refused(refusal.into())` and `?`
/// carries a family into a `HubRefusal` result.
macro_rules! frames {
    ($($family:ty),+) => {$(
        impl From<$family> for HubRefusal {
            fn from(refusal: $family) -> Self {
                frame(&refusal)
            }
        }
    )+};
}

frames!(
    RefusalBacktesthub,
    RefusalBacktesthubRun,
    RefusalBacktesthubRequest,
    RefusalBacktesthubStudy,
    RefusalBacktesthubStrategyFile,
    RefusalBacktesthubSdk
);

/// `refusal` (any `error_enum!` family) as the hubs' refusal frame: under its SHOWN id (a `carries` variant's carried
/// refusal's own, so a profile's `profile.*` reaches the client), its bare words, and the error it travels as.
#[must_use]
pub fn frame<R: ErrorEnum + Declared>(refusal: &R) -> HubRefusal {
    HubRefusal::new(refusal.declared_id().unwrap_or_default(), refusal)
        .with_error(refusal.checked_error())
}

/// What a frame said the refused call DID, by its id: the outcome its table declares, [`FailureOutcome::Refused`] for
/// an id this build does not know (another hub's, the connection loop's, a newer daemon's: it answered, and its text
/// is shown).
#[must_use]
pub fn frame_outcome(refusal: &HubRefusal) -> FailureOutcome {
    RefusalBacktesthubId::from_number(vike_hub_protocol::catalog_id::number_of(&refusal.id))
        .map_or(FailureOutcome::Refused, RefusalBacktesthubId::failure_outcome)
}

/// A refusal frame as the shared call error a client returns: `NotNow` when its id says "ask again later", else
/// `Refused`, the id kept either way (its `Display` is `error [<id>]: <text>`).
#[must_use]
pub fn call_error(refusal: HubRefusal) -> HubCallError {
    let outcome = frame_outcome(&refusal);
    let (id, text, error) = (Some(refusal.id), refusal.text, refusal.error);
    match outcome {
        FailureOutcome::NotNow => HubCallError::NotNow { id, text, error },
        _ => HubCallError::Refused { id, text, error },
    }
}

/// **A check of authored text that came back with the text at fault, in the ONE form both checks answer** (u29): a
/// Rhai check (`BacktesthubClient::check_rhai`) and a Rust Build (`BacktesthubClient::build_strategy_file`), so the
/// Studio, MCP and the CLI place a finding the same way and none reads a line number out of the words.
///
/// `text` is what a person reads, the checker's words whole (rhai's; a refused Build rendered with its id, rustc's
/// text inside): `Display` writes it, and a caller that keeps a `String` takes it (`From<CheckRefused> for String`).
/// `diagnostics` are its findings, each at its file, line and column; empty for a refusal that is no finding of the
/// text (a connection refused, an older server's answer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRefused {
    /// The whole words.
    pub text: String,
    /// Each finding at its place (`vike_utility::errors::SourceDiagnostic`).
    pub diagnostics: Vec<vike_utility::errors::SourceDiagnostic>,
}

impl std::fmt::Display for CheckRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<String> for CheckRefused {
    fn from(text: String) -> Self {
        CheckRefused { text, diagnostics: Vec::new() }
    }
}

impl From<CheckRefused> for String {
    fn from(refused: CheckRefused) -> Self {
        refused.text
    }
}

/// A refused Build's frame as the [`CheckRefused`] it is: the call error's words, as [`call_error`] gives them (what a
/// Build answered before the rows), and the frame's rows.
#[must_use]
pub fn check_refused(mut refusal: HubRefusal) -> CheckRefused {
    let diagnostics = std::mem::take(&mut refusal.diagnostics);
    CheckRefused { text: call_error(refusal).to_string(), diagnostics }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full daemon's frame is NOT NOW by its id and every other is a final no, the id kept in the error's words.
    #[test]
    fn a_frame_becomes_the_call_error_its_id_declares() {
        let full = HubRefusal::from(RefusalBacktesthub::JobsFull { limit: 64 });
        assert_eq!(full.id, "backtest.job.full");
        let error = call_error(full);
        assert!(matches!(error, HubCallError::NotNow { .. }), "{error:?}");
        assert_eq!(error.failure_outcome(), FailureOutcome::NotNow);
        assert!(
            error
                .to_string()
                .starts_with("error [backtest.job.full]: this backtesthub already holds 64 jobs")
        );
        let unknown = HubRefusal::from(RefusalBacktesthub::JobUnknown { job: "j".into(), kept: 8 });
        assert!(matches!(call_error(unknown), HubCallError::Refused { id: Some(_), .. }));
        let foreign = HubRefusal::new("hub.command.above_role", "no");
        assert_eq!(frame_outcome(&foreign), FailureOutcome::Refused);
    }

    /// A family's frame is its id and its bare words; a carrier's is the id it carries (a profile's keeps its own), and
    /// one carrying words with no id keeps the carrier's.
    #[test]
    fn a_frame_names_the_shown_id_and_keeps_the_bare_words() {
        let strategy = frame(&RefusalBacktesthubRun::Strategy { why: "no build".into() });
        assert_eq!(
            (strategy.id.as_str(), strategy.text.as_str()),
            ("backtest.run.strategy", "strategy: no build")
        );
        assert!(strategy.error.is_some(), "it travels as its error too");
        let profile = CarriedRefusal::new(Some("profile.data.window".into()), "no window".into());
        let carried = frame(&RefusalBacktesthubRun::Failed { refusal: profile });
        assert_eq!(
            (carried.id.as_str(), carried.text.as_str()),
            ("profile.data.window", "no window")
        );
        let bare = CarriedRefusal::new(None, "harness data error: no bars".into());
        assert_eq!(
            frame(&RefusalBacktesthubRun::Failed { refusal: bare }).id,
            "backtest.run.failed"
        );
    }

    /// Every refusal the plane's sites now build writes, byte for byte, the words those sites wrote before (each
    /// literal below is the old site's, copied), so the wire answers `Response::Error` exactly as it did.
    #[test]
    fn every_typed_site_writes_its_old_words() {
        let carried = |text: &str| CarriedRefusal::new(None, text.to_string());
        let why = "x".to_string();
        let pairs: Vec<(String, String)> = vec![
            (RefusalBacktesthubRun::Strategy { why: why.clone() }.to_string(), format!("strategy: {why}")),
            (
                RefusalBacktesthubRun::SandboxUnstarted.to_string(),
                format!(
                    "strategy: {}",
                    "the strategy sandbox was not started: this process was handed no build to state to its \
                     child (it was started outside `vike-backend`, which hands it in)"
                ),
            ),
            (
                RefusalBacktesthubRun::Failed { refusal: carried("harness data error: no bars") }.to_string(),
                "harness data error: no bars".to_string(),
            ),
            (
                RefusalBacktesthubRun::Unserialized { report: "data plan", why: why.clone() }.to_string(),
                format!("data plan serialize failed: {why}"),
            ),
            (
                RefusalBacktesthubRequest::GridSentToSingle.to_string(),
                "profile has a [paramscan] table — a single backtest runs ONE point and would \
     ignore the grid; run it as a parameter search (RunParamscanProfile: `vike-trader backtest` routes it there, the \
     MCP tool is `run_sweep`), or drop the [paramscan] table"
                    .to_string(),
            ),
            (
                RefusalBacktesthubRequest::NoGrid.to_string(),
                "profile has no [paramscan] table — a parameter search needs a grid, e.g. \
     `[paramscan]\nfast = [5, 10, 15]`"
                    .to_string(),
            ),
            (
                RefusalBacktesthubRequest::WalkSentElsewhere.to_string(),
                "profile has a [walkforward] table — this verb runs no walk and would \
     ignore it, answering one run over the whole range; run it as a walk-forward (RunWalkforwardProfile: \
     `vike-trader backtest` routes it there, the MCP tool is `run_walk_forward`), or drop the [walkforward] table"
                    .to_string(),
            ),
            (
                RefusalBacktesthubRequest::PermutationSentToSearch.to_string(),
                "profile has a [permutation] table — a parameter search runs no \
     permutation test and would ignore it; run it as the test (RunBacktest: `vike-trader backtest` routes it there, \
     the MCP tool is `run_backtest`), or drop the [permutation] table"
                    .to_string(),
            ),
            (
                RefusalBacktesthubRequest::ProfileUnreadable { refusal: carried("harness parse error: e") }
                    .to_string(),
                format!("profile parse/validate failed: {}", "harness parse error: e"),
            ),
            (
                RefusalBacktesthubRequest::ProfileRefused { refusal: carried("harness data error: e") }
                    .to_string(),
                format!("profile refused: {}", "harness data error: e"),
            ),
            (
                RefusalBacktesthubRequest::ResolutionFile.to_string(),
                "profile refused: `[exchange.resolution] path` names a file on this daemon's \
                    box, and a profile sent to it may not open one. List the winners under \
                    `[exchange.resolution.winners]`, or run the profile file where it lives: \
                    `vike-trader backtest run --local --profile <file>`."
                    .to_string(),
            ),
            (
                RefusalBacktesthubRequest::DataFile.to_string(),
                "profile refused: `data.file` names a file on this daemon's box, and a profile \
                    sent to it may not open one. Import the file (`csv-bars`) and read its lane \
                    with `data.source`, or run the profile where the file lives: `vike-trader \
                    backtest run --local --profile <file>`."
                    .to_string(),
            ),
            (RefusalBacktesthubRequest::Search { why: why.clone() }.to_string(), why.clone()),
            (
                RefusalBacktesthubRequest::NotASummarizedSearch.to_string(),
                "not a summarized search".to_string(),
            ),
            (
                RefusalBacktesthubRequest::LoopVerb { verb: "Quota" }.to_string(),
                format!(
                    "{} is answered by the backtesthub's connection loop, never inside another request",
                    "Quota"
                ),
            ),
            (
                RefusalBacktesthubRequest::SaveNeedsKeys { verb: "HomeFile" }.to_string(),
                format!(
                    "{}{}",
                    "HomeFile",
                    " refused: this backtesthub has no hub keys, so it \
     authenticates nothing and a saved strategy file would be open to any local process. Configure \
     its hub keys (the `hub_key` rows `vike-trader backend mint-missing` files) and save over a \
     connection that authenticated with the Control key."
                ),
            ),
            (
                RefusalBacktesthubRequest::BuildNeedsKeys { verb: "BuildStrategyFile" }.to_string(),
                format!(
                    "{}{}",
                    "BuildStrategyFile",
                    " refused: this backtesthub has no hub keys, so it \
     authenticates nothing and would hand any local process's source to the strategy builder. Configure \
     its hub keys (the `hub_key` rows `vike-trader backend mint-missing` files) and build over a \
     connection that authenticated with the Control key."
                ),
            ),
            (
                RefusalBacktesthubRequest::Panicked { verb: "Ping", text: why.clone() }.to_string(),
                format!(
                    "{} failed inside the backtesthub, which is a defect of the server, not of the \
                 request: it panicked with \"{}\" and produced no result. The connection is \
                 still open",
                    "Ping", why
                ),
            ),
            (
                RefusalBacktesthubStudy::ProfileNotABacktest { why: why.clone() }.to_string(),
                format!("profile does not describe a backtest: {why}"),
            ),
            (
                RefusalBacktesthubStudy::NotAReport { answer: "Pong".into() }.to_string(),
                format!("the backtest answered {:?}, not a report", crate::proto::Response::Pong),
            ),
            (
                RefusalBacktesthubStudy::ReportUnreadable { why: why.clone() }.to_string(),
                format!("the backtest's report does not read: {why}"),
            ),
            (
                RefusalBacktesthubStudy::ReportNumberMissing { key: "win_rate" }.to_string(),
                format!("the backtest's report has no number `{}`", "win_rate"),
            ),
            (
                RefusalBacktesthubStudy::ReportTradesMissing.to_string(),
                "the backtest's report has no `n_trades`".to_string(),
            ),
        ];
        for (typed, old) in pairs {
            assert_eq!(typed, old);
        }
    }

    /// The same for the files' and reads' sites (each literal the old site's, copied), and the legacy carrier renders
    /// its words back whole, its error too.
    #[test]
    fn every_typed_file_and_read_site_writes_its_old_words() {
        let (run, why, file) = ("r1".to_string(), "x".to_string(), "a/b.rs".to_string());
        let pairs: Vec<(String, String)> = vec![
            (
                RefusalBacktesthub::JobUnstarted { why: why.clone() }.to_string(),
                format!("the backtesthub could not start a thread for this job ({why}): nothing ran"),
            ),
            (
                RefusalBacktesthub::JobPanicked { verb: "RunBacktest", text: why.clone() }.to_string(),
                format!(
                    "{} failed inside the backtesthub, which is a defect of the server, not of the request: it \
                 panicked with \"{}\" and produced no result",
                    "RunBacktest", why
                ),
            ),
            (
                RefusalBacktesthub::UnknownRun { run: run.clone(), held: 8 }.to_string(),
                format!(
                    "the backtesthub has no summarized run {run} of yours: a run's trades, points, rows and whole \
         curve are read by the id its summary names (`run`), from the newest {} runs it holds \
         in memory or from the run it saved; a run nothing saved is gone once newer runs or a restart \
         replace it. Run it again.",
                    8
                ),
            ),
            (
                RefusalBacktesthub::NoCurve {
                    run: run.clone(),
                    why: RefusalBacktesthubCurve::ScanOrSearch,
                }
                .to_string(),
                format!(
                    "the backtesthub holds no whole equity curve of run {run}: it keeps one for a single run \
             in memory and in the run it saved ({}). Run it again.",
                    "it is a scan or a search"
                ),
            ),
            (
                RefusalBacktesthub::ScanAxesMixed { row: 3 }.to_string(),
                "row 3 of this page of the search names other parameters than its first row: a page of a \
                 search's rows names its parameters once, so it was not sent"
                    .to_string(),
            ),
            (
                RefusalBacktesthubCurve::LogOnly.to_string(),
                "it is held as its event log, and nothing here rebuilds a curve".to_string(),
            ),
            (
                RefusalBacktesthubCurve::NotRebuilt { why: why.clone() }.to_string(),
                format!("its curve was not rebuilt from its event log: {why}"),
            ),
            (
                RefusalBacktesthub::NoPoint { run: run.clone(), points: 1, index: 3 }.to_string(),
                format!("run {run} has {} point(s); there is no point {}", 1, 3),
            ),
            (
                RefusalBacktesthub::NoTradeList { run: run.clone() }.to_string(),
                format!(
                    "run {run} kept no list of its trades: its statistics count every trade, and the list is \
                 kept only when its profile writes [report] closed_trades_list = true. Run it again with that \
                 key to read its trades."
                ),
            ),
            (
                RefusalBacktesthubRun::RowNotHandedOn { why: why.clone() }.to_string(),
                format!("a summarized search's row was not handed on: {why}"),
            ),
            (
                RefusalBacktesthubRequest::NoSummary { verb: "Ping" }.to_string(),
                format!(
                    "Summarized wraps a RunBacktest or a RunWalkforwardProfile (a RunParamscanProfile is summarized \
             row by row); {} has no summary",
                    "Ping"
                ),
            ),
            (
                RefusalBacktesthubStudy::NoStudy {
                    subdir: "rust",
                    name: "s".into(),
                    folder: "/h/research/rust".into(),
                }
                .to_string(),
                format!(
                    "no {} study called {:?} on this server: a study is a FOLDER under {}, so \
             copy it there and run it again — nothing was run",
                    "rust", "s", "/h/research/rust"
                ),
            ),
            (
                RefusalBacktesthubStudy::RecipeUnparsed { why: why.clone() }.to_string(),
                format!("recipe TOML did not parse: {why}"),
            ),
            (
                RefusalBacktesthubStudy::RecipeTwice { file: file.clone() }.to_string(),
                format!(
                    "the request names the recipe file {file:?} AND carries recipe text: one run, one recipe"
                ),
            ),
            (
                RefusalBacktesthubStudy::NoRecipe {
                    study: "s".into(),
                    file: file.clone(),
                    dir: "/d".into(),
                    recipes: format!("{:?}", ["a.toml"]),
                }
                .to_string(),
                format!(
                    "study {} has no recipe {file:?} in {} (its recipes: {:?}) — nothing was run",
                    "s",
                    "/d",
                    ["a.toml"]
                ),
            ),
            (
                RefusalBacktesthubStudy::WindowUnparsed.to_string(),
                "--from/--to must be YYYY-MM-DD, YYYY-MM-DDTHH or unix seconds (empty: unbounded)".to_string(),
            ),
            (
                RefusalBacktesthubStudy::WindowBackwards.to_string(),
                "--to must be after --from".to_string(),
            ),
            (
                RefusalBacktesthubStudy::NoArtifact {
                    run: run.clone(),
                    file: file.clone(),
                    documents: "a, b".into(),
                }
                .to_string(),
                format!(
                    "run {run} declares no artifact {file:?}: a run's own documents ({}) and a study run's \
                 artifacts are read",
                    "a, b"
                ),
            ),
            (
                RefusalBacktesthubStudy::ArtifactName { file: file.clone(), why: why.clone() }.to_string(),
                format!("artifact name {file:?}: {why}"),
            ),
            (
                RefusalBacktesthubStudy::NotARegularFile { path: "/p".into() }.to_string(),
                format!(
                    "{}: not a regular file of the run (a link or a folder is never read)",
                    "/p"
                ),
            ),
            (
                RefusalBacktesthubStudy::ArtifactUnreadable { path: "/p".into(), why: why.clone() }
                    .to_string(),
                format!("{}: {why}", "/p"),
            ),
            (
                RefusalBacktesthubStudy::SandboxNoStart { why: why.clone() }.to_string(),
                format!("the study sandbox took no start message ({why})"),
            ),
            (
                RefusalBacktesthubStudy::SandboxFrame { kind: 9 }.to_string(),
                format!("the study sandbox sent a frame of kind {}", 9u8),
            ),
            (
                RefusalBacktesthubStudy::SandboxUnstarted { why: why.clone() }.to_string(),
                format!("the study sandbox could not be started: {why}"),
            ),
            (
                RefusalBacktesthubStudy::ProgramUnknown { why: why.clone() }.to_string(),
                format!(
                    "the study sandbox could not be started: this program's path is unknown ({why})"
                ),
            ),
            (
                RefusalBacktesthubStudy::SandboxNoPipes.to_string(),
                "the study sandbox started without its three pipes".to_string(),
            ),
            (
                RefusalBacktesthubStudy::Unnamed.to_string(),
                "the study sandbox was named no study: no built file and no Rhai script".to_string(),
            ),
            (
                RefusalBacktesthubStudy::SandboxNoAnswer { why: why.clone() }.to_string(),
                format!("the study sandbox ended without an answer ({why})"),
            ),
            (
                RefusalBacktesthubStudy::NoBuilder { name: "s".into() }.to_string(),
                format!(
                    "study {}: a Rust study file is built by the strategy builder before it runs, \
                     and this program was started without one (run it through `vike-backend`)",
                    "s"
                ),
            ),
            (
                RefusalBacktesthubStudy::Unbuilt { name: "s".into(), why: why.clone() }.to_string(),
                format!("study {} could not be built: {}", "s", why),
            ),
            (
                RefusalBacktesthubStudy::Unloaded { why: why.clone() }.to_string(),
                format!("the study file could not be loaded: {}", why),
            ),
            (
                RefusalBacktesthubStrategyFile::NotSaved { file: file.clone(), why: why.clone() }
                    .to_string(),
                format!("strategy file {file:?} is not saved: {why}"),
            ),
            (
                RefusalBacktesthubStrategyFile::Unreadable { file: file.clone(), why: why.clone() }
                    .to_string(),
                format!("strategy file {file:?}: cannot read it: {why}"),
            ),
            (
                RefusalBacktesthubStrategyFile::Link { file: file.clone() }.to_string(),
                format!(
                    "strategy file {file:?} is a link, and a link is not read: copy the file itself \
                 into the strategies folder"
                ),
            ),
            (
                RefusalBacktesthubStrategyFile::LeadsOut { file: file.clone() }.to_string(),
                format!(
                    "strategy file {file:?} leads out of the strategies folder through a link, and is \
                 not read"
                ),
            ),
            (
                RefusalBacktesthubStrategyFile::NoModel.to_string(),
                "the hub read no model for it (it reads the run's own params, so a \
                             sweep over a model key is not supported)"
                    .to_string(),
            ),
            (
                RefusalBacktesthubSdk::NoReader.to_string(),
                "this backtest server reads no strategy SDK: it was started outside \
     `vike-backend`, which hands it the SDK reader. Run `vike-backend backtesthub --addr`."
                    .to_string(),
            ),
            (
                RefusalBacktesthubSdk::NoProject.to_string(),
                "this backtest server found no project (no settings folder above its working directory), \
         so it holds no strategy SDK"
                    .to_string(),
            ),
            (
                RefusalBacktesthubSdk::NotHeld {
                    sdk: "sdk-9".into(),
                    names: format!("{:?}", ["sdk-6", "sdk-7"]),
                }
                .to_string(),
                format!("this server holds no SDK {:?} (it holds {:?})", "sdk-9", ["sdk-6", "sdk-7"]),
            ),
            (
                RefusalBacktesthubSdk::PathRefused {
                    sdk: "sdk-7".into(),
                    path: "crates/x".into(),
                    why: why.clone(),
                }
                .to_string(),
                format!("{} {:?}: {}; nothing was read", "sdk-7", "crates/x", why),
            ),
            (
                RefusalBacktesthubSdk::Unreadable {
                    sdk: "sdk-7".into(),
                    path: "crates/x".into(),
                    why: why.clone(),
                }
                .to_string(),
                format!("{} {:?}: {}", "sdk-7", "crates/x", why),
            ),
            // Foreign words the sites passed on whole, now each under an id (protocol 10).
            (RefusalBacktesthubSdk::SdksUnread { why: why.clone() }.to_string(), why.clone()),
            (RefusalBacktesthubStudy::Failed { why: why.clone() }.to_string(), why.clone()),
            (RefusalBacktesthubStudy::RunUnread { why: why.clone() }.to_string(), why.clone()),
            (RefusalBacktesthubStrategyFile::Path { why: why.clone() }.to_string(), why.clone()),
            (RefusalBacktesthubStrategyFile::NotBuilt { why: why.clone() }.to_string(), why.clone()),
            (
                RefusalBacktesthubRequest::NotABuild { verb: "Ping" }.to_string(),
                "Ping is no strategy-file build".to_string(),
            ),
        ];
        for (typed, old) in pairs {
            assert_eq!(typed, old);
        }
        let carried = RefusalBacktesthubLegacy::Words { words: "an old run's note".into() };
        assert_eq!(carried.to_string(), "an old run's note");
        assert!(carried.checked_error().is_some(), "the carrier travels as its id and its words");
    }

    /// A refused Build's frame keeps its rows and reads as the words it always did (u29).
    #[test]
    fn a_refused_builds_frame_is_its_words_and_its_rows() {
        use vike_utility::errors::{DiagnosticSeverity, SourceDiagnostic};
        let row = SourceDiagnostic {
            file: Some("trend/a.rs".into()),
            line: Some(3),
            column: Some(5),
            severity: DiagnosticSeverity::Error,
            message: "cannot find value `x` in this scope".into(),
            code: Some("E0425".into()),
        };
        let frame =
            HubRefusal::new("strategy.build.compile_failed", "compile failed:\nerror[E0425]")
                .with_diagnostics(vec![row.clone()]);
        let refused = check_refused(frame.clone());
        let words = vike_utility::errors::render_refusal(&frame.id, &frame.text);
        assert_eq!(refused.text, words, "the words a Build answered before the rows");
        assert_eq!(refused.diagnostics, vec![row]);
        assert_eq!(String::from(refused.clone()), refused.to_string());
    }
}
