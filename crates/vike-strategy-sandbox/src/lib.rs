//! `vike-backend strategy-sandbox`: the ONE process that loads a Rust strategy file.
//!
//! A hub never loads a strategy file (decisions 0082/0083: the order-signing binary loads no code, and the
//! backtesthub joined it). It spawns this verb instead, one child per backtest request or per live mount,
//! with `vike_sandbox::spawn_strategy_process` (an empty environment, working directory `/`, three pipes; a
//! backtest's or a study's with `vike_sandbox::spawn_backtest_process`, its environment glibc's malloc tunables
//! alone), and the child jails itself BEFORE it loads the file, because a file can run code at load time
//! (`.init_array`).
//!
//! # The verbs
//!
//! - `strategy-sandbox backtest <builds-dir> <artifact>...` — a whole backtesthub request runs inside the jail:
//!   the request comes down the protocol, the history the run reads goes up it (answered from the hub's
//!   store, read verbs only), and the finished wire answer comes back, produced by the backtesthub's own
//!   verb code ([`BacktestServe`]), so its bytes are the in-process run's. Each `<artifact>` is the path the
//!   builder answered, `sdk-N/<folder>/<sha>.so` under the builds directory (decision 0296), checked here
//!   by its SHAPE ([`artifact_of`]): the folder is named by the SDK's marker, which the jailed child never
//!   reads. One artifact for a `[strategy]` run; a portfolio backtest names one per `.rs` mount, in mount
//!   order (decision 0281: a Rust strategy file runs sandboxed with its whole backtest, so every mount of
//!   one run loads in ONE child), and the jail admits exactly those files ("The artifact grant", below).
//!   NONE for a Rhai script's run (decision 0281's amendment of 2026-12-10: a `.rhai` file's backtest, an editor
//!   buffer's, a script's check): the script's text comes down the protocol, the jail admits no file, and a jail
//!   that cannot be applied ends the child before it serves anything (no build carries its refusal to the run).
//! - `strategy-sandbox study <builds-dir> <artifact>` — one research STUDY file run (owner's rule, 2026-11-15:
//!   a study is a FILE, built, loaded and sandboxed exactly like a strategy file): the same jail and the
//!   same build folder, the study loaded by `vike_rust_strategy::loader::load_study`, and the run served
//!   by the backtesthub's own code ([`StudyServe`]): everything the study asks (its context, its learner,
//!   its one backtest) goes up the protocol to the process that holds the store and the trainer and can
//!   start a strategy file's own sandboxed backtest; that process's reads of the store the study handed
//!   its backtest come back down to the study file; and its finished answer comes back.
//! - Either verb takes its run's memory cap FIRST when its hub set one, `--address-space=<bytes>`
//!   (`vike_sandbox::ADDRESS_SPACE_ARG`, the research-cloud plan's row 4.3): the jail's `RLIMIT_AS`. Without it the
//!   unit's cgroup bounds the run.
//! - `strategy-sandbox study` — one RHAI research study run, the same verb with no artifact (decision 0284's
//!   amendment of 2026-12-10): jailed beneath `/` to no file at all and nothing loaded; the parent sends the
//!   script down the protocol and the backtesthub's own half ([`StudyServe`], handed `None`) compiles and runs it
//!   here, every request crossing as a study file's does.
//! - `strategy-sandbox live <builds-dir> <artifact>` — one live mount's hooks (unit F5 of plan 2b), `<artifact>`
//!   the builder's answer under `<builds-dir>`, as the backtest verb is named its artifacts.
//! - `strategy-sandbox live-load <builds-dir> <artifact>` — the live verb up to its load, then exit (0 loaded, 3
//!   the jail refused, 4 the loader did): the deploy's pre-flight of a mounted file's new artifact (`live.rs`).
//!
//! # The order inside the child (`vike_sandbox::StrategyProcessPolicy::apply`'s rules)
//!
//! 1. **The jail, first**: before any thread starts, before any descriptor opens (it refuses a process
//!    holding one above stderr) and before logging starts. Then a console-only subscriber on stderr at
//!    `warn` (`vike_log::init`, no file layer: the jail grants no write), so this process's own warnings
//!    reach the reason pipe. ⚠ A strategy FILE's `tracing` events do not reach it: the artifact links its
//!    own copy of `tracing` with its own global dispatcher.
//! 2. **The protocol's output leaves fd 1, and fd 1 becomes stderr.** A strategy file links its OWN copy
//!    of std, so a `println!` in a user's `on_bar` writes fd 1 whatever this process does with its
//!    `stdout()` handle; on a stdout protocol that line would be a garbage frame and kill the run. After
//!    the move it lands in the reason pipe the parent drains. Done after the jail, because the copy of
//!    the protocol's descriptor is a descriptor above stderr. ⚠ A backtest hub that SHARES memory with its child
//!    (`vike_sandbox::region`'s module doc) starts it with a socket on fd 0, the protocol both ways, and the shared
//!    file on fd 1: the protocol's output is then a copy of fd 0, the region a copy of fd 1 ([`BacktestServe`]'s
//!    `region`), and fd 1 becomes stderr all the same.
//! 3. **The load**, inside the jail (`vike_rust_strategy::loader::load`), of each artifact in turn. A missing
//!    artifact (no entry at its path, or a "sha" that is not 64 hex digits, which names none) is the loader's
//!    own `Missing` refusal, built without a load, and nothing is jailed or loaded.
//! 4. **The verb**, with stdin as the protocol's input.
//! 5. **The backtest verb then waits for the end of its input** before it exits: its parent reads the run's peak
//!    resident memory off this process (`/proc/<pid>/status`'s `VmHWM`) once its answer is in, then closes the channel
//!    (`vike_backtesthub`'s relay, the cost of a job's run), and an exited process holds no memory to read. ⚠ Not a
//!    serve that FAILED over a shared region: it exits at once. There the protocol is the socket on fd 0, which no
//!    drop of the output closes, so the parent, which saw no answer, never closes the channel and both would wait
//!    forever. On pipes the output is the up pipe's one copy here, so its drop ends it, and the parent closes the
//!    channel itself.
//!
//! Where the jail cannot be applied (not Linux, a kernel without Landlock ABI 4, a unit without
//! `@sandbox`, an artifact it refuses) nothing loads and the refusal, by name, is the run's strategy error.
//! No override.
//!
//! # The artifact grant
//!
//! The jail does not trust the builds directory's NAMES: `vike_sandbox::StrategyProcessPolicy::apply` opens
//! each artifact beneath its root with no symbolic link followed and requires a regular file, then grants READ
//! on the inode it opened (`crates/vike-sandbox/src/lib.rs`'s module doc, "The artifact grant"). The root is
//! `<builds-dir>` for every verb (backtest, study and live), so no component of `sdk-N/<folder>/<sha>.so` may
//! be a link and nothing outside `<builds-dir>` is reached. A script's backtest, named no artifact, opens `/` in its
//! place (a box may have no builds directory) and is granted no file. An artifact path that is a link (to `vike.db`, to a folder), passes through
//! one or is not a regular file REFUSES the whole run, naming it, before anything loads; a path swapped to a
//! link after the grant names an inode the jail never granted, so a read through it is refused.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use vike_core::LiveBroker;
use vike_marketdata::Bar;
use vike_model::Strategy;
use vike_rust_strategy::host::{StrategyFileHost, StrategyVTableAbi, VectorError};
use vike_rust_strategy::loader::{self, LoadError};
use vike_rust_strategy::sdk::Sdk;
use vike_simulator::OrderBrokerSimulator;
use vike_utility::errors::CarriedRefusal;

