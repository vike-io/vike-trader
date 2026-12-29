//! Request dispatch: one request to its response, and the advertised features.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use vike_backtest::HarnessError;
use vike_backtest::run::profile::ProfileStrategy;
use vike_backtesthub_client::document::ParamscanRowSummaryDocument;
use vike_backtesthub_client::proto::{
    FEATURE_BUILD_STRATEGY_FILE, FEATURE_JOBS, FEATURE_LIST_STRATEGIES,
    FEATURE_MIGRATE_STRATEGY_FILE, FEATURE_PARAMSCAN_PROFILE_SUMMARY, FEATURE_QUOTA,
    FEATURE_RHAI_AUTHORING, FEATURE_RUN_CURVE, FEATURE_RUN_FILES, FEATURE_RUN_FROM_SAVED,
    FEATURE_RUN_PARAMSCAN_PROFILE, FEATURE_RUN_PRICE, FEATURE_RUN_READS, FEATURE_RUN_SUMMARY,
    FEATURE_RUN_WALKFORWARD_PROFILE, FEATURE_SDK_SOURCE, FEATURE_SEARCH_METHOD,
    FEATURE_STRATEGY_FILES, FEATURE_STRATEGY_SDK, FEATURE_STUDY, FEATURE_STUDY_FILES,
    FEATURE_WALKFORWARD_PROFILE_SUMMARY, Request, Response, WireReferenceRow, WireSpelling,
    WireStrategyCatalog,
};
use vike_backtesthub_client::refusals::{RefusalBacktesthubRequest, RefusalBacktesthubRun};
use vike_backtesthub_client::summary::ParamscanProfileSummaryWire;
use vike_data::HistoryStore;
use vike_hub_protocol::access::LOCAL_USER_ID;
use vike_hub_protocol::auth::FEATURE_AUTH;
use vike_hub_protocol::features::FEATURE_WIRE_MSGPACK;
use vike_hub_protocol::plane::BACKTEST_PLANE_SENTINEL;
use vike_hub_protocol::refusal::HubRefusal;
use vike_model::Clock;
use vike_model::params::ParamValue;
use vike_utility::errors::{Declared, DiagnosticSeverity, SourceDiagnostic};

use super::StudyDirs;
use super::saved_run::{ParamscanSave, StudioRun};
use super::verbs::{
    run_backtest, run_backtest_whole, run_paramscan_profile, run_walkforward_profile,
    run_walkforward_profile_whole,
};
use crate::run_summary::{HeldAs, WholeRecords, saved_points_of};
use crate::strategy_sandbox::RustRun;
use crate::strategy_sandbox::witness::ReadWitnesses;

/// Map one request to its response: a request whose strategy is a Rust strategy FILE (or a Rhai script, where
/// `crate::strategy_sandbox`'s `child_route` says) runs in a sandboxed child
/// ([`crate::strategy_sandbox::run_in_child`]: this process loads no strategy file), every other one here
/// ([`handle_request_here`]).
///
/// `client_gone` is the run's STOP flag: its job's cancel (`super::jobs`, set by `Request::CancelJob`; `None`: no job,
/// nothing can stop it). The profile verbs read it at their stage boundaries, and a sandboxed run reads it to KILL its
/// child. A closed connection sets nothing since decision 0078's amendment of 2026-12-10.
///
/// `minted` is the run directory the request's JOB opened at submit (`super::saved_run::MintedRun`, u18 of the cloud
/// plan): a run that saves is saved into it, under the job's id; one that saves nothing removes it.
///
/// `job` is the id and user a summarized run is held under (`crate::run_summary::HeldAs`, its job's: `None`, no job,
/// holds nothing), and its saved run keeps what the reads page (`crate::run_summary::saved_points_of`), so a read by that id
/// answers from memory or from disk alike (decision 0078's amendment of 2026-12-10 on reads).
///
/// Every backtest (book W35, the owner's word of 2026-11-16: a profile verb's run, which is every run a Studio sends too
/// since the research-cloud plan's row 5.4) answered by EITHER route leaves a run under `study.runs_root` (`super::saved_run`, as a study's run is saved) when
/// `study.save_backtest_runs` says this process saves (a serving daemon); a data plan saves nothing. After a request
/// that may save, `study.run_retention` (when set) comes back beside the answer, and the connection prunes the runs
/// root with it once the answer is WRITTEN (`super::saved_run::prune`, which reads every saved run's manifest): no
/// answer waits for it.
///
/// ⚠ **An IDENTICAL request is answered from the run it saved** (decision 0078's amendment of 2026-11-20,
/// `super::answer_from_saved`): keyed before it runs, answered at once from a saved run whose recorded reads still hold,
/// saving nothing; else run as here, its relay recording each read, and saved with its key. `Request::Fresh` runs its
/// request in any case, and keys nothing.
///
/// ⚠ **Every Rhai engine the request builds binds `study.indicators`**, the indicators of the user the connection
/// works for (`vike_rhai::UserIndicators::capture`, the cloud plan's row 3.7), on this thread and on every thread the
/// run carries it to: a strategy, a scan's points, `CheckRhai`.
pub(crate) fn handle_request<'a>(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &'a StudyDirs,
    client_gone: Option<&AtomicBool>,
    minted: Option<super::saved_run::MintedRun>,
    job: Option<HeldAs<'_>>,
) -> (Response, Option<&'a vike_runs::RunRetention>) {
    study
        .indicators
        .capture(|| handle_request_for_user(request, store, study, client_gone, minted, job))
}

