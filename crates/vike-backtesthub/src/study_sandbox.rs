//! **A research study runs in a SANDBOXED child, never in this process**, either tier (owner's rule, 2026-11-15:
//! a study is a FILE, built, loaded and sandboxed exactly like a strategy file; a Rhai study joined it on
//! 2026-12-10, decision 0284's amendment of that day). This process loads no study, links no loader and runs
//! no study script, as it loads no strategy file (`crate::strategy_sandbox`).
//!
//! - **The route.** [`runner`] is the `vike_study_runner::study_dispatch::StudyFileRunner` this crate's two hosts
//!   (`crate::studio_run::run_study_local`, the daemon's `RunStudy`, and `crate::study_cli`) hand the study
//!   dispatch. A Rust study (`<project>/users/local/research/studies/rust/<name>/`) is read, built by the strategy
//!   builder (the builder the composition root set, [`use_builder`]) and run by [`run_in_child`]; a Rhai study
//!   (`.../studies/rhai/<name>/`) is READ here (`RhaiStudy::source`) and its script handed to the child, which
//!   compiles and runs it under the study tier's Rhai limits ([`run_rhai_in_child`]): its strings, arrays and
//!   values are the child's memory, never this shared process's.
//! - **The child** is `vike-backend strategy-sandbox study <builds-dir> <artifact>` for a built study, or
//!   `vike-backend strategy-sandbox study` for a Rhai one (`crates/vike-strategy-sandbox`, the one crate that
//!   links the loader), `<artifact>` the path the builder answered (`sdk-N/<folder>/<sha256>.so`, decision 0296).
//!   It jails itself (to that one artifact, or to none), and answers with [`serve_child`]: it runs the study
//!   and relays every request the study makes up to this process UNREAD. A JOB's study child is a backtest child's in the rest
//!   (`crate::strategy_sandbox::relay`'s module doc, "The child of a JOB"): its run's memory cap on its command line,
//!   killed when its job is stopped (a cancel, the deadline), and what it cost charged to its job; the requests it
//!   makes run for the same job, so its backtest's own child is capped and charged too.
//! - **This process** answers those requests from the study's context as `run_study_with` built it
//!   (`vike_user_research::file::host::Parent`: the store, the trainer and the study's ONE backtest), each on a
//!   thread of its own, and turns the finished answer back into the study's outcome, which `run_study_with`
//!   persists exactly as it always has. The backtest runs HERE, through `crate::harness_sim::HarnessSim`, so a
//!   strategy FILE its profile names takes the same builder, loader and sandbox as every backtest (the jailed
//!   study process can start no process); the store the study handed it is read back from the study file over
//!   the same channel (`SERVE` down, `SERVED` up).
//! - **What the child writes on its reason pipe is the run's script output** when the run keeps one
//!   (`vike_rhai::ScriptOutput`, `run_study_with`'s): a Rhai study's `print` and `debug`, written there once it
//!   ends, and a study file's own stdout and stderr, as a `.rs` backtest's are.
//!
//! # One study is one JOB, and its training processes are the job's children
//!
//! A study's fits are answered here, so each LightGBM or network-trainer run they start is a child of THIS
//! process; it is the study's job's all the same (`vike_ml_training::train::job::TrainerJob`, set on every
//! thread that answers the study): when the job ends (the study finished, failed, broke the channel or was
//! refused below, its child dying), every trainer still running is killed, and none starts for it again, so
//! no fit outlives its study and the study's end waits for none. The job's other limit is its SLOTS
//! ([`study_slots`], the per-run thread budget a sweep has): the requests the study has in flight at once, so
//! the fits it trains at once, each one single-threaded LightGBM process (`GbdtParams`' `thread_count = 1`).
//!
//! # What one study may ask of this process (typed refusals, [`RefusalStudyChannel`])
//!
//! - **Its slots.** The child's side holds the study's OWN requests to them ([`Slots`]: a study's rayon pool
//!   waits there, in the child's memory); a request the child makes while answering this side's read of a store
//!   rides that read and is not held (holding it could deadlock a backtest that waits on the read). So this side
//!   admits at most `slots` plus its own reads in flight; more is a study that writes the channel itself, its
//!   run stopped with `TooManyCalls`.
//! - **One message** this side reads (a request, a store read's answer, the finished answer) of at most
//!   [`MAX_STUDY_MESSAGE`]: past it the run is stopped with `MessageTooLarge`, before more of it is held. What
//!   the child reads from this side is this side's own, up to [`MAX_MESSAGE`].
//!
//! # The channel
//!
//! The child's stdin and stdout, in FRAMES: a `u32` length, a kind, a `u64` request number, a "last"
//! flag, then the bytes; a message longer than [`CHUNK`] goes as several frames, all of one message
//! written under one lock so two messages never interleave. In order: ONE `OPEN` down (the run's slots, and a
//! Rhai study's script), ONE `START` down (the start message), then, interleaved in whatever order they finish:
//! `CALL`s up, each answered by an `ANSWER` down with the same number, and `SERVE`s down (a read of the store the
//! study handed its backtest), each answered by a `SERVED` up; and ONE `DONE` up (the finished answer). Both
//! sides ask and answer through one [`Link`]. What a message MEANS is `vike_user_research::file`'s.