mod live;
pub mod refusals;
mod thread_slot;

use refusals::RefusalSandbox;
use thread_slot::StrategyThreadSlot;

/// The backtesthub's half of a sandboxed backtest (`vike_backtesthub::strategy_sandbox::serve_child`):
/// read ONE request from `input`, run it, write its answer to `output`, reading history through the
/// same channel. `builds` holds one entry per artifact of the argv, in its order (a portfolio's `.rs`
/// mounts in mount order): the loaded file — a factory of strategies over a params table (TOML text) and
/// the mount facts (JSON text), called once per run, sweep point and walk-forward window, answering the
/// file's own refusal of those params when it has one (its `refuse` export, in its words), and beside it the
/// same file's factory for a run on the live core (`run.events = "core"`: the file hosted on the core's own broker and
/// mounted in the core's own thread, `StrategyThreadSlot`, behind the same refusal; handed the strategy file's name too, which
/// its refusal of a file that created nothing names, as a live mount's `Open` does; this verb always hands one, `None`
/// is a test double's that builds for the simulator alone), and the same file's `vector` export for a run of the
/// vectorized kernel (`run.engine = "vector"`: the signal of every bar at once over the run's bars and the params
/// text, `vike_rust_strategy::host::vector`, with no strategy created; `Ok(None)` is a file that states none,
/// `Err(Some(given))` an answer of `given` signals, not one a bar, `Err(None)` an export that panicked or could not
/// read its params; this verb always hands one too) — or the jail's
/// refusal (its id kept) or the load's, in the loader's words; beside it the numbered SDK it was built
/// against (`None`: SDK dev), read
/// off the artifact's path ([`artifact_of`]), which the run's results record. `identity` is this binary's
/// build, the first frame it states to its backtesthub ([`run`]'s). `region` is the memory the hub shares with this
/// child for the bulk both ways, when it started it sharing one (the module doc's step 2), else `None` and every byte
/// crosses the protocol.
///
/// A function handed in by the composition root (`crates/vike-backend/src/main.rs`), not a dependency: this crate
/// and `vike-backtesthub` are both layer 65, and the backtesthub must not link the loader.
pub type BacktestServe = fn(
    input: Box<dyn Read + Send>,
    output: Box<dyn Write + Send>,
    region: Option<std::fs::File>,
    identity: &str,
    builds: Vec<(
        Result<
            (
                Box<
                    dyn Fn(&str, &str) -> Result<Box<dyn Strategy<OrderBrokerSimulator>>, String>
                        + Send
                        + Sync,
                >,
                Option<
                    Box<
                        dyn Fn(
                                &str,
                                &str,
                                &str,
                            )
                                -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String>
                            + Send
                            + Sync,
                    >,
                >,
                Option<
                    Box<
                        dyn Fn(&[Bar], &str) -> Result<Option<Vec<u8>>, Option<usize>>
                            + Send
                            + Sync,
                    >,
                >,
            ),
            CarriedRefusal,
        >,
        Option<u32>,
    )>,
) -> ExitCode;