/// [`handle_request`] inside its user's indicator set.
fn handle_request_for_user<'a>(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &'a StudyDirs,
    client_gone: Option<&AtomicBool>,
    minted: Option<super::saved_run::MintedRun>,
    job: Option<HeldAs<'_>>,
) -> (Response, Option<&'a vike_runs::RunRetention>) {
    let clock = vike_model::ClockLive;
    let (request, fresh) = match request {
        Request::Fresh(inner) => (*inner, true),
        request => (request, false),
    };
    // A `.rs` file is read, built and its model texts read ONCE, for its key and for its run alike.
    let rust = crate::strategy_sandbox::resolve(&request, study);
    let reusable = match rust.as_ref().map(|runs| runs.as_deref()) {
        // Only a run of ONE file is keyed: a portfolio's several are never answered from a saved run.
        Some(Ok([run])) => {
            super::answer_from_saved::reusable(&request, study, run, clock.now_ms(), fresh)
        }
        _ => None,
    };
    // A hit is held under the saved run's id for this job's user (no job: a test's, the local user); a hit from the
    // library's runs is first copied into the directory this job opened, the user's own run from then on.
    let user = job.map_or(LOCAL_USER_ID, |job| job.user);
    let mut minted = minted;
    if let Some(reusable) = reusable.as_ref()
        && let Some(answer) =
            super::answer_from_saved::answer(reusable, study, store, user, &mut minted, &clock)
    {
        // Its job is charged nothing for it (`super::answer_from_saved::answer`).
        return (answer, None);
    }
    let witness = reusable.as_ref().map(|reusable| &reusable.reads);
    let kept = |response: &Response| reusable.as_ref().and_then(|r| r.kept(response, study, job));
    // A saved run keeps the text of the strategy file it reads (`vike_runs::SOURCE_FILE`), read before the run does.
    let mut saved = study
        .save_backtest_runs
        .then(|| super::saved_run::start(&request, &clock))
        .flatten()
        .map(|start| start.with_strategy_text(&study.strategies.roots));
    // A job's run is saved into the directory its job opened (a request that saves nothing drops it: removed).
    if let Some(minted) = minted {
        saved = saved.map(|start| start.into_minted(minted));
    }
    // What a saved run's script writes is the run's own file, never this daemon's log: the run goes on inside its
    // capture (`vike_rhai::ScriptOutput`), which a `.rhai` file's engines and a `.rs` file's sandboxed child write to.
    let output = saved.as_ref().map(|start| start.script_output.clone());
    // A summarized PROFILE search (decision 0078's amendment of 2026-11-19) saves its rows as they arrive, never its
    // whole report at once (`super::saved_run::ParamscanSave`), asking the free-space floor as it writes: a search's
    // report is gigabytes, never one check's worth.
    if is_paramscan_profile_summary(&request) {
        let may_have_saved = saved.is_some();
        // The guard every write a user causes asks (`super::user_writes`): the free-space floor and the home's budget.
        let room = Box::new(|dir: &std::path::Path| {
            study.user_write_refusal(dir, 0).map(|refusal| refusal.rendered())
        }) as super::saved_run::RoomCheck<'_>;
        let mut save = ParamscanSave::new(saved, &study.runs_root, Some(room));
        let response = writing_into(output.as_ref(), || {
            answer_paramscan_summary(
                request,
                store,
                study,
                client_gone,
                &mut save,
                rust,
                witness,
                job,
            )
        });
        save.keep(kept(&response));
        let response = save.finish(response, &clock);
        return (response, study.run_retention.as_ref().filter(|_| may_have_saved));
    }
    let (response, studio_run) = writing_into(output.as_ref(), || {
        answer_leaving_run(request, store, study, client_gone, rust, witness, job)
    });
    // THE one point a single backtest's trade ledger and equity series come off its answer, saving on or off: no client
    // sees them.
    let (response, trade_ledger) = super::saved_run::take_trade_ledger(response);
    let (response, series) = super::saved_run::take_series(response);
    if let Some(start) = saved.as_mut() {
        start.kept = kept(&response);
    }
    let may_have_saved = saved.is_some();
    // The guard every write a user causes asks (`super::user_writes`), only for an answer that may be saved: refused,
    // the answer goes back unsaved.
    let no_room = may_have_saved
        .then(|| study.user_write_refusal(&study.runs_root, 0))
        .flatten()
        .map(|refusal| refusal.rendered());
    let response = match studio_run {
        // A summarized `RunBacktest` or walk is saved as the profile run it left beside its answer, which goes
        // back as it came, a single run's summary naming the saved run, which keeps its whole curve (decision 0078's
        // amendment of 2026-11-18), or a bar run's event log in its place (its amendment of 2026-11-19).
        Some(mut run) => {
            let (curve, logged) = match (&response, job) {
                (Response::RunSummary(summary), Some(job)) if may_have_saved => {
                    let held = HeldAs { run: &summary.run, ..job };
                    (crate::run_summary::held_curve(held), crate::run_summary::held_log(held))
                }
                _ => (None, None),
            };
            // A log this process ran beside its held curve records the store's day stamps of the bars the run just
            // read, and this daemon's build; bars the store cannot pin (no stamps, a provisional day) keep the curve
            // instead (`equity_log`'s module doc). A `.rs` file's run held as its log (`logged`) was pinned in its
            // child BEFORE it chose to send no curve (`crate::strategy_sandbox`'s `pinned_log`): it is never dropped.
            let pinned = match (&curve, run.equity_log.as_mut()) {
                (Some(_), Some(log)) => {
                    let build = study.build.as_deref();
                    vike_backtest::run::equity_log::stamp(&mut log.recipe, store.as_ref(), build)
                }
                _ => true,
            };
            if !pinned {
                run.equity_log = None;
            }
            // The curve the runs list shows of a summarized single run (decision 0331): its summary's, which a run held
            // as its event log carries too.
            if let (Some(start), Response::RunSummary(summary)) = (saved.as_mut(), &response) {
                let equity: Vec<f64> = summary.curve.iter().map(|&(_, equity)| equity).collect();
                start.curve = crate::backtest_cli::persist::listed_curve(&equity);
            }
            // What the reads page, kept in the run so they answer once memory lets it go.
            // shortcut: a job whose directory could not be opened at submit is held under its `job-` id while its run
            // is minted here under another, so its reads answer from memory only; re-key the held copy on save if the
            // jobs' "could not be opened at submit" line is ever logged.
            let points = job.filter(|_| may_have_saved).and_then(saved_points_of);
            let saved_run = super::saved_run::save_studio(
                run,
                curve.as_deref(),
                logged.as_deref().map(|held| &held.log),
                points.as_ref(),
                saved,
                &study.runs_root,
                &clock,
                no_room,
            );
            super::saved_run::with_saved_run(response, saved_run)
        }
        None => {
            let runs_root = &study.runs_root;
            super::saved_run::save(
                response,
                trade_ledger,
                series,
                saved,
                runs_root,
                &clock,
                no_room,
            )
        }
    };
    (response, study.run_retention.as_ref().filter(|_| may_have_saved))
}