use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, mpsc};
use std::thread;

use vike_backtesthub_client::refusals::RefusalBacktesthubStudy;
use vike_ml_training::train::job::TrainerJob;
use vike_study_runner::listing::StudyTier;
use vike_study_runner::rhai_study::RhaiStudy;
use vike_study_runner::study_dispatch::StudyFileRunner;
use vike_user_research::file::{guest, host};
use vike_user_research::{StudyContext, StudyError, StudyOutcome};
use vike_utility::errors::CarriedRefusal;
use vike_utility::mutex::lock;

use crate::backtesthub_server::jobs;
use crate::strategy_sandbox::{BuiltFile, relay};

vike_errors::error_enum! {
    /// What this process refuses of a study's side of the channel (the module doc's "What one study may ask of
    /// this process"): each STOPS the study's run, its child and every trainer of its job killed, and is the
    /// run's error.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalStudyChannel with ids RefusalStudyChannelId {
        /// One message the study's side sent (a request, a store read's answer or its finished answer) was over
        /// the most this process holds of one (`MAX_STUDY_MESSAGE`).
        MessageTooLarge { cap_mib: usize } => "study.channel.message_too_large":
            "the study sent its host one message over {cap_mib} MiB, the most one study may hand it at once, \
             so its run was stopped: fit or score fewer rows in one call",
        /// More requests in flight than the run's slots and this side's own reads, which the study's side of the
        /// channel never sends.
        TooManyCalls { slots: usize } => "study.channel.too_many_calls":
            "the study had more requests in flight than its {slots} slot(s) (`preferences.sweep_threads`), so \
             its run was stopped: the study's side of the channel holds its requests to them, so only a study \
             that writes the channel itself gets here",
    }
}

/// The loaded study file's run, as `vike_strategy_sandbox::StudyServe` hands it over: the start message
/// and the host's answer slot in, the finished answer out.
pub type StudyFileRun =
    Box<dyn Fn(&[u8], &(dyn Fn(&[u8]) -> Vec<u8> + Sync)) -> Vec<u8> + Send + Sync>;

/// How this process asks the strategy builder for a study's artifact: the study's name and its folder's
/// `.rs` files `(file name, text)` in, what it built out (its artifact's path under the builds directory,
/// `sdk-N/<folder>/<sha256>.so`, the builder's answer, decision 0296, and the build's chargeable CPU, which the study's
/// job adds to its own), or the refusal with its id, rendered once in the study's error. Blocking for as long as the
/// build takes.
pub type StudyBuilder =
    Box<dyn Fn(&str, &[(String, String)]) -> Result<BuiltFile, CarriedRefusal> + Send + Sync>;

/// The builder this process asks. Set once by the composition root (`crates/vike-backend/src/main.rs`): the
/// builder's client is a crate this one cannot name.
static STUDY_BUILDER: OnceLock<StudyBuilder> = OnceLock::new();

/// Ask `build` for every study this process runs (the first call wins).
pub fn use_builder(build: StudyBuilder) {
    let _ = STUDY_BUILDER.set(build);
}

/// The study dispatch's runner for a study FILE of either tier, run in a sandboxed child of this program (the
/// module doc): a Rust one read and built by the builder first, a Rhai one read and handed over as its script.
pub fn runner() -> StudyFileRunner {
    Arc::new(
        |tier: StudyTier,
         dir: &Path,
         ctx: &StudyContext,
         params: &toml::Value|
         -> Result<StudyOutcome, StudyError> {
            if tier == StudyTier::Rhai {
                let (name, source) = RhaiStudy::source(dir)?;
                return run_rhai_in_child(&program()?, &name, &source, ctx, params);
            }
            let (name, files) = read_study(dir)?;
            let build = STUDY_BUILDER.get().ok_or_else(|| {
                StudyError::Study(
                    RefusalBacktesthubStudy::NoBuilder { name: name.clone() }.to_string(),
                )
            })?;
            let built = build(&name, &files).map_err(|e| {
                let refusal =
                    RefusalBacktesthubStudy::Unbuilt { name: name.clone(), why: e.rendered() };
                StudyError::Study(refusal.to_string())
            })?;
            if let Some(job) = jobs::running() {
                job.built(built.cpu_ms);
            }
            run_in_child(
                &program()?,
                &crate::studio_run::strategy_files_dir(),
                &built.artifact,
                ctx,
                params,
            )
        },
    )
}