/// The backtesthub's half of a sandboxed research STUDY (`vike_backtesthub::study_sandbox::serve_child`):
/// read the start message from `input`, run the study over it, relay what the study asks of
/// its parent and answer the parent's reads of the store it handed its backtest, then write the finished
/// answer to `output`. The study
/// file is handed over as two closures over `vike_rust_strategy::study::StudyFileLoaded` (its run, and
/// its serve of the store it handed its backtest); `None` when the verb named no artifact (a Rhai study, whose
/// script the parent sends down the protocol and the backtesthub's half compiles and runs, jailed); or the jail's
/// refusal (its id kept) or the load's, in the loader's words: the backtesthub links no loader.
pub type StudyServe = fn(
    input: Box<dyn Read + Send>,
    output: Box<dyn Write + Send>,
    study: Result<
        Option<(
            Box<dyn Fn(&[u8], &(dyn Fn(&[u8]) -> Vec<u8> + Sync)) -> Vec<u8> + Send + Sync>,
            Arc<dyn Fn(&[u8]) -> Vec<u8> + Send + Sync>,
        )>,
        CarriedRefusal,
    >,
) -> ExitCode;

/// The words `-h` prints. Nobody types this verb; a hub spawns it.
const USAGE: &str = "usage: vike-backend strategy-sandbox backtest [--address-space=<bytes>] <builds-dir> [<artifact>...]\n\
       vike-backend strategy-sandbox study [--address-space=<bytes>] [<builds-dir> <artifact>]\n\
       vike-backend strategy-sandbox live <builds-dir> <artifact>\n\
       vike-backend strategy-sandbox live-load <builds-dir> <artifact>\n\n\
A hub spawns this verb to run a backtest's Rust strategy files (one per mount) or its Rhai script, or ONE research\n\
study (a built file, or a Rhai script sent down the protocol) or live mount's file, jailed (no other file, no\n\
network, no other process), with the protocol on stdin and stdout; a deploy's pre-flight runs\n\
`live-load`, which jails and loads one live file, then exits. It is not run by hand.\n";