/// `run`, inside `output`'s capture when the request leaves a saved run (`super::saved_run::start`'s script output), so
/// what its script writes is the run's and never this daemon's log; with none, as it is.
fn writing_into<R>(output: Option<&vike_rhai::ScriptOutput>, run: impl FnOnce() -> R) -> R {
    match output {
        Some(output) => output.capture(run),
        None => run(),
    }
}

/// Whether `request` is a summarized PROFILE search: `Request::Summarized` around `Request::RunParamscanProfile`.
pub(crate) fn is_paramscan_profile_summary(request: &Request) -> bool {
    matches!(request, Request::Summarized(inner) if matches!(**inner, Request::RunParamscanProfile { .. }))
}

/// **A summarized profile search's answer**, its rows handed to `save` as they arrive: in a sandboxed child for a `.rs`
/// strategy file (`crate::strategy_sandbox::run_paramscan_summary_in_child`, its rows streamed up one a frame), in this
/// process for every other one ([`paramscan_summary_here`]). `rust` is the request's `.rs` file as
/// `crate::strategy_sandbox::resolve` resolved it.
fn answer_paramscan_summary(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    client_gone: Option<&AtomicBool>,
    save: &mut ParamscanSave<'_>,
    rust: Option<Result<Vec<RustRun>, String>>,
    witness: Option<&ReadWitnesses>,
    job: Option<HeldAs<'_>>,
) -> Response {
    let response = match rust {
        None => paramscan_summary_here(request, store, study, client_gone, save, job),
        Some(Err(why)) => Response::Refused(RefusalBacktesthubRun::Strategy { why }.into()),
        Some(Ok(runs)) => crate::strategy_sandbox::run_paramscan_summary_in_child(
            &request,
            &runs,
            store,
            client_gone,
            save,
            witness,
            job,
        ),
    };
    // A search stopped past what one saved search may write answers that cap, from either route
    // (`ParamscanSave::row`).
    match save.over_cap() {
        Some(refusal) => Response::Refused(refusal.clone().into()),
        None => response,
    }
}

/// [`answer_paramscan_summary`] in THIS process: the search's rows summarized ([`paramscan_summary_parts`]), each
/// row's whole JSON written by `save`, the summaries held here under `job` for `Request::ReadParamscanRows`.
fn paramscan_summary_here(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    client_gone: Option<&AtomicBool>,
    save: &mut ParamscanSave<'_>,
    job: Option<HeldAs<'_>>,
) -> Response {
    let mut rows = Vec::new();
    let parts = paramscan_summary_parts(request, store, study, client_gone, |row, json| {
        // Past a saved search's caps the search stops here; its answer is the cap's ([`answer_paramscan_summary`]).
        save.row(Some(&json)).map_err(|refusal| std::io::Error::other(refusal.rendered()))?;
        rows.push(row);
        Ok(())
    });
    match parts {
        Ok((summary, tail)) => {
            save.tail(tail);
            crate::run_summary::hold_paramscan(summary, rows, job)
        }
        Err(answer) => *answer,
    }
}

/// **A summarized profile search run here** (in this process, or in a `.rs` file's sandboxed child,
/// `crate::strategy_sandbox::serve_child`): `request`'s ranked report (`super::verbs::paramscan_report`), its rows
/// handed to `each` best first (`crate::run_summary::summarize_paramscan`), then its header and its tail; or the answer
/// it gives instead of a search (a refusal, a data plan, the search's error), which goes back as it came.
pub(crate) fn paramscan_summary_parts(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    client_gone: Option<&AtomicBool>,
    each: impl FnMut(ParamscanRowSummaryDocument, String) -> std::io::Result<()>,
) -> Result<(ParamscanProfileSummaryWire, String), Box<Response>> {
    let not_one =
        || Box::new(Response::Refused(RefusalBacktesthubRequest::NotASummarizedSearch.into()));
    let Request::Summarized(inner) = request else { return Err(not_one()) };
    let Request::RunParamscanProfile { profile_toml, rank_by, search } = *inner else {
        return Err(not_one());
    };
    let report = super::verbs::paramscan_report(
        &profile_toml,
        &study.strategies,
        rank_by.as_deref(),
        search.as_ref(),
        store,
        client_gone,
    )?;
    crate::run_summary::summarize_paramscan(report, each)
        .map_err(|refusal| Box::new(Response::Refused(refusal.into())))
}