/// The program a study's child runs (`crate::strategy_sandbox::program`).
fn program() -> Result<PathBuf, StudyError> {
    crate::strategy_sandbox::program().map_err(|e| {
        StudyError::Study(
            RefusalBacktesthubStudy::ProgramUnknown { why: e.to_string() }.to_string(),
        )
    })
}

/// This server's study folder, both tiers: `<project>/users/local/research/studies`, the project the
/// boot declared, or found from the working directory in a process that runs no boot, exactly as the
/// strategy builds are (`crate::studio_run::strategy_files_dir`, whose doc carries the rule);
/// `users/local/…` relative when no project is found. Every study the server lists or runs is under it.
pub fn studies_root() -> PathBuf {
    use vike_paths::state_path::{LOCAL_USER_ID, RESEARCH_SUBDIR, STUDIES_SUBDIR, user_home};
    let found = match crate::studio_run::booted_home_dir() {
        Some(booted) => booted.map(|d| d.join(RESEARCH_SUBDIR).join(STUDIES_SUBDIR)),
        None => std::env::current_dir()
            .ok()
            .as_deref()
            .and_then(vike_paths::state_path::user_studies_dir),
    };
    found.unwrap_or_else(|| {
        // `user_home` refuses only an id that is not a plain name; `LOCAL_USER_ID` is one.
        user_home(Path::new(""), LOCAL_USER_ID)
            .unwrap_or_default()
            .join(RESEARCH_SUBDIR)
            .join(STUDIES_SUBDIR)
    })
}

/// The folder a Rust study called `name` lives in: `<studies_root>/rust/<name>` ([`studies_root`]).
pub fn study_dir(name: &str) -> PathBuf {
    studies_root().join(vike_paths::state_path::RUST_SUBDIR).join(name)
}

