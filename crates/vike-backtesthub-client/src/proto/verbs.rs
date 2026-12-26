//! Per-verb tables: which scope may send a verb, what it is called, and how long its reply may stay
//! silent. Every classifier here is an EXHAUSTIVE match with no `_` arm, so a new wire verb fails to
//! COMPILE until somebody says which scope may send it and what it is called; WHICH arm was chosen is
//! pinned by this module's tests. Which hub a verb belongs to is `vike_hub_protocol::plane`'s roster, and
//! `verbs_tests.rs` holds this enum to it.

use super::Request;
use vike_hub_protocol::access::CommandRoles;
use vike_hub_protocol::auth::VerbScope;
use vike_hub_protocol::conn::ReplyWait;

/// A request's variant name, for a log line or a refusal — never its PAYLOAD, which on the `Run*`
/// verbs is a client-supplied script and on every verb is remote text. The daemon logs refusals by it;
/// exhaustive for the same reason [`required_scope`] is.
///
/// ⚠ **It returns the WIRE tag**, which since the owner's ruling 20 is the Rust identifier for every verb
/// (`RunParamscanProfile` was `RunSweepProfile` before it); `crates/vike-backtesthub-client/src/client.rs`'s
/// `response_kind` follows it for [`Response`](super::Response).
pub fn request_kind(r: &Request) -> &'static str {
    match r {
        Request::Ping => "Ping",
        Request::RunBacktest(_) => "RunBacktest",
        Request::RunParamscanProfile { .. } => "RunParamscanProfile",
        Request::RunWalkforwardProfile { .. } => "RunWalkforwardProfile",
        Request::RunStudy(_) => "RunStudy",
        Request::ListStrategies => "ListStrategies",
        Request::ListStrategyFiles => "ListStrategyFiles",
        Request::ReadStrategyFile { .. } => "ReadStrategyFile",
        Request::SaveStrategyFile { .. } => "SaveStrategyFile",
        Request::BuildStrategyFile { .. } => "BuildStrategyFile",
        Request::MigrateStrategyFile { .. } => "MigrateStrategyFile",
        Request::Summarized(_) => "Summarized",
        Request::ReadTrades { .. } => "ReadTrades",
        Request::ReadCurve { .. } => "ReadCurve",
        Request::ReadParamscanRows { .. } => "ReadParamscanRows",
        Request::ListStudies => "ListStudies",
        Request::ListRuns { .. } => "ListRuns",
        Request::ReadRunArtifact { .. } => "ReadRunArtifact",
        Request::ListSdks => "ListSdks",
        Request::ReadSdkFile { .. } => "ReadSdkFile",
        Request::Fresh(_) => "Fresh",
        Request::CheckRhai { .. } => "CheckRhai",
        Request::StrategyCatalog => "StrategyCatalog",
        Request::Status => "Status",
        Request::SubmitJob(_) => "SubmitJob",
        Request::JobStatus { .. } => "JobStatus",
        Request::JobResult { .. } => "JobResult",
        Request::CancelJob { .. } => "CancelJob",
        Request::TagRun { .. } => "TagRun",
        Request::ListPrunableRuns => "ListPrunableRuns",
        Request::Quota => "Quota",
        Request::PriceRun(_) => "PriceRun",
        Request::HomeFile(_) => "HomeFile",
    }
}

/// Whether the backtesthub may answer `request` from an identical run it saved (decision 0078's amendment of
/// 2026-11-20): a profile's run verb, plain or summarized. What [`crate::BacktesthubClient::set_fresh`] wraps in
/// [`Request::Fresh`]; the backtesthub asks it too.
pub fn may_answer_from_saved(request: &Request) -> bool {
    match request {
        Request::RunBacktest(_)
        | Request::RunParamscanProfile { .. }
        | Request::RunWalkforwardProfile { .. } => true,
        Request::Summarized(inner) => matches!(
            **inner,
            Request::RunBacktest(_)
                | Request::RunParamscanProfile { .. }
                | Request::RunWalkforwardProfile { .. }
        ),
        _ => false,
    }
}