/// [`handle_request`]'s answer with nothing saved: the sandboxed child for a Rust strategy FILE, this
/// process for every other request. A study's one backtest (`crate::harness_sim`) asks here, because
/// it is a step of the study's run, which is saved as a whole.
pub(crate) fn answer_unsaved(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    client_gone: Option<&AtomicBool>,
) -> Response {
    let rust = crate::strategy_sandbox::resolve(&request, study);
    answer_leaving_run(request, store, study, client_gone, rust, None, None).0
}

/// [`answer_unsaved`]'s answer and, for a summarized run, the run it leaves for the saver (`super::saved_run::StudioRun`),
/// from whichever route ran it: `rust` is the request's `.rs` file as `crate::strategy_sandbox::resolve` resolved it
/// (`None`: this process runs it), its child's reads recorded with their witnesses in `witness` when given, a
/// summarized run held under `job` ([`handle_request`]'s).
fn answer_leaving_run(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    client_gone: Option<&AtomicBool>,
    rust: Option<Result<Vec<RustRun>, String>>,
    witness: Option<&ReadWitnesses>,
    job: Option<HeldAs<'_>>,
) -> (Response, Option<StudioRun>) {
    let runs = match rust {
        Some(Ok(runs)) => Some(runs),
        Some(Err(why)) => {
            return (Response::Refused(RefusalBacktesthubRun::Strategy { why }.into()), None);
        }
        None => None,
    };
    // A summarized run runs the request it wraps as that request alone would, and THIS process holds its
    // trades (`crate::run_summary`). A `.rs` file's child summarizes it there and streams what is held,
    // point by point, so its pipe carries no whole answer.
    if let Request::Summarized(inner) = request {
        if let Some(runs) = runs {
            let summarized = Request::Summarized(inner);
            return crate::strategy_sandbox::run_summarized_in_child(
                &summarized,
                &runs,
                store,
                client_gone,
                study.build.as_deref(),
                witness,
                job,
                &study.strategies.roots,
            );
        }
        let mut left = None;
        let response =
            crate::run_summary::summarized(*inner, &study.strategies.roots, job, |inner| {
                let (response, run, held) = answer_whole_here(inner, store, study, client_gone);
                left = run;
                (response, held)
            });
        return (response, left);
    }
    if let Some(runs) = runs {
        return crate::strategy_sandbox::run_in_child(&request, &runs, store, client_gone, witness);
    }
    answer_here(request, store, study, client_gone)
}

/// [`handle_request_here`]'s answer, with no run left for the saver: a plain request leaves its saved run from its
/// answer (`super::saved_run::save`), and only a SUMMARIZED run leaves one beside it ([`answer_whole_here`]). What
/// [`answer_leaving_run`] and the sandboxed child (`crate::strategy_sandbox::serve_child`) ask.
pub(crate) fn answer_here(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    client_gone: Option<&AtomicBool>,
) -> (Response, Option<StudioRun>) {
    (handle_request_here(request, store, study, client_gone), None)
}

/// [`answer_here`] for the request a `Request::Summarized` wraps, in this process or in a `.rs` file's sandboxed child
/// (`crate::strategy_sandbox::serve_child`): a `RunBacktest` answers its run's WHOLE result
/// (`super::verbs::run_backtest_whole`, decision 0078's amendment of 2026-11-18) for `crate::run_summary` to summarize,
/// where the plain verb answers the report, and a `RunWalkforwardProfile` its walk's whole typed result
/// (`super::verbs::run_walkforward_profile_whole`); every other request answers as [`answer_here`] does. Third, the full
/// records behind a run's answer, which its summary reads (`crate::run_summary::WholeRecords`).
pub(crate) fn answer_whole_here(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    client_gone: Option<&AtomicBool>,
) -> (Response, Option<StudioRun>, WholeRecords) {
    match request {
        Request::RunBacktest(profile_toml) => {
            run_backtest_whole(&profile_toml, &study.strategies, store, client_gone)
        }
        Request::RunWalkforwardProfile { profile_toml } => {
            run_walkforward_profile_whole(&profile_toml, &study.strategies, store, client_gone)
        }
        request => {
            let (response, run) = answer_here(request, store, study, client_gone);
            (response, run, WholeRecords::default())
        }
    }
}