/// A study folder's name and its `.rs` files `(file name, text)`, sorted by name: the study the builder
/// builds. The name is checked first (it arrives on the wire, and names a folder).
fn read_study(dir: &Path) -> Result<(String, Vec<(String, String)>), StudyError> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !vike_paths::state_path::is_rust_study_name(&name) {
        return Err(StudyError::Study(format!(
            "no study called {name:?}: a study's name is its folder's, [a-z][a-z0-9_]*"
        )));
    }
    let entries = std::fs::read_dir(dir).map_err(|e| {
        StudyError::Study(format!(
            "no study called {name:?}: {} could not be read ({e}). A study is a FILE: copy \
             `{name}.rs` into that folder and run it again",
            dir.display()
        ))
    })?;
    let mut files = Vec::new();
    for path in entries.flatten().map(|e| e.path()) {
        let is_rust = path.extension().is_some_and(|e| e == "rs") && path.is_file();
        let Some(file) = path.file_name().map(|f| f.to_string_lossy().into_owned()) else {
            continue;
        };
        if is_rust {
            let text = std::fs::read_to_string(&path).map_err(|e| {
                StudyError::Study(format!("{}: could not be read — {e}", path.display()))
            })?;
            files.push((file, text));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    if !files.iter().any(|(file, _)| *file == format!("{name}.rs")) {
        return Err(StudyError::Study(format!(
            "no study called {name:?}: {} holds no `{name}.rs`, the study's entry file",
            dir.display()
        )));
    }
    Ok((name, files))
}

/// A study run's slots: how many requests the study's own threads may have in flight at once (the module doc's
/// "One study is one JOB"). The per-run thread budget a sweep has (`preferences.sweep_threads`, else
/// `min(4, cores)`), which this process's root installed.
fn study_slots() -> usize {
    vike_backtest::search::paramscan::threads::paramscan_threads()
}

/// Run the study built into `<builds>/<artifact>` (`sdk-N/<folder>/<sha>.so`, the builder's answer) in a
/// child of `program` (`<program> strategy-sandbox study <builds> <artifact>`), over `ctx` and the recipe
/// `params`: what it asks
/// is answered from `ctx`, and its finished answer is its outcome. A child that cannot start, dies or
/// breaks the channel is a study error naming why, its exit and its last words.
///
/// # Errors
/// The study's own error, variant for variant, or the sandbox's failure as a study error.
pub fn run_in_child(
    program: &Path,
    builds: &Path,
    artifact: &str,
    ctx: &StudyContext,
    params: &toml::Value,
) -> Result<StudyOutcome, StudyError> {
    let args = [Path::new("strategy-sandbox"), Path::new("study"), builds, Path::new(artifact)];
    run_child(program, &args, None, ctx, params)
}

/// Run the Rhai study `name`, whose entry file reads `source`, in a child of `program`
/// (`<program> strategy-sandbox study`, jailed to no file), over `ctx` and the recipe `params`, as
/// [`run_in_child`] runs a built one: the child compiles the script (`RhaiStudy::new`) and runs it there.
///
/// # Errors
/// As [`run_in_child`]'s; the script's own refusal (it does not compile, it has no `fn run(ctx, params)`) is the
/// study's error.
pub fn run_rhai_in_child(
    program: &Path,
    name: &str,
    source: &str,
    ctx: &StudyContext,
    params: &toml::Value,
) -> Result<StudyOutcome, StudyError> {
    let script = Some((name.to_string(), source.to_string()));
    run_child(program, &[Path::new("strategy-sandbox"), Path::new("study")], script, ctx, params)
}

/// The spawn both runs share: `program args`, opened with the run's slots and `script`, its relay, its end. A JOB's
/// child carries its run's memory cap right after the verb (`relay::JobChild`), is killed when its job is stopped (a
/// cancel, the deadline), and what it cost is charged to its job.
fn run_child(
    program: &Path,
    args: &[&Path],
    script: Option<(String, String)>,
    ctx: &StudyContext,
    params: &toml::Value,
) -> Result<StudyOutcome, StudyError> {
    let start = host::start(ctx, params)?;
    let open = Open { slots: study_slots(), script };
    let of_job = relay::JobChild::of_this_thread();
    let cap = of_job.address_space_arg();
    let (verb, rest) = args.split_at(args.len().min(2));
    let args: Vec<&Path> = verb
        .iter()
        .copied()
        .chain(cap.as_deref().map(Path::new))
        .chain(rest.iter().copied())
        .collect();
    let unstarted = |why: String| {
        StudyError::Study(RefusalBacktesthubStudy::SandboxUnstarted { why }.to_string())
    };
    let mut child = vike_sandbox::spawn_backtest_process(program, &args)
        .map_err(|e| unstarted(e.to_string()))?;
    // Into its job's own cgroup before it is handed anything (row 4.3b): outside it, it would run past the job's caps.
    if let Err(e) = of_job.adopt(child.id()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(unstarted(format!("it could not join its job's cgroup: {e}")));
    }
    let (Some(to_child), Some(mut from_child), Some(reason)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(StudyError::Study(RefusalBacktesthubStudy::SandboxNoPipes.to_string()));
    };
    let child = Mutex::new(child);
    // The run's script output, when `run_study_with` keeps one on this thread: every byte of the reason pipe.
    let output = vike_rhai::ScriptOutput::current();
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let tail = scope.spawn(move || relay::reason_tail(reason, output.as_ref()));
        // Its job's stop kills it, as a backtest's child is killed.
        let (child_ref, done_ref, of_job_ref) = (&child, &done, &of_job);
        if let Some(gone) = of_job.stop() {
            scope.spawn(move || relay::watch(gone, done_ref, child_ref, of_job_ref));
        }
        let stop = || {
            let _ = lock(&child).kill();
        };
        let (to_child, max) = (Box::new(to_child), MAX_STUDY_MESSAGE);
        let relayed = relay_study(to_child, &mut from_child, &open, &start, ctx, max, &stop);
        done.store(true, Ordering::Relaxed);
        let ended = relay::end(&child, relayed.is_err(), &of_job);
        let tail = tail.join().unwrap_or_default();
        match relayed {
            Ok(finished) => host::finished(&finished),
            Err(why) => {
                of_job.failed(&ended);
                let tail = if tail.trim().is_empty() {
                    String::new()
                } else {
                    format!(": {}", tail.trim())
                };
                Err(StudyError::Study(format!("{why} ({}){tail}", relay::exit_words(&ended))))
            }
        }
    })
}