/// Whether `request` RUNS something the backtesthub runs as a JOB (decision 0078's amendment of 2026-12-10): a run
/// verb, summarized or asked fresh. What [`Request::SubmitJob`] may wrap, what the daemon runs as a job when an older
/// client sends it plainly, and what [`crate::BacktesthubClient`] submits toward a daemon that advertises
/// [`super::FEATURE_JOBS`]. **EXHAUSTIVE — no `_` arm**: a new verb is placed here or does not compile.
pub fn is_run(request: &Request) -> bool {
    match request {
        Request::RunBacktest(_)
        | Request::RunParamscanProfile { .. }
        | Request::RunWalkforwardProfile { .. }
        | Request::RunStudy(_) => true,

        Request::Summarized(inner) | Request::Fresh(inner) => is_run(inner),

        Request::Ping
        | Request::ListStrategies
        | Request::ListStrategyFiles
        | Request::ReadStrategyFile { .. }
        | Request::SaveStrategyFile { .. }
        // A Build waits on `cargo`, not on a run: a job of its own later (the cloud plan's u23). A migrate is one
        // such build a step.
        | Request::BuildStrategyFile { .. }
        | Request::MigrateStrategyFile { .. }
        | Request::ReadTrades { .. }
        | Request::ReadCurve { .. }
        | Request::ReadParamscanRows { .. }
        | Request::ListStudies
        | Request::ListRuns { .. }
        | Request::ReadRunArtifact { .. }
        | Request::ListSdks
        | Request::ReadSdkFile { .. }
        | Request::CheckRhai { .. }
        | Request::StrategyCatalog
        | Request::Status
        // A submit is no run itself: it is not submitted again.
        | Request::SubmitJob(_)
        | Request::JobStatus { .. }
        | Request::JobResult { .. }
        | Request::CancelJob { .. }
        | Request::TagRun { .. }
        | Request::ListPrunableRuns
        | Request::Quota
        // A price runs nothing: it reads the run's data plan and answers at once.
        | Request::PriceRun(_)
        // A home file operation reads or writes one file at once.
        | Request::HomeFile(_) => false,
    }
}

/// Classify one request's [`ReplyWait`]. **EXHAUSTIVE — no `_` arm, deliberately**: a new verb fails to
/// COMPILE here until somebody says who bounds its work, so it cannot silently inherit a bound that
/// clips it or none that would park its caller.
///
/// - **[`ReplyWait::Unbounded`]** — every verb that runs an engine: the three profile `Run*` verbs,
///   [`Request::RunStudy`]; and [`Request::BuildStrategyFile`], whose answer is on the far side of a `cargo build`
///   (minutes on a cold dependency tree), and [`Request::MigrateStrategyFile`], one such build a step.
/// - **[`ReplyWait::Bounded`]** — `Ping`, the roster, the strategy-file list and read, the held
///   runs' reads, the study list, the runs page and a run file's page, the SDK list and an SDK
///   file, and the three job verbs answered at once (submit, status, cancel).
/// - **[`ReplyWait::Progress`]** — [`Request::JobResult`]: its run's answer comes after progress frames, each a promise
///   of the next (`vike_hub_protocol::progress`).
pub fn reply_wait(request: &Request) -> ReplyWait {
    match request {
        Request::RunBacktest(_)
        | Request::RunParamscanProfile { .. }
        | Request::RunWalkforwardProfile { .. }
        | Request::RunStudy(_)
        | Request::BuildStrategyFile { .. }
        // A Build at every step of its walk.
        | Request::MigrateStrategyFile { .. } => ReplyWait::Unbounded,

        Request::Ping
        // The daemon's status block: its memory, answered at once.
        | Request::Status
        | Request::ListStrategies
        | Request::ListStrategyFiles
        | Request::ReadStrategyFile { .. }
        | Request::SaveStrategyFile { .. }
        // A held run's page: memory the daemon already holds (a curve page, or one read of a saved run's
        // curve file).
        | Request::ReadTrades { .. }
        | Request::ReadCurve { .. }
        | Request::ReadParamscanRows { .. }
        // The server's study folder, a page of its runs and a 64 KiB page of one run's file: a scan
        // and a read, never a run.
        | Request::ListStudies
        | Request::ListRuns { .. }
        | Request::ReadRunArtifact { .. }
        // A saved run's tags and mark (two small files), and what the retention would remove (a scan).
        | Request::TagRun { .. }
        | Request::ListPrunableRuns
        // The caller's tariff and one small file: its runs left.
        | Request::Quota
        // A home's folder listed, or one file read (capped), written or deleted.
        | Request::HomeFile(_)
        // The server's SDK list, and one SDK file (capped) or folder: a scan and a read.
        | Request::ListSdks
        | Request::ReadSdkFile { .. }
        // The Rhai authoring reads: a compile and one top-level run under the sandbox's operation ceiling,
        // and the rosters the process holds.
        | Request::CheckRhai { .. }
        | Request::StrategyCatalog
        // A job is answered at once: its id (the run goes on without the connection), its state, a cancel's state.
        | Request::SubmitJob(_)
        | Request::JobStatus { .. }
        | Request::CancelJob { .. }
        // A run's price: its data plan (the store's series facts, never a bar), whatever run it wraps.
        | Request::PriceRun(_) => ReplyWait::Bounded,

        Request::JobResult { .. } => ReplyWait::Progress,

        // The summarized run, and the run asked fresh, wait as long as the run they wrap.
        Request::Summarized(inner) | Request::Fresh(inner) => reply_wait(inner),
    }
}