/// Map one request to its response IN THIS PROCESS. Pure dispatch: the profile-shaped runs go straight to
/// `vike_backtest`, the study to `crate::studio_run`'s runner. A DATA
/// verb never reaches this match: it does not decode into this daemon's [`Request`], and
/// `super::connection`'s loop answers it by name. The sandboxed child calls it through [`answer_here`], with
/// its piped history as `store`.
///
/// `client_gone` is the run's stop flag (its job's cancel, `super::jobs`); the three profile-shaped runs read it
/// (`run_paramscan_profile`'s doc carries the contract), and `None` means nothing can stop it. Every other arm
/// ignores it: the Studio's runners and the study take no flag.
pub(crate) fn handle_request_here(
    request: Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    client_gone: Option<&AtomicBool>,
) -> Response {
    match request {
        Request::Ping => Response::Pong,

        // The compute-to-data run: the profile crosses the wire, the history never does.
        Request::RunBacktest(profile_toml) => {
            run_backtest(&profile_toml, &study.strategies, store, client_gone)
        }
        Request::RunParamscanProfile { profile_toml, rank_by, search } => run_paramscan_profile(
            &profile_toml,
            &study.strategies,
            rank_by.as_deref(),
            search.as_ref(),
            store,
            client_gone,
        ),
        Request::RunWalkforwardProfile { profile_toml } => {
            run_walkforward_profile(&profile_toml, &study.strategies, store, client_gone)
        }
        // The research plane's verb (ruling R1): `vike-study-runner`'s study runner, over this
        // daemon's own two directories, through `crate::studio_run`'s entry.
        // A study writes its run under the runs root: the guard every write a user causes asks first.
        Request::RunStudy(study_request) => match study.guarded(&study.runs_root, 0, || {
            crate::studio_run::run_study_local(
                &study_request,
                Arc::clone(store),
                &study.runs_root,
                study.learner_bin.as_deref(),
                study.neural_trainer_bin.as_deref(),
                &study.strategies.roots,
                &study.studies_root,
            )
        }) {
            Ok(report) => Response::StudyReport(Box::new(report)),
            Err(refusal) => Response::Refused(refusal),
        },
        // The strategy roster IS the folders: every file the scan of the user's folder and the library
        // lists, broken ones included (a run of one is refused with its reason). Store-independent,
        // and the same scan the `--list` flag of this very binary prints.
        Request::ListStrategies => {
            Response::Strategies(crate::backtest_cli::strategy_roster(&study.strategies.roots))
        }
        // The same folder with each file's states, and one file's text: what a Studio lists and
        // opens (`FEATURE_STRATEGY_FILES`).
        Request::ListStrategyFiles => Response::StrategyFiles(study.strategies.listing()),
        Request::ReadStrategyFile { file } => match study.strategies.read_text(&file) {
            Ok(text) => Response::StrategyFileText { file, text },
            Err(refusal) => Response::Refused(refusal.into()),
        },
        // The owner's ruling of 2026-11-13: the backtesthub writes the strategy files (the builder
        // only compiles). Admitted only on a Control connection (`super::connection` refuses it on a
        // daemon that authenticates nothing).
        // A file a live mount trades was judged before this arm (`super::connection`'s `live_save_refusal`).
        Request::SaveStrategyFile { file, text, .. } => {
            let mine = &study.strategies.roots.mine;
            let save = || study.strategies.save_text(&file, &text).map_err(HubRefusal::from);
            match study.guarded(mine, text.len() as u64, save) {
                Ok((sha256, file)) => Response::StrategyFileSaved { sha256, file },
                Err(refusal) => Response::Refused(refusal),
            }
        }
        // A Studio's Build (decision 0288's amendment of 2026-11-16): forwarded to the strategy builder,
        // which no person's key reaches any more. Admitted only on a Control connection, as the save is.
        // ...and the server's migrate of a text, in memory, which writes nothing; a Build that asks `migrate` moves a
        // text whose pin this server no longer builds the same way (decision 0296's amendment of 2026-12-10). Each is
        // admitted only on a Control connection, as the save is. A Build's artifact lands in the shared builds folder,
        // outside every home: the floor alone judges it.
        request @ (Request::BuildStrategyFile { .. } | Request::MigrateStrategyFile { .. }) => {
            let builds = crate::studio_run::strategy_files_dir();
            match study.guarded(&builds, 0, || {
                crate::strategy_migrate::answer(request, study.project_root.as_deref())
            }) {
                Ok(response) => response,
                Err(refusal) => Response::Refused(refusal),
            }
        }

        // The ONE file service of the connection's user's home (the cloud plan's row 11.5): its guards are
        // `crate::home_files`'s; a write's live-save verdict and a key-less daemon's refusal came before this arm
        // (`super::connection`).
        Request::HomeFile(operation) => crate::home_files::answer(study, operation),

        // A summarized PROFILE search answered here saves nothing (`handle_request` saves a served one's rows), and
        // no job holds it.
        request if is_paramscan_profile_summary(&request) => {
            let mut nothing_saved = ParamscanSave::new(None, &study.runs_root, None);
            paramscan_summary_here(request, store, study, client_gone, &mut nothing_saved, None)
        }
        // The SUMMARIZED runs (decision 0078's amendments of 2026-11-16 and 2026-11-18), `crate::run_summary`:
        // the wrapped run answered in this process, then summarized. No job asked, so nothing is held for reads.
        Request::Summarized(inner) => {
            crate::run_summary::summarized(*inner, &study.strategies.roots, None, |inner| {
                let (response, _, held) = answer_whole_here(inner, store, study, client_gone);
                (response, held)
            })
        }

        // The server's studies and saved runs, as the Studio's Research pane reads them (the owner's
        // ruling of 2026-11-19: studies run only on the server). `crate::study_files` checks every name
        // a client sends against this server's own listings.
        Request::ListStudies => {
            Response::Studies(crate::study_files::study_listing(&study.studies_root))
        }
        // A saved run's tags and mark, and what the retention would remove (the cloud plan's row 4.5: `vike-trader backtest
        // tag` and `prune --dry-run` through the server). The stamp is unix seconds, the daemon's clock.
        // A tag and a note are bytes written into the user's home: the guard every write a user causes asks first
        // (`super::user_writes`), or a loop of notes grew a run's sidecar past the floor and the home's budget.
        Request::TagRun { run_id, add, note, mark } => {
            use vike_model::Clock as _;
            let now = vike_model::ClockLive.now_ms() / 1_000;
            let adding = add.iter().chain(&note).chain(&mark).map(|text| text.len() as u64).sum();
            let tagged = study.guarded(&study.runs_root, adding, || {
                crate::study_files::tag_run(
                    &study.runs_root,
                    &run_id,
                    &add,
                    note.as_deref(),
                    mark.as_deref(),
                    now,
                )
                .map_err(HubRefusal::from)
            });
            tagged.map_or_else(Response::Refused, Response::RunTagged)
        }
        Request::ListPrunableRuns => {
            crate::study_files::prunable_runs(&study.runs_root, study.run_retention.as_ref())
                .map_or_else(|refusal| Response::Refused(refusal.into()), Response::PrunableRuns)
        }
        Request::ReadRunArtifact { run_id, file, offset, length } => {
            match crate::study_files::run_artifact(&study.runs_root, &run_id, &file, offset, length)
            {
                Ok(artifact) => Response::RunArtifact(artifact),
                Err(refusal) => Response::Refused(refusal.into()),
            }
        }

        // The versioned strategy SDK's source, read-only (decision 0296, verdict 3): the SDKs under this
        // daemon's project, and one file or folder of one, every path checked by `crate::sdk_source`.
        Request::ListSdks => match crate::sdk_source::listing(study.project_root.as_deref()) {
            Ok(listing) => Response::Sdks(listing),
            Err(refusal) => Response::Refused(refusal.into()),
        },
        Request::ReadSdkFile { sdk, path } => {
            match crate::sdk_source::read(study.project_root.as_deref(), &sdk, &path) {
                Ok(file) => Response::SdkFile(file),
                Err(refusal) => Response::Refused(refusal.into()),
            }
        }
        // A run asked fresh, answered here, is its run: nothing here answers from a saved run (`handle_request` does).
        Request::Fresh(inner) => handle_request_here(*inner, store, study, client_gone),
        // A run's estimate in CPU units, before it runs (the cloud plan's row 4.7, decision 0330): nothing runs.
        Request::PriceRun(run) => super::estimate::answer(&run, study, store),

        // The Rhai authoring reads MCP's strategy tools ask (2026-11-25: the server that runs a strategy says whether
        // it compiles, what it declares and what it may call). The check runs the script's top level once, as a mount
        // does, under the sandbox's limits, and with a `file` the run's own checks of that file; a refusal is the ANSWER,
        // never `Error`. A hub answers it in a sandboxed child (`crate::strategy_sandbox`'s `child_route`), whose
        // dispatch reaches this arm.
        Request::CheckRhai { script, file } => check_rhai(script, file.as_deref()),
        Request::StrategyCatalog => {
            Response::StrategyCatalog(strategy_catalog(&study.strategies.roots, &study.indicators))
        }
        Request::Status => Response::Status(Box::new(status_block())),
        // The job verbs are the connection's (`super::jobs`): one wrapped in another request (`Fresh`, `Summarized`) or
        // sent down to a sandboxed child is no run, and nothing here holds a job. So are a run's result reads, which are
        // its user's (`crate::run_summary`'s `read`, answered by `super::connection` for the connection's user), and the
        // runs list, whose unfinished rows ask the jobs their state (`super::connection`'s `answer_admitted`).
        request @ (Request::SubmitJob(_)
        | Request::JobStatus { .. }
        | Request::JobResult { .. }
        | Request::CancelJob { .. }
        | Request::ReadTrades { .. }
        | Request::ReadParamscanRows { .. }
        | Request::ReadCurve { .. }
        | Request::ListRuns { .. }
        | Request::Quota) => {
            let verb = vike_backtesthub_client::proto::request_kind(&request);
            Response::Refused(RefusalBacktesthubRequest::LoopVerb { verb }.into())
        }
    }
}