/// Route `args` (the tail after `strategy-sandbox`) to its verb. `identity` is this binary's build
/// (`vike_buildinfo::summary`, handed in by the composition root: a library links no `vike-buildinfo`), the
/// first frame the backtest and live verbs state to their parent (`vike_hub_protocol::child_pipe::check_build`).
pub fn run(
    args: &[String],
    backtest: BacktestServe,
    study: StudyServe,
    identity: &str,
) -> ExitCode {
    match args.split_first() {
        Some((verb, _)) if verb == "-h" || verb == "--help" => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some((verb, rest)) if verb == "backtest" || verb == "study" => {
            // The run's memory cap first, when its hub set one (`vike_sandbox::ADDRESS_SPACE_ARG`); a cap that is no
            // number is refused, never run without.
            let cap =
                rest.first().and_then(|first| first.strip_prefix(vike_sandbox::ADDRESS_SPACE_ARG));
            let (address_space, rest) = match cap.map(str::parse::<u64>) {
                Some(Ok(bytes)) => (Some(bytes), &rest[1..]),
                Some(Err(_)) => return misused(),
                None => (None, rest),
            };
            match (verb.as_str(), rest) {
                ("backtest", [builds, artifacts @ ..]) => {
                    let builds = Path::new(builds);
                    let artifacts: Vec<(PathBuf, Option<u32>)> =
                        artifacts.iter().map(|artifact| artifact_of(builds, artifact)).collect();
                    backtest_verb(builds, &artifacts, address_space, backtest, identity)
                }
                ("study", [builds, artifact]) => {
                    let builds = Path::new(builds);
                    let artifact = artifact_of(builds, artifact).0;
                    study_verb(builds, Some(&artifact), address_space, study)
                }
                // No artifact: a Rhai study, its script down the protocol, jailed beneath `/` to no file at all.
                ("study", []) => study_verb(Path::new("/"), None, address_space, study),
                _ => misused(),
            }
        }
        Some((verb, rest)) if verb == "live" => live::run(rest, identity, true),
        Some((verb, rest)) if verb == "live-load" => live::run(rest, identity, false),
        _ => misused(),
    }
}

/// The usage on stderr, exit 2: the command line names no verb this process runs.
fn misused() -> ExitCode {
    eprint!("{USAGE}");
    ExitCode::from(2)
}