/// Classify one request's required scope. **EXHAUSTIVE — no `_` arm, deliberately**: a default of
/// `Read` would leak a write, and a default of `Write` would silently break a read for read-scope
/// clients. Neither is a decision a wildcard should make.
///
/// - **[`Request::ListStrategies`] is [`VerbScope::Read`]** (the folder's paths, answered by the
///   compute daemon), and so are [`Request::ListStrategyFiles`] and [`Request::ReadStrategyFile`]:
///   they describe and read that folder, and compile and write nothing. `Ping` is `Read`, not served before the handshake: an unauthenticated liveness probe would be a free
///   oracle for "is this address a vike daemon".
/// - **⚠ EVERY `Run*` verb is [`VerbScope::Write`], for the SOURCE it can reach rather than
///   the act of running** — the classification a reader most often gets wrong, since these verbs
///   return answers and look like reads. `RunBacktest`/`RunParamscanProfile`/`RunWalkforwardProfile`
///   carry a profile whose Rhai strategy file reaches the compiler (`ProfileStrategy::build`,
///   `crates/vike-backtest/src/run/strategy_builder.rs`): remote code execution BY DESIGN (a file the
///   same client may have just saved), whose posture is the write scope. [`Request::RunStudy`] compiles nothing
///   that the client supplies (a study is a file of the server's own study folder, run in its sandboxed child: a
///   Rhai one compiled there, a Rust one built first: `vike_backtesthub`'s `studio_run::run_study_local`)
///   and is `Write` for the OTHER reason: it WRITES a run directory on the server's disk
///   (`docs/decisions/0064-a-named-run-carries-no-source.md`'s decision 6).
///
///   The cost of the `Write` rows: a `Read` client runs nothing and cannot have a run persisted (decision
///   0288: the role, never a held key, decides who may compile client-supplied Rhai). The one `Run*` verb
///   that was `Read`, the named run, is deleted (0064's status): one way to run is the profile.
pub fn required_scope(request: &Request) -> VerbScope {
    match request {
        Request::Ping
        // The daemon's status block (`vike_hub_protocol::status`): the process's own numbers, nothing about trading.
        | Request::Status
        | Request::ListStrategies
        | Request::ListStrategyFiles
        | Request::ReadStrategyFile { .. }
        // The server's study folder, by NAME (each study's tier and recipe file names, no text): it
        // describes a folder, as the strategy-file list does. Running one is `RunStudy`, Write.
        | Request::ListStudies
        // The versioned strategy SDK's source (decision 0296, verdict 3): the SDKs the server holds and
        // one of their files, read-only. Shipped source that compiles and writes nothing, as the
        // strategy-file read above is.
        | Request::ListSdks
        | Request::ReadSdkFile { .. }
        // The starter strategies and the callable indicators: the server's rosters, no client text compiled.
        | Request::StrategyCatalog
        // The caller's own tariff and its runs left: it writes nothing, and a reader may know what it may run.
        | Request::Quota => VerbScope::Read,

        // The three that compile client-supplied Rhai — see the ⚠ in this function's doc.
        Request::RunBacktest(_)
        | Request::RunParamscanProfile { .. }
        | Request::RunWalkforwardProfile { .. }
        // A study RUNS code on the backend and WRITES a run directory there;
        // `crates/vike-trader/src/cmd/research/study.rs`'s connect already negotiates under this scope.
        | Request::RunStudy(_)
        // WRITES a strategy FILE: code a later run, or a live mount at its next start, executes. So a file a live
        // mount trades is judged again past this scope (`crate::strategy_save`: trader or admin, and confirmed), and
        // the library never. The daemon also refuses it on a connection that authenticated nothing (no hub keys).
        | Request::SaveStrategyFile { .. }
        // Hands source to `cargo` on the server (through the builder this daemon alone dials), whose
        // artifact a later run loads. Refused, like the save, by a daemon with no hub keys.
        | Request::BuildStrategyFile { .. }
        // Builds each step of its walk on the server, as the Build above does; writes nothing.
        | Request::MigrateStrategyFile { .. }
        // A summarized run's trades, whole curve and a search's rows: only a client that may run one reads one
        // back.
        | Request::ReadTrades { .. }
        | Request::ReadCurve { .. }
        | Request::ReadParamscanRows { .. }
        // A saved run's list and its files: only a client that may run something reads results back,
        // as a held run's trades and curve above.
        | Request::ListRuns { .. }
        | Request::ReadRunArtifact { .. }
        // What the retention would remove: a read of the saved runs, as the list above.
        | Request::ListPrunableRuns
        // WRITES a saved run's tag sidecar and a mark that a gate and the retention read.
        | Request::TagRun { .. }
        // The user's HOME: a write is code a later run (a live mount, for a strategy file) executes, and a read
        // reaches saved runs, which only a client that may run reads back.
        | Request::HomeFile(_)
        // Compiles client-supplied Rhai and RUNS its top level, as the three above do.
        | Request::CheckRhai { .. }
        // A job's state, answer and cancel: only a client that may run something reads a run back or stops one, as
        // a saved run's files above.
        | Request::JobStatus { .. }
        | Request::JobResult { .. }
        | Request::CancelJob { .. } => VerbScope::Write,

        // The summarized run, the run asked fresh and the run submitted as a job need what the run they wrap needs, and
        // so does its price: only a client that may run it asks what it costs.
        Request::Summarized(inner)
        | Request::Fresh(inner)
        | Request::SubmitJob(inner)
        | Request::PriceRun(inner) => required_scope(inner),
    }
}