/// The backtesthub's `Status` answer (`vike_hub_protocol::status`): the build its composition root handed in
/// (`crate::strategy_sandbox::use_build`; empty when none was), how long it has counted, its ERROR and WARN line
/// totals. It states no number of its own.
fn status_block() -> vike_hub_protocol::status::DaemonStatus {
    use vike_log::line_counts::{process_counting_since, process_line_counts};
    let lines = process_line_counts().map(|counts| {
        let t = counts.totals();
        vike_hub_protocol::status::LogLineTotals {
            errors: t.errors,
            warnings: t.warnings,
            latest_error_ms: t.latest_error_ms,
        }
    });
    vike_hub_protocol::status::DaemonStatus::read_now(
        "backtesthub",
        crate::strategy_sandbox::this_build().unwrap_or_default(),
        true,
        process_counting_since(),
        lines,
        Vec::new(),
    )
}

/// **`Request::CheckRhai`'s answer**: `script` compiled and its top level run once, as a mount does
/// (`vike_rhai::discover_params`), then, with `file`, judged as that FILE by the run's own checks
/// (`ProfileStrategy::accept_text`, the one function a run's read of the file calls), each knob handed at its default as
/// a profile's `[strategy.params]` would hand it. A refusal is the ANSWER, never `Error`: its words and its row (u29), the
/// row's `code` the run's refusal id. A run's checks place nothing in the text, so their row has no line. A script that
/// compiled keeps its `params` beside the file's refusal (a page's settings form needs no second check); one that did
/// not compile has none.
fn check_rhai(script: String, file: Option<&str>) -> Response {
    let refused = |params: Vec<(String, f64)>, error: String, row: SourceDiagnostic| {
        Response::RhaiChecked { params, error: Some(error), diagnostics: vec![row] }
    };
    let params = match vike_rhai::discover_params(&script) {
        Ok(params) => params,
        Err(e) => return refused(Vec::new(), e.to_string(), e.diagnostic()),
    };
    if let Some(file) = file {
        // A knob is an f64. A whole one is handed as an integer, so it passes a `type = "integer"` key as it passes
        // a `"number"` one; a fractional one is a float, which only `"number"` takes.
        let value = |v: f64| {
            if v.fract() == 0.0 && v.abs() < 9.0e15 {
                ParamValue::Int(v as i64)
            } else {
                ParamValue::Float(v)
            }
        };
        let knobs = params.iter().map(|(name, v)| (name.clone(), value(*v))).collect();
        if let Err(e) = ProfileStrategy::new(file, knobs).accept_text(script) {
            let refusal = match &e {
                HarnessError::Validation(refusal) => refusal.carried(),
                other => other.to_string().into(),
            };
            let row = SourceDiagnostic {
                file: Some(file.to_string()),
                line: None,
                column: None,
                severity: DiagnosticSeverity::Error,
                message: refusal.text().to_string(),
                code: refusal.declared_id().map(str::to_string),
            };
            return refused(params, refusal.rendered(), row);
        }
    }
    Response::RhaiChecked { params, error: None, diagnostics: Vec::new() }
}