/// **The parent's half** over the child's two streams: `open` and `start` down, every `CALL` answered from
/// `ctx` on a thread of its own as one of the run's [`TrainerJob`], every `SERVED` handed to the read that asked,
/// until the `DONE` (its finished answer) or the channel's end. A study past its slots or `max_message` is
/// refused ([`RefusalStudyChannel`]). A run that ends without its answer calls `stop` (the child's kill) FIRST, so
/// a child that stopped reading cannot hold an answer this side is writing. The job ends and the channel closes
/// before this returns, so no thread and no trainer of the run outlives it.
fn relay_study(
    to_child: Box<dyn Write + Send>,
    from_child: &mut dyn Read,
    open: &Open,
    start: &[u8],
    ctx: &StudyContext,
    max_message: usize,
    stop: &(dyn Fn() + Sync),
) -> Result<Vec<u8>, String> {
    let link = Arc::new(Link::over(to_child));
    // The parent reads the store a study handed its backtest back from the study file: a `SERVE` down.
    let serving = Arc::clone(&link);
    let parent =
        host::Parent::new(ctx, Arc::new(move |request: &[u8]| serving.call(SERVE, request)));
    // The job this study runs for (4.3): its requests run for it too, so a backtest one starts is capped and charged,
    // and each trainer its fits start is put in the job's own cgroup (4.3b) where it has one.
    let running = jobs::running();
    let adopter = running.clone();
    let job = TrainerJob::default()
        .adopting(move |pid| adopter.as_ref().map_or(Ok(()), |of| of.adopt(pid)));
    let in_flight = AtomicUsize::new(0);
    // The indicator set of the user this study runs for, carried to each thread that answers it, so the study's
    // backtest of a `.rhai` strategy calls that user's indicators and no one else's (`vike_rhai::UserIndicators`).
    let indicators = vike_rhai::UserIndicators::current();
    let opened = rmp_serde::to_vec_named(open).map_err(io::Error::other);
    thread::scope(|scope| {
        let sent = opened.and_then(|open| link.send(OPEN, 0, &open));
        let relayed: Result<Vec<u8>, String> = match sent.and_then(|()| link.send(START, 0, start))
        {
            Err(e) => {
                Err(RefusalBacktesthubStudy::SandboxNoStart { why: e.to_string() }.to_string())
            }
            Ok(()) => loop {
                match read_message(from_child, max_message) {
                    Ok((CALL, id, request)) => {
                        // The study's side holds its own requests to its slots; one it makes while answering a
                        // read of this side's rides that read (the module doc). More is refused.
                        if in_flight.load(Ordering::SeqCst) >= open.slots + link.waiting() {
                            let refused = RefusalStudyChannel::TooManyCalls { slots: open.slots };
                            break Err(refused.rendered());
                        }
                        in_flight.fetch_add(1, Ordering::SeqCst);
                        let (parent, link, job, in_flight) = (&parent, &link, &job, &in_flight);
                        let (indicators, running) = (indicators.clone(), running.clone());
                        // A panic answers nothing, which the study reads as "no answer".
                        scope.spawn(move || {
                            vike_rhai::UserIndicators::set_current(indicators);
                            let answer = jobs::running_as(running, || {
                                job.capture(|| {
                                    catch_unwind(AssertUnwindSafe(|| parent.answer(&request)))
                                        .unwrap_or_default()
                                })
                            });
                            // Counted out before the answer leaves: the study's side frees its slot on reading it.
                            in_flight.fetch_sub(1, Ordering::SeqCst);
                            let _ = link.send(ANSWER, id, &answer);
                        });
                    }
                    Ok((SERVED, id, answer)) => link.answered(id, answer),
                    Ok((DONE, _, finished)) => break Ok(finished),
                    Ok((kind, _, _)) => {
                        break Err(RefusalBacktesthubStudy::SandboxFrame { kind }.to_string());
                    }
                    Err(e) if e.kind() == io::ErrorKind::FileTooLarge => {
                        let refused =
                            RefusalStudyChannel::MessageTooLarge { cap_mib: max_message >> 20 };
                        break Err(refused.rendered());
                    }
                    Err(e) => {
                        let refused =
                            RefusalBacktesthubStudy::SandboxNoAnswer { why: e.to_string() };
                        break Err(refused.to_string());
                    }
                }
            },
        };
        if relayed.is_err() {
            stop();
        }
        // The job's end: a trainer still running is killed, so every request's thread returns. Then the end of
        // the channel: the child's reader sees end-of-file and the child exits; a backtest still reading the
        // study's store is answered nothing.
        job.end();
        link.close();
        relayed
    })
}