/// The artifact `artifact` names under `builds`, and the numbered SDK it was built against (`None`: SDK
/// dev, a checkout's). `artifact` is the path the builder answered, relative to `builds`
/// (`sdk-N/<folder>/<sha256>.so`, `vike_rust_strategy::artifact::artifact_path`), and it is checked by its
/// SHAPE, never recomputed (decision 0296): this child jails itself before it opens any file, so it
/// cannot read the SDK's marker the folder is named from. Exactly three plain parts: an SDK's folder
/// (`vike_rust_strategy::sdk::Sdk::of_directory_name`), eight lowercase hex digits and 64 hex digits with
/// `.so`. Anything else names nothing (`<builds>/not-an-artifact`), so no `..` can reach outside the
/// builds directory, and the loader's own refusal names the miss.
#[must_use]
pub fn artifact_of(builds: &Path, artifact: &str) -> (PathBuf, Option<u32>) {
    let parts: Vec<&str> = artifact.split('/').collect();
    let hex = |s: &str, len: usize| {
        s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let shaped = match parts.as_slice() {
        [sdk, folder, file] => Sdk::of_directory_name(sdk)
            .filter(|_| hex(folder, 8))
            .filter(|_| file.strip_suffix(".so").is_some_and(|sha| hex(sha, 64))),
        _ => None,
    };
    match shaped {
        Some(sdk) => {
            let number = match sdk {
                Sdk::Number(number) => Some(number),
                Sdk::Dev => None,
            };
            (builds.join(parts[0]).join(parts[1]).join(parts[2]), number)
        }
        None => (builds.join("not-an-artifact"), None),
    }
}

/// Steps 1 and 2 of the module doc's order, shared by the backtest and the study verb: the jail over
/// `artifacts` (each under `builds`, opened beneath it: the module doc's "The artifact grant") and nothing else
/// new (its refusal, by name, is handed on to be answered rather than acted on; the first artifact with no entry
/// at its path is the loader's `Missing` refusal, and nothing is jailed), a console-only log (kept for the whole
/// of `then`), and the protocol's output moved off fd 1; then `then`, with the two and the region a hub that shares
/// memory handed (`None` from any other). `address_space` is the run's memory cap its hub set (`RLIMIT_AS`), or
/// `None`.
fn in_jail(
    builds: &Path,
    artifacts: &[PathBuf],
    address_space: Option<u64>,
    then: impl FnOnce(
        Result<(), CarriedRefusal>,
        Box<dyn Write + Send>,
        Option<std::fs::File>,
    ) -> ExitCode,
) -> ExitCode {
    // `symlink_metadata`, not `is_file`: it only words a missing build; what an entry may be is the jail's.
    let jailed = match artifacts.iter().find(|artifact| artifact.symlink_metadata().is_err()) {
        None => {
            // `artifact_of` joined each to `builds`; were one not under it, the jail refuses it as absolute.
            let beneath: Vec<PathBuf> = artifacts
                .iter()
                .map(|artifact| artifact.strip_prefix(builds).unwrap_or(artifact).to_path_buf())
                .collect();
            // A script's run opens no build folder (a box may have none): `/` is opened and granted nothing.
            let root = if artifacts.is_empty() { Path::new("/") } else { builds };
            let mut policy = vike_sandbox::strategy_process_policy(root, &beneath);
            // A whole run and its history live inside: its run's memory cap bounds it, not the live cap, and the
            // unit's cgroup when its hub set none.
            policy.address_space_bytes = address_space;
            policy.apply().map_err(|why| RefusalSandbox::Unjailed { why }.carried())
        }
        Some(missing) => Err(LoadError::Missing(missing.clone()).to_string().into()),
    };
    // After the jail (it refuses a process that started logging), console only: the jail grants no write.
    let _log = vike_log::init(vike_log::LogConfig {
        console_level: "warn".to_string(),
        file_enabled: false,
        ..vike_log::LogConfig::default()
    });
    match protocol_output() {
        Ok((output, region)) => then(jailed, output, region),
        Err(e) => {
            eprintln!("strategy-sandbox: the protocol could not leave stdout: {e}");
            ExitCode::from(3)
        }
    }
}

/// The study verb: the jail, then the research study file loaded (`vike_rust_strategy::loader::load_study`)
/// and handed to the backtesthub's half as two closures; with no `artifact`, the jail over no file and nothing
/// loaded (a Rhai study, which the backtesthub's half compiles from the protocol).
fn study_verb(
    builds: &Path,
    artifact: Option<&Path>,
    address_space: Option<u64>,
    serve: StudyServe,
) -> ExitCode {
    let artifacts: Vec<PathBuf> = artifact.into_iter().map(Path::to_path_buf).collect();
    in_jail(builds, &artifacts, address_space, |jailed, output, _region| {
        let input = Box::new(std::io::stdin());
        let Some(artifact) = artifact else {
            return serve(input, output, jailed.map(|()| None));
        };
        match jailed.and_then(|()| loader::load_study(artifact).map_err(|e| e.to_string().into())) {
            Ok(loaded) => {
                let loaded = Arc::new(loaded);
                let serving = Arc::clone(&loaded);
                serve(
                    input,
                    output,
                    Ok(Some((
                        Box::new(move |start: &[u8], host: &(dyn Fn(&[u8]) -> Vec<u8> + Sync)| {
                            loaded.run(start, host)
                        }),
                        Arc::new(move |request: &[u8]| serving.serve(request)),
                    ))),
                )
            }
            Err(refusal) => serve(input, output, Err(refusal)),
        }
    })
}

/// The backtest verb, in the module doc's order: `artifacts` (under `builds`) each with the SDK it was built
/// against, which the run's results record.
fn backtest_verb(
    builds: &Path,
    artifacts: &[(PathBuf, Option<u32>)],
    address_space: Option<u64>,
    serve: BacktestServe,
    identity: &str,
) -> ExitCode {
    let paths: Vec<PathBuf> = artifacts.iter().map(|(artifact, _)| artifact.clone()).collect();
    in_jail(builds, &paths, address_space, |jailed, output, region| {
        // A run of no artifact is a Rhai script's: no build carries the jail's refusal to it, so nothing serves it.
        if let (true, Err(refusal)) = (artifacts.is_empty(), &jailed) {
            eprintln!("strategy-sandbox backtest: {}", refusal.rendered());
            return ExitCode::from(3);
        }
        // Step 3, each artifact in turn: loaded, or the jail's or the load's refusal in its words.
        let builds = artifacts
            .iter()
            .map(|(artifact, sdk)| {
                let loaded = load_for_run(&jailed, artifact);
                let build = loaded.map(|loaded| {
                    let vtable = loaded.vtable;
                    let sim = Box::new(move |params_toml: &str, facts_json: &str| {
                        hosted(vtable, params_toml, facts_json)
                            .map(|host| Box::new(host) as Box<dyn Strategy<OrderBrokerSimulator>>)
                    })
                        as Box<
                            dyn Fn(
                                    &str,
                                    &str,
                                )
                                    -> Result<Box<dyn Strategy<OrderBrokerSimulator>>, String>
                                + Send
                                + Sync,
                        >;
                    // Mounted on the calling thread, which must step it: the history core builds and steps its
                    // mounts on one (`src/thread_slot.rs`'s module doc).
                    let core = Box::new(move |params_toml: &str, facts_json: &str, file: &str| {
                        let host = hosted(vtable, params_toml, facts_json)?;
                        // A host `create` handed nothing answers every hook with a report the core route does not
                        // read, so it would run idle and say nothing: refused, in the live verb's words (`live.rs`).
                        if !host.created() {
                            return Err(
                                RefusalSandbox::NotCreated { file: file.to_string() }.to_string()
                            );
                        }
                        Ok(Box::new(StrategyThreadSlot::mount(Box::new(host)))
                            as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>)
                    })
                        as Box<
                            dyn Fn(
                                    &str,
                                    &str,
                                    &str,
                                ) -> Result<
                                    Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
                                    String,
                                > + Send
                                + Sync,
                        >;
                    // The file's `vector` export, for a run of the vectorized kernel: handed for EVERY file (an
                    // artifact has no cheap "states a vector" probe), so a file with none answers `Ok(None)` when
                    // the run calls it. The loader's error crosses as plain numbers: the hub names no loader type.
                    let vector = Box::new(move |bars: &[Bar], params_toml: &str| {
                        vike_rust_strategy::host::vector(&vtable, bars, params_toml).map_err(|e| {
                            match e {
                                VectorError::Failed => None,
                                VectorError::Length { given, .. } => Some(given),
                            }
                        })
                    })
                        as Box<
                            dyn Fn(&[Bar], &str) -> Result<Option<Vec<u8>>, Option<usize>>
                                + Send
                                + Sync,
                        >;
                    (sim, Some(core), Some(vector))
                });
                (build, *sdk)
            })
            .collect();
        let shared = region.is_some();
        let code = serve(Box::new(std::io::stdin()), output, region, identity, builds);
        // Over a shared region a FAILED serve ends here (step 5's exception): its protocol is the socket on fd 0, which
        // no drop of its output closes, so the parent would wait for an answer while this waited for the end of input.
        if shared && code != ExitCode::SUCCESS {
            return code;
        }
        // Step 5: alive until the parent closes the channel, so it reads the run's peak memory off this process.
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        code
    })
}

/// The loaded file `vtable`'s strategy over `params_toml` and `facts_json`, a strategy on any broker: both builds
/// [`backtest_verb`] hands its serve, the simulator's and the live core's. The file's own refusal of its params comes
/// first, in its words, as a live mount asks it (`live.rs`): its build may panic on them, and the run then plans and
/// reads nothing.
fn hosted(
    vtable: StrategyVTableAbi,
    params_toml: &str,
    facts_json: &str,
) -> Result<StrategyFileHost, String> {
    match vike_rust_strategy::host::refusal(&vtable, params_toml) {
        Some(why) => Err(why),
        None => Ok(StrategyFileHost::new(vtable, params_toml, facts_json)),
    }
}

/// Step 3 of the module doc's order for ONE artifact of a backtest: the jail's refusal (`jailed`, its id kept), else
/// the load's (the loader's words, no id). Either is handed on BARE, never `rendered()`: the backtest's carrier
/// (`vike_backtest::run::refusals::RefusalBacktestProfile::StrategyFileLoadRefused`) shows it with the one id a person reads.
fn load_for_run(
    jailed: &Result<(), CarriedRefusal>,
    artifact: &Path,
) -> Result<loader::StrategyFileLoaded, CarriedRefusal> {
    jailed.clone().and_then(|()| loader::load(artifact).map_err(|e| e.to_string().into()))
}

/// The protocol's output, moved off fd 1, and fd 1 pointed at stderr (the module doc's step 2), beside the region a
/// hub that shares memory handed: when fd 0 is a socket and fd 1 a regular file (`vike_sandbox::region`'s stdio), the
/// output is a copy of fd 0 and the region a copy of fd 1.
#[cfg(target_os = "linux")]
fn protocol_output() -> std::io::Result<(Box<dyn Write + Send>, Option<std::fs::File>)> {
    use rustix::fs::FileType;
    use std::os::fd::AsFd;
    let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
    let kind = |fd| rustix::fs::fstat(fd).map(|stat| FileType::from_raw_mode(stat.st_mode));
    let shared =
        kind(stdin.as_fd())? == FileType::Socket && kind(stdout.as_fd())? == FileType::RegularFile;
    let (protocol, region) = if shared {
        let region = stdout.as_fd().try_clone_to_owned()?;
        (stdin.as_fd().try_clone_to_owned()?, Some(std::fs::File::from(region)))
    } else {
        (stdout.as_fd().try_clone_to_owned()?, None)
    };
    rustix::stdio::dup2_stdout(std::io::stderr().as_fd())?;
    Ok((Box::new(std::fs::File::from(protocol)), region))
}

/// Elsewhere the jail refuses and nothing loads, so stdout stays the protocol and nothing is shared.
#[cfg(not(target_os = "linux"))]
fn protocol_output() -> std::io::Result<(Box<dyn Write + Send>, Option<std::fs::File>)> {
    Ok((Box::new(std::io::stdout()), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The artifact is the builder's answer checked by its SHAPE (decision 0296): an SDK's folder, eight
    /// hex digits, a sha256 and `.so`; the SDK it names reaches the run. Every other shape names nothing
    /// inside the builds directory.
    #[test]
    fn an_artifact_is_named_by_its_shape_and_names_its_sdk() {
        let builds = Path::new("/b");
        let sha = "ab".repeat(32);
        let at = |sdk: &str, folder: &str| artifact_of(builds, &format!("{sdk}/{folder}/{sha}.so"));
        assert_eq!(
            at("sdk-3", "0123abcd"),
            (builds.join(format!("sdk-3/0123abcd/{sha}.so")), Some(3))
        );
        assert_eq!(at("sdk-dev", "0123abcd").1, None);
        assert_eq!(at("sdk-dev", "0123abcd").0, builds.join(format!("sdk-dev/0123abcd/{sha}.so")));
        let nothing = (builds.join("not-an-artifact"), None);
        for bad in [
            format!("sdk-03/0123abcd/{sha}.so"),
            format!("sdk-3/0123ABCD/{sha}.so"),
            format!("sdk-3/0123abc/{sha}.so"),
            format!("sdk-3/0123abcd/{sha}.dll"),
            format!("sdk-3/0123abcd/{}.so", &sha[1..]),
            format!("../sdk-3/0123abcd/{sha}.so"),
            format!("sdk-3/../0123abcd/{sha}.so"),
            format!("/sdk-3/0123abcd/{sha}.so"),
            format!("0123abcd/{sha}.so"),
            sha.clone(),
        ] {
            assert_eq!(artifact_of(builds, &bad), nothing, "{bad}");
        }
    }

    /// What a person reads for a study this child could not load: the backtesthub's real study half
    /// (`vike_backtesthub::study_sandbox::serve_child`) handed `refusal`, after one START frame with no bytes (the
    /// channel's 14-byte header, `crates/vike-backtesthub/src/study_sandbox.rs`'s `HEADER`), its one DONE frame read
    /// back as the study's error.
    fn study_refused(refusal: CarriedRefusal) -> String {
        let start = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        let (mut said, output) = std::io::pipe().expect("pipe");
        let _ = vike_backtesthub::study_sandbox::serve_child(
            Box::new(std::io::Cursor::new(start.to_vec())),
            Box::new(output),
            Err(refusal),
        );
        let mut done = Vec::new();
        said.read_to_end(&mut done).expect("the study's answer");
        match vike_user_research::file::host::finished(&done[14..]) {
            Err(study) => study.to_string(),
            Ok(_) => panic!("a study that could not load finished"),
        }
    }

    /// A refused load reaches a backtest or a study with exactly ONE id: this child hands the loader's bare words
    /// on (no id), and the backtest's carrier, the one surface that shows them, adds its own `error [<id>]: ` once;
    /// a study's path adds none, so its loader words stay bare. A jail's refusal is handed on as it came, its own
    /// id kept, and both show that one, once.
    #[test]
    fn a_refused_load_reaches_a_backtest_with_one_id() {
        let shown = |handed: CarriedRefusal| {
            let refusal =
                vike_backtest::run::refusals::RefusalBacktestProfile::StrategyFileLoadRefused {
                    refusal: handed,
                };
            let shown = vike_backtest::HarnessError::from(refusal).message();
            assert_eq!(shown.matches("error [").count(), 1, "ONE id: {shown}");
            shown
        };
        let missing = Path::new("/no/such/builds/sdk-dev/0123abcd/artifact.so");
        let handed = load_for_run(&Ok(()), missing).map(drop).expect_err("nothing to load");
        assert_eq!(
            vike_utility::errors::Declared::declared_id(&handed),
            None,
            "the loader's words: {handed}"
        );
        let loader = shown(handed);
        assert!(
            loader.starts_with(
                "error [profile.strategy.file.load_refused]: your Rust strategy's build was not found"
            ),
            "{loader}"
        );
        let unjailed = RefusalSandbox::Unjailed { why: "x".to_string() };
        let jail = load_for_run(&Err(unjailed.carried()), missing).map(drop);
        assert_eq!(jail, Err(unjailed.carried()));
        assert_eq!(
            shown(unjailed.carried()),
            "error [strategy.sandbox.unjailed]: no jail, so no strategy: x"
        );
        let study = study_refused(unjailed.carried());
        assert_eq!(study.matches("error [").count(), 1, "ONE id: {study}");
        assert_eq!(
            study,
            "study: the study file could not be loaded: error [strategy.sandbox.unjailed]: no jail, so no \
             strategy: x"
        );
        assert_eq!(
            study_refused("the loader's words".into()),
            "study: the study file could not be loaded: the loader's words"
        );
    }
}