/// What a Rhai strategy may start from and call in THIS process, everything in full: the starters of its strategy
/// library (its files marked `starter = true`, `vike_strategy::file::scan::starters`, read at every ask, so a fixed
/// starter file is served with no restart; none with no library), the host-bound indicators, the registry ones it
/// holds back and why, `user`'s own indicators, the set of the user the connection works for
/// (`StudyDirs::indicators`), and the language reference this build's host is held to, both languages' rows
/// (`vike_rhai::reference::rows`).
fn strategy_catalog(
    roots: &vike_strategy::file::scan::StrategyRoots,
    user: &vike_rhai::UserIndicators,
) -> WireStrategyCatalog {
    use vike_rhai::indicator_rows::{bound_metas, detail_row, held_back};
    WireStrategyCatalog {
        templates: roots
            .library
            .as_deref()
            .map(vike_strategy::file::scan::starters)
            .unwrap_or_default(),
        indicators: bound_metas().into_iter().map(detail_row).collect(),
        held_back: held_back(),
        user_indicators: user.detail_rows(),
        reference: vike_rhai::reference::rows()
            .map(|row| {
                // Both spellings through one conversion.
                let [rhai, rust] = [row.rhai, row.rust].map(|spelling| {
                    spelling.map(|s| WireSpelling {
                        call: s.call.to_string(),
                        returns: s.returns.to_string(),
                        note: s.note.to_string(),
                    })
                });
                let (name, kind) = (row.name.to_string(), row.kind.word().to_string());
                WireReferenceRow { name, kind, rhai, rust }
            })
            .collect(),
        proto_version: vike_backtesthub_client::proto::PROTO_VERSION,
    }
}