/// **The sandboxed child's half**: read the parent's `OPEN` and the start message from `input`, run the study
/// over it, and write its finished answer to `output`. Every request the study makes is relayed to the parent
/// unread (a `CALL`), held to the run's slots ([`Slots`]); every read the parent makes of a store the study
/// handed its backtest (a `SERVE`) is answered by the study's side (`serve`). `study` is the loaded file with its
/// `vike_study_serve`, `None` for a Rhai study (its script came in the `OPEN`, compiled and run here, its `print`
/// written to stderr, the reason pipe, once it ends), or the jail's or the load's refusal, which becomes the
/// study's error, the jail's id shown once.
///
/// The multicall dispatcher hands this to `vike_strategy_sandbox::run` as its `StudyServe`.
pub fn serve_child(
    mut input: Box<dyn Read + Send>,
    mut output: Box<dyn Write + Send>,
    study: Result<Option<(StudyFileRun, host::Serve)>, CarriedRefusal>,
) -> ExitCode {
    let Some((open, start)) = opening(&mut *input) else {
        eprintln!("strategy-sandbox study: no start message on the protocol channel");
        return ExitCode::from(3);
    };
    let rhai_serve: host::Serve = Arc::new(guest::serve);
    let (run, serve) = match (study, open.script) {
        (Ok(Some((run, serve))), _) => (Run::File(run), serve),
        (Ok(None), Some((name, source))) => (Run::Rhai { name, source }, rhai_serve),
        (Ok(None), None) => {
            let unnamed = RefusalBacktesthubStudy::Unnamed.to_string();
            return finish(write_message(&mut *output, DONE, 0, &host::refused(&unnamed)));
        }
        (Err(refusal), _) => {
            // Rendered HERE, its one id: after this the study's error is text (`StudyError::Study`, the hub's
            // `backtest.study.failed` frame around those words) and nothing on the way adds an id. A study refusal
            // given an id of its own must carry this one instead.
            let unloaded = RefusalBacktesthubStudy::Unloaded { why: refusal.rendered() };
            let refused = host::refused(&unloaded.to_string());
            return finish(write_message(&mut *output, DONE, 0, &refused));
        }
    };
    let link = Arc::new(Link::over(output));
    let reader = Arc::clone(&link);
    let started = thread::Builder::new()
        .name("study-link".into())
        .spawn(move || child_reads(&reader, input, &serve));
    if let Err(e) = started {
        eprintln!("strategy-sandbox study: the channel's reader could not start: {e}");
        return ExitCode::from(3);
    }
    let (slots, asking) = (Slots::new(open.slots), Arc::clone(&link));
    let host: guest::Host =
        Arc::new(move |request: &[u8]| slots.hold(|| asking.call(CALL, request)));
    let finished = match run {
        Run::File(run) => run(&start, &*host),
        Run::Rhai { name, source } => run_rhai(&name, &source, &start, host),
    };
    finish(link.send(DONE, 0, &finished))
}

/// What a child runs: the loaded study file, or a Rhai study's script, compiled here.
enum Run {
    File(StudyFileRun),
    Rhai { name: String, source: String },
}

/// The parent's `OPEN`, then the start message. A channel that opens with the start message (a hand-built one)
/// opens with one slot and no script.
fn opening(input: &mut dyn Read) -> Option<(Open, Vec<u8>)> {
    match read_message(input, MAX_MESSAGE).ok()? {
        (OPEN, _, open) => {
            let open = rmp_serde::from_slice(&open).ok()?;
            match read_message(input, MAX_MESSAGE).ok()? {
                (START, _, start) => Some((open, start)),
                _ => None,
            }
        }
        (START, _, start) => Some((Open::default(), start)),
        _ => None,
    }
}

/// A Rhai study run in this jailed child: compiled here (`RhaiStudy::new`, the study tier's limits) and run over
/// the context `host` answers, as a study file's run is; what it printed written to stderr, the reason pipe the
/// parent keeps as the run's script output, once it ends.
fn run_rhai(name: &str, source: &str, start: &[u8], host: guest::Host) -> Vec<u8> {
    let printed = vike_rhai::ScriptOutput::default();
    let run =
        |ctx: &StudyContext, params: &toml::Value| RhaiStudy::new(name, source)?.run(ctx, params);
    let finished = printed.capture(|| guest::run(run, start, host));
    if let Some(bytes) = printed.file_bytes() {
        let _ = io::stderr().write_all(&bytes);
    }
    finished
}

/// The child's reader: each `ANSWER` handed to the thread that asked; each `SERVE` answered by the
/// study file on a thread of its own (a store read may itself ask the parent, whose answer this reader
/// must still be free to deliver, and which rides the read rather than wait for a slot: [`SERVING`]). When the
/// channel ends, every waiting thread is woken with no answer.
fn child_reads(link: &Arc<Link>, mut input: Box<dyn Read + Send>, serve: &host::Serve) {
    loop {
        match read_message(&mut *input, MAX_MESSAGE) {
            Ok((ANSWER, id, answer)) => link.answered(id, answer),
            Ok((SERVE, id, request)) => {
                let (answering_link, serve) = (Arc::clone(link), Arc::clone(serve));
                let answering =
                    thread::Builder::new().name("study-serve".into()).spawn(move || {
                        SERVING.set(true);
                        let answer = serve(&request);
                        let _ = answering_link.send(SERVED, id, &answer);
                    });
                if answering.is_err() {
                    // No thread for it: answered nothing, which the parent reads as a failed read.
                    let _ = link.send(SERVED, id, &[]);
                }
            }
            _ => break,
        }
    }
    link.stop_waiting();
}