/// **This request's row of THE command table** (decision 0288's amendment of 2026-12-10,
/// `vike_hub_protocol::access`'s module doc): its ladder half is [`required_scope`], its allow-list half
/// [`backtester_may`]. The backtesthub judges every person's command by it, `vike-mcp` its tools and the Studio its
/// buttons.
///
/// What a row DOES ([`CommandRoles::writes`], what the daemon records in the activity journal) is its scope's but for
/// the `Write` scope's READS: a held or saved run's pages and list, what the retention would remove, a Rhai check, an
/// SDK move answered and never saved, and a job's state and answer. A client polls those (a job at a second), and
/// they change nothing. A new `Write` verb writes until it is named here.
pub fn command_roles(request: &Request) -> CommandRoles {
    let row = CommandRoles::of_scope(required_scope(request), backtester_may(request));
    let reads = match request {
        // A home's folder listed or one file read: `Write` scope for every operation, a save or a delete alone
        // changes the home.
        Request::HomeFile(operation) => !operation.writes(),
        request => matches!(
            request,
            Request::ReadTrades { .. }
                | Request::ReadCurve { .. }
                | Request::ReadParamscanRows { .. }
                | Request::ListRuns { .. }
                | Request::ReadRunArtifact { .. }
                | Request::ListPrunableRuns
                | Request::CheckRhai { .. }
                | Request::MigrateStrategyFile { .. }
                | Request::JobStatus { .. }
                | Request::JobResult { .. }
                // Takes its run's scope, and runs nothing: the price alone.
                | Request::PriceRun(_)
        ),
    };
    CommandRoles { writes: row.writes && !reads, ..row }
}