/// The verbs THIS daemon answers, advertised in the handshake's `Welcome` — the compute
/// half of the split, and the exact complement of `vike_datahub::server`'s `served_features`.
///
/// Every daemon advertises `FEATURE_STUDY`: the runner is called directly, so there is no mount to be absent (it WAS
/// a runtime fact while the runners were injected, and a daemon built without them advertised none). ⚠ No daemon
/// advertises the Studio verbs' strings since the research-cloud plan's row 5.4 retired the verbs
/// (`vike_backtesthub_client::proto`'s `features` module names them).
///
/// ⚠ The strings are the ones the data daemon used to advertise, unchanged — `backtest`,
/// `list_strategies`, `run_sweep_profile`, `run_walkforward_profile`. A client's feature check is therefore the SAME
/// string against a different
/// address, which is what makes ruling 7 a change of address for a client rather than a change of
/// protocol.
///
/// ⚠ **`run_sweep_profile` kept the OLD spelling on purpose, and this sentence is not a guard** — the `sweep` ->
/// `paramscan` rename pass rewrote this very paragraph to `run_paramscan_profile`/`run_paramscan` while the code
/// below still pushed `"run_paramscan_profile"`/`"run_sweep"`, so the doc that asserted "unchanged" was the one that
/// changed, and it named two strings that appear on no wire. A capability string is a NEGOTIATED
/// TOKEN, not an identifier: an older client compares it literally, so renaming it would refuse
/// every peer that shipped before the rename. The authority is the code below, never this list;
/// if the two disagree, the code is right. `crates/vike-datahub/src/server/features.rs`'s `served_features`
/// carries the same frozen spellings in its own removal note.
pub(crate) fn served_features(requires_auth: bool) -> Vec<String> {
    let mut features = vec![
        // ⚠ The PLANE SENTINEL, pushed through the shared constant rather than spelled here: a
        // client (`vike_backtesthub_client::BacktesthubClient::connect_authed_on`) REFUSES to sign a key
        // toward a server whose `Welcome` it cannot place on a plane, so a literal that drifted
        // from the client's copy would refuse every keyed Studio Run. The value is the frozen
        // token it always was — `"backtest"`. `crates/vike-backtesthub/tests/backtest_plane.rs`'s
        // `a_keyed_backtesthub_is_the_plane_a_backtest_key_may_sign_toward` holds this daemon's
        // real `Welcome` to that classification.
        BACKTEST_PLANE_SENTINEL.to_string(),
        FEATURE_LIST_STRATEGIES.to_string(),
        FEATURE_RUN_PARAMSCAN_PROFILE.to_string(),
        FEATURE_RUN_WALKFORWARD_PROFILE.to_string(),
        // ⚠ A CAPABILITY, not a verb name, and the first entry here that is not one. It says
        // `RunParamscanProfile` can carry a search METHOD (and can rank by the composite objective) —
        // a question a client cannot ask any other way, because a daemon predating the field
        // decodes the frame, drops it and answers a normal report. UNCONDITIONAL, like
        // `FEATURE_COVERAGE` and unlike `FEATURE_BACKFILL`: this whole module is a DEFAULT build of
        // this crate (the 2026-09-27 feature collapse retired the `hist-replay` feature that used to
        // gate it), so a build that has the crate has the arm.
        // `vike_backtesthub_client::proto`'s `FEATURE_SEARCH_METHOD` carries the three legs.
        FEATURE_SEARCH_METHOD.to_string(),
    ];
    // ⚠ A CAPABILITY: a Build can name the SDK to build against, which a daemon predating the field would drop and
    // build the file's own SDK (`FEATURE_STRATEGY_SDK`).
    features.push(FEATURE_STRATEGY_SDK.to_string());
    // ⚠ A CAPABILITY too: the research plane's `RunStudy`, which belongs to a different plane in
    // the CLI's vocabulary (ruling R1 of
    // `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md`) and negotiates its own
    // string, so that string means "this daemon runs a study" and nothing broader.
    features.push(FEATURE_STUDY.to_string());
    // A BUILD fact: both strategy-file verbs read the folder every build has.
    features.push(FEATURE_STRATEGY_FILES.to_string());
    // A BUILD fact too: a daemon that reaches no builder answers the Build with a refusal in words.
    features.push(FEATURE_BUILD_STRATEGY_FILE.to_string());
    // A BUILD fact too: a daemon handed no SDK reader or no builder answers the migrate with a refusal in words.
    features.push(FEATURE_MIGRATE_STRATEGY_FILE.to_string());
    // A BUILD fact: every daemon summarizes a run and holds its trades (`crate::run_summary`).
    features.push(FEATURE_RUN_SUMMARY.to_string());
    // A BUILD fact too: every daemon holds a summarized single run's whole curve, pages it, and summarizes a
    // `RunBacktest` (decision 0078's amendment of 2026-11-18).
    features.push(FEATURE_RUN_CURVE.to_string());
    // A BUILD fact too: every daemon summarizes a profile search, holds its rows and saves it as its rows arrive
    // (decision 0078's amendment of 2026-11-19).
    features.push(FEATURE_PARAMSCAN_PROFILE_SUMMARY.to_string());
    // A BUILD fact too: every daemon summarizes a profile walk-forward into the Studio walk's own summary.
    features.push(FEATURE_WALKFORWARD_PROFILE_SUMMARY.to_string());
    // BUILD facts: every daemon lists its study folder and runs a study of either tier by name and
    // recipe file, and pages its saved runs and their files (`crate::study_files`).
    features.push(FEATURE_STUDY_FILES.to_string());
    features.push(FEATURE_RUN_FILES.to_string());
    // A BUILD fact: every daemon serves its saved runs as a reader needs them, a `whole` page, a run's own documents,
    // its tags and marks and what its retention would remove (`crate::study_files`, the cloud plan's row 4.5).
    features.push(FEATURE_RUN_READS.to_string());
    // A BUILD fact: every daemon serves its user's home through the one file service (`crate::home_files`).
    features.push(vike_backtesthub_client::proto::FEATURE_HOME_FILES.to_string());
    // A BUILD fact: every daemon answers the SDK source verbs, a daemon handed no SDK reader with a
    // refusal in words (`crate::sdk_source`).
    features.push(FEATURE_SDK_SOURCE.to_string());
    // A BUILD fact: every daemon links the Rhai host the two authoring reads answer from.
    features.push(FEATURE_RHAI_AUTHORING.to_string());
    // A BUILD fact: every daemon answers an identical run from the run it saved, and reads `Fresh` (decision 0078's
    // amendment of 2026-11-20); a daemon that saves nothing answers none so, which a client cannot tell from a miss.
    features.push(FEATURE_RUN_FROM_SAVED.to_string());
    // A BUILD fact: every daemon answers its own status block (`Request::Status`).
    features.push(vike_hub_protocol::features::FEATURE_DAEMON_STATUS.to_string());
    // BUILD facts (2026-12-10): every daemon answers a declared refusal as the hubs' refusal frame to a client that reads
    // it (`super::connection`'s loop), and runs every run as a job (`super::jobs`, decision 0078's amendment of that
    // day).
    features.push(vike_hub_protocol::features::FEATURE_REFUSAL_FRAME.to_string());
    features.push(FEATURE_JOBS.to_string());
    // A BUILD fact: every daemon answers who the connection is and its tariff's units left (`super::quota`, the cloud
    // plan's row 4.6); a connection with no tariff is answered that it has none.
    features.push(FEATURE_QUOTA.to_string());
    // A BUILD fact: every daemon estimates a run in CPU units before it runs (`Request::PriceRun`, the cloud plan's row
    // 4.7, `super::estimate`).
    features.push(FEATURE_RUN_PRICE.to_string());
    // A BUILD fact: every daemon reads a msgpack request and answers it in msgpack (`connection.rs`'s loop,
    // `vike_backtesthub_client::msgpack_body::write_reply`); a JSON request is answered JSON.
    features.push(FEATURE_WIRE_MSGPACK.to_string());
    if requires_auth {
        features.push(FEATURE_AUTH.to_string());
    }
    features
}

#[path = "dispatch_tests.rs"]
#[cfg(test)]
mod dispatch_tests;