/// The child's exit once its finished answer was (or could not be) written.
fn finish(sent: io::Result<()>) -> ExitCode {
    match sent {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("strategy-sandbox study: the finished answer could not be written: {e}");
            ExitCode::from(3)
        }
    }
}

/// The parent's first message, before the start message: what the child must know of its run before the study
/// starts. Msgpack with field names, as the study's own messages are.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Open {
    /// The run's slots ([`study_slots`]): how many requests the study's own threads may have in flight.
    slots: usize,
    /// A Rhai study's name and script, which the child compiles and runs (it reads no file); `None` for a built
    /// study file.
    script: Option<(String, String)>,
}

thread_local! {
    /// Whether this child thread answers one of the parent's reads (`child_reads`' `study-serve` threads): a
    /// request it makes rides that read and takes no slot.
    static SERVING: Cell<bool> = const { Cell::new(false) };
}

/// The child's side of the run's slots: a study's own request waits here for one, so at most `slots` are in
/// flight however many threads the study asks from (the module doc's "What one study may ask").
struct Slots {
    free: Mutex<usize>,
    freed: Condvar,
}

impl Slots {
    fn new(slots: usize) -> Self {
        Slots { free: Mutex::new(slots.max(1)), freed: Condvar::new() }
    }

    /// `ask`, holding a slot unless this thread answers a parent's read ([`SERVING`]).
    fn hold(&self, ask: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
        if SERVING.get() {
            return ask();
        }
        let mut free = lock(&self.free);
        while *free == 0 {
            free = self.freed.wait(free).unwrap_or_else(PoisonError::into_inner);
        }
        *free -= 1;
        drop(free);
        let answer = ask();
        *lock(&self.free) += 1;
        self.freed.notify_one();
        answer
    }
}

/// One side of the channel: its output, and the requests it asked that wait for their answer.
struct Link {
    /// `None` once this side closed its output.
    output: Mutex<Option<Box<dyn Write + Send>>>,
    /// The requests waiting for their answer, by number; `None` once the other side's channel closed.
    waiting: Mutex<Option<HashMap<u64, mpsc::Sender<Vec<u8>>>>>,
    next: AtomicU64,
}

impl Link {
    fn over(output: Box<dyn Write + Send>) -> Self {
        Link {
            output: Mutex::new(Some(output)),
            waiting: Mutex::new(Some(HashMap::new())),
            next: AtomicU64::new(0),
        }
    }

    /// Ask the other side (a `kind` frame); its answer, or empty when the channel is gone (read as "no
    /// answer").
    fn call(&self, kind: u8, request: &[u8]) -> Vec<u8> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (answered, answer) = mpsc::channel();
        match lock(&self.waiting).as_mut() {
            Some(waiting) => waiting.insert(id, answered),
            None => return Vec::new(),
        };
        if self.send(kind, id, request).is_err() {
            if let Some(waiting) = lock(&self.waiting).as_mut() {
                waiting.remove(&id);
            }
            return Vec::new();
        }
        answer.recv().unwrap_or_default()
    }

    /// How many of this side's requests wait for their answer.
    fn waiting(&self) -> usize {
        lock(&self.waiting).as_ref().map_or(0, HashMap::len)
    }

    /// The answer to request `id` this side asked, handed to the thread waiting for it.
    fn answered(&self, id: u64, answer: Vec<u8>) {
        let asked = lock(&self.waiting).as_mut().and_then(|waiting| waiting.remove(&id));
        if let Some(asked) = asked {
            let _ = asked.send(answer);
        }
    }

    fn send(&self, kind: u8, id: u64, payload: &[u8]) -> io::Result<()> {
        match lock(&self.output).as_mut() {
            Some(out) => write_message(&mut **out, kind, id, payload),
            None => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        }
    }

    /// The other side is gone: every waiting thread is woken with no answer, and no new one waits.
    fn stop_waiting(&self) {
        *lock(&self.waiting) = None;
    }

    /// This side is done: its output closes (the other side reads end-of-file) and nothing waits.
    fn close(&self) {
        drop(lock(&self.output).take());
        self.stop_waiting();
    }
}