/// The table's `backtester` column (the research cloud's verb table, signed by the owner on 2026-12-10).
/// **EXHAUSTIVE — no `_` arm**: a new verb fails to COMPILE until it is placed, and `false` is the place a verb
/// nobody decided belongs in.
///
/// - **Open**: every verb this plane serves: the profile's runs, the study run, the strategy files (its own home
///   once the cloud plan's row 3.6 lands), a held or saved run's pages, the SDK source, the Rhai check, the
///   catalogue and the daemon's status block (`Status`: the process's own numbers, no trading fact).
/// - **Closed**: none. The Studio's three whole runs (`RunSlice`, `RunParamscan`, `RunWalkforward`), the one closed
///   row, are retired with their rows (the plan's row 5.4): a Studio runs a profile, as every other client does.
/// - **Jobs** (decision 0078's amendment of 2026-12-10): a submit is open exactly when the run it wraps is; a job's
///   status, answer and cancel are open, and the daemon answers them for the job's OWN user only (another user's job
///   is `backtest.job.unknown`).
/// - **A saved run's reads and its tag** (the cloud plan's row 4.5): the list, a run's documents, the tag and mark,
///   and what the retention would remove are open, over the daemon's runs folder, which is its user's own.
/// - **The caller's quota** (the cloud plan's row 4.6): open, its own tariff's runs left.
fn backtester_may(request: &Request) -> bool {
    match request {
        Request::Ping
        | Request::RunBacktest(_)
        | Request::RunParamscanProfile { .. }
        | Request::RunWalkforwardProfile { .. }
        | Request::RunStudy(_)
        | Request::ListStrategies
        | Request::ListStrategyFiles
        | Request::ReadStrategyFile { .. }
        | Request::SaveStrategyFile { .. }
        | Request::BuildStrategyFile { .. }
        // Moves the text it sends, its own file's (the research cloud plan's row 7.4), and writes nothing.
        | Request::MigrateStrategyFile { .. }
        | Request::ReadTrades { .. }
        | Request::ReadCurve { .. }
        | Request::ReadParamscanRows { .. }
        | Request::ListStudies
        | Request::ListRuns { .. }
        | Request::ReadRunArtifact { .. }
        | Request::ListSdks
        | Request::ReadSdkFile { .. }
        | Request::CheckRhai { .. }
        | Request::StrategyCatalog
        | Request::Status
        | Request::JobStatus { .. }
        | Request::JobResult { .. }
        | Request::CancelJob { .. }
        | Request::TagRun { .. }
        | Request::ListPrunableRuns
        // The caller's own tariff and its runs left (the cloud plan's row 4.6): the question a backtester asks most.
        | Request::Quota
        // The user's own home (the cloud plan's row 11.5).
        | Request::HomeFile(_) => true,

        // The summarized run, the run asked fresh, the run submitted as a job and a run's price (the research-cloud
        // plan's row 4.7: a backtester asks what its run costs) are open exactly when the run they wrap is.
        Request::Summarized(inner)
        | Request::Fresh(inner)
        | Request::SubmitJob(inner)
        | Request::PriceRun(inner) => backtester_may(inner),
    }
}

#[path = "verbs_tests.rs"]
#[cfg(test)]
mod verbs_tests;