// ---- the frames ------------------------------------------------------------------------------

/// Parent to child, once: the start message.
const START: u8 = 0;
/// Child to parent: one request of the study's.
const CALL: u8 = 1;
/// Parent to child: the answer to the request of the same number.
const ANSWER: u8 = 2;
/// Child to parent, once: the finished answer.
const DONE: u8 = 3;
/// Parent to child: one read of a store the study handed its backtest.
const SERVE: u8 = 4;
/// Child to parent: the study file's answer to the `SERVE` of the same number.
const SERVED: u8 = 5;
/// Parent to child, once and first: the run's [`Open`].
const OPEN: u8 = 6;

/// The most bytes one frame carries; a longer message goes as several.
const CHUNK: usize = 4 << 20;

/// The most bytes one message the CHILD reads may carry: the parent's own answers (a training matrix's rows, a
/// long window's bars), into the jailed child's memory. A parent streaming frames forever stops here.
// shortcut: 2 GiB is far over any measured answer; raise it when one is measured above.
const MAX_MESSAGE: usize = 2 << 30;

/// The most bytes of one message this PROCESS reads from a study's child, held in this process shared by every
/// run (a request, a store read's answer, the finished answer): past it the run is refused
/// ([`RefusalStudyChannel::MessageTooLarge`]). A study's `fit` carries its whole training matrix, so this is the
/// biggest matrix one call may hand over (`f64` rows), at most the run's slots of them at once.
///
/// MEASURED 2026-12-14 in a lane (Linux 6.8, x86_64), a Rhai study's finished answer through the real jailed
/// child, release, alike natively and under the product container's run flags
/// (`crates/vike-strategy-sandbox/tests/study_child.rs`'s `measure_message_cost`, 6 runs): this process peaks at
/// TWICE the message (its frames read into one buffer, then the outcome decoded beside it), the child at about twice
/// too, and the cost is linear:
///
/// | message | this process, peak growth | child, peak | spawn to decoded outcome |
/// |---|---|---|---|
/// | 16 MiB | +31 MiB | 62 MiB | 0.13 s |
/// | 64 MiB | +127 MiB | 206 MiB | 0.43 s |
/// | 256 MiB | +511 MiB | 526 MiB | 1.5 s |
///
/// So 256 MiB stays: a matrix of 33 million `f64` (a million rows of 33 features) still crosses, and one study's
/// share of this process is bounded by its slots (four in flight: about 2 GiB). Raise it when a real fit is refused.
const MAX_STUDY_MESSAGE: usize = 256 << 20;

/// The frame header: length (4), kind (1), number (8), last (1).
const HEADER: usize = 14;

/// One message as frames of at most [`CHUNK`] bytes, flushed.
fn write_message(out: &mut dyn Write, kind: u8, id: u64, message: &[u8]) -> io::Result<()> {
    let mut parts = message.chunks(CHUNK).peekable();
    if parts.peek().is_none() {
        write_frame(out, kind, id, true, &[])?;
    }
    while let Some(part) = parts.next() {
        write_frame(out, kind, id, parts.peek().is_none(), part)?;
    }
    out.flush()
}

fn write_frame(out: &mut dyn Write, kind: u8, id: u64, last: bool, part: &[u8]) -> io::Result<()> {
    let len = u32::try_from(part.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let mut header = [0u8; HEADER];
    header[..4].copy_from_slice(&len.to_be_bytes());
    header[4] = kind;
    header[5..13].copy_from_slice(&id.to_be_bytes());
    header[13] = u8::from(last);
    out.write_all(&header)?;
    out.write_all(part)
}

/// One whole message of at most `max` bytes: its kind, its number and its bytes. A frame over [`CHUNK`] is
/// `InvalidData`; a message over `max` is `FileTooLarge`, said before its frame is read; an end of stream is
/// `UnexpectedEof`.
fn read_message(input: &mut dyn Read, max: usize) -> io::Result<(u8, u64, Vec<u8>)> {
    let mut message = Vec::new();
    loop {
        let mut header = [0u8; HEADER];
        input.read_exact(&mut header)?;
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        if len > CHUNK {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a frame over the cap"));
        }
        if message.len() + len > max {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, "a message over the cap"));
        }
        let at = message.len();
        message.resize(at + len, 0);
        input.read_exact(&mut message[at..])?;
        if header[13] == 1 {
            let id = u64::from_be_bytes(header[5..13].try_into().unwrap_or_default());
            return Ok((header[4], id, message));
        }
    }
}

#[cfg(test)]
#[path = "study_sandbox_tests.rs"]
mod study_sandbox_tests;
