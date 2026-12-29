//! The backtest verb's SEVERAL artifacts, end to end (decision 0281: a Rust strategy file runs sandboxed with its whole
//! backtest, so a portfolio's `.rs` mounts load in ONE child). A real child of this binary runs the crate's real verb
//! (`vike_strategy_sandbox::run`, `strategy-sandbox backtest <builds> <artifact>...`), jail and all, and proven here:
//!
//! - every artifact it is named is loaded, and its serve function is handed one build per artifact, in argv order,
//!   each of which builds a strategy for the simulator and one for the live core;
//! - a built form-A file backtests on the live core (`run.events = "core"`, and on both engines at once under
//!   `"both"`, which names no difference) as on the simulator, served by the
//!   backtesthub's own half (`serve_child`) to this process playing the hub: round trips, closed-trade rows (run-up
//!   and drawdown included) and final equity bit for bit, each trip's excursions the shared law's in both engines (the series and
//!   the round trip `crates/vike-backtest/tests/events_core.rs` holds the core to, shared by `#[path]`), and a file
//!   whose `create` hands back no strategy is refused on the core in the live verb's words, naming the file, never run idle;
//! - inside that jail a file BESIDE them that it was not named cannot be read, at the path the child names, which
//!   this unjailed parent then reads (the positive control: a wrong path cannot pass);
//! - an artifact path that is a symbolic link (here to a stand-in `vike.db` outside the builds directory) refuses
//!   the whole run by name: nothing loads (`crates/vike-strategy-sandbox/src/lib.rs`'s "The artifact grant");
//! - a serve that FAILS over a shared region (the protocol on a socket on its stdin) ends: its protocol ends and it
//!   exits within a bound, never waiting for an end of input no close of its output brings
//!   (`crates/vike-strategy-sandbox/src/lib.rs`'s module doc, step 5);
//! - the builder's cache hit runs no code of the artifact it serves: a file whose initializer (`.init_array`)
//!   writes a marker is built, then served from cache, and the marker is absent; loading it here writes it (the
//!   positive control: the initializer works);
//! - a strategy file's raw system calls that reach past the process (an `fcntl` owner or signal on its pipe, System V
//!   IPC, POSIX queues, `bpf`, `perf_event_open`, `userfaultfd`, `unshare`, `setns`, `ptrace`, `process_vm_*`, the
//!   key calls), calls on no list of the jail (`io_uring_setup`, `name_to_handle_at`, `memfd_secret`, `pkey_alloc`)
//!   and a `clone` without `CLONE_THREAD` (a fork, refused AT the `clone`), made by its initializer as the run loads
//!   it, each answer `EPERM` in the jail: the allow-list's answer to a call it does not hold. A `clone` WITH
//!   `CLONE_THREAD` passes the filter to the kernel's own `EINVAL`, and `clone3` answers `ENOSYS` (so glibc falls back
//!   to `clone`). Loaded unjailed by a child of this binary (the control), the same calls get the kernel's own
//!   answer (in a container, its seccomp profile's, which is printed, not judged: the product image's run flags were
//!   checked this way on 2026-12-14). Its owner calls aimed at THIS process (the pipe's owner, its process group, `SIGKILL` as the signal,
//!   `O_ASYNC`) are refused too, so this process writing to that pipe afterwards lives;
//! - the descriptor ceiling (`vike_sandbox::OPEN_FILES`) holds eight artifacts, MEASURED: the fewest descriptors under
//!   which a jailed process (the real policy over the eight, the protocol's descriptor held as the verb holds it) loads
//!   all of them, and how many the real verb still holds open once they are loaded. Printed as `MEASURE fd ...` lines.
//!
//! The eight are COPIES of one built file under eight names: each is its own inode, so the dynamic loader opens, maps
//! and closes each apart, as it would eight files built from eight texts; one build keeps the run cheap.
//!
//! `harness = false`: this binary is ALSO the child (the verb, `--fd-floor <n> <artifact>...` for the measure,
//! `--raw-calls-control <artifact>` for the control, `--fails-to-answer backtest <builds>` for the failing serve and
//! `--serves-backtest backtest <builds> <artifact>` for the backtesthub's own),
//! which the jail requires to start with one thread and no descriptor above stderr, as no libtest harness does.

use std::process::ExitCode;

const NAME: &str = "backtest_child";

#[cfg(target_os = "linux")]
#[path = "../../vike-backtest/tests/events_core/kit.rs"]
mod kit;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "linux")]
    {
        if let Some(code) = linux::as_child(&args) {
            return code;
        }
    }
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "linux")]
    return linux::main();
    #[cfg(not(target_os = "linux"))]
    {
        println!("SKIP: a Rust strategy file runs only on Linux");
        ExitCode::SUCCESS
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::OsString;
    use std::io::{BufRead as _, BufReader, Read as _, Write};
    use std::os::fd::AsFd as _;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    use vike_analytics::excursions::mae_mfe;
    use vike_analytics::results::TradingResults;
    use vike_backtesthub::strategy_sandbox::{relay_over, serve_child};
    use vike_backtesthub::studio_run::StrategyFileBuilds;
    use vike_backtesthub_client::proto::{Request, Response};
    use vike_backtesthub_client::report::ReportKindWire;
    use vike_data::{HistoryStore, HistoryStoreMemory};
    use vike_hub_protocol::catalog_id::number_of;
    use vike_hub_protocol::refusal::HubRefusal;
    use vike_marketdata::interval::{BarInterval, TimeUnit};
    use vike_model::{SeriesOrigin, Trade, Venue};
    use vike_strategy_builder::render;
    use vike_utility::errors::CarriedRefusal;

    use crate::kit::{HOUR, SEED, START, lcg_bars, trade_bits};

    /// The build this binary states, as its own child.
    const BUILD: &str = "backtest_child";
    /// The measure's child: `--fd-floor <open files> <artifact>...`.
    const FD_FLOOR: &str = "--fd-floor";
    /// The real verb whose serve fails with nothing written: `--fails-to-answer backtest <builds>`.
    const FAILS_TO_ANSWER: &str = "--fails-to-answer";
    /// The real verb with the backtesthub's own serve (`serve_child`), as `vike-backend` hands it:
    /// `--serves-backtest backtest <builds> <artifact>`.
    const SERVES_BACKTEST: &str = "--serves-backtest";
    /// The artifact name a child is never handed, though it sits beside the ones it is: the read that must be refused.
    const UNLISTED: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    /// The SDK folder and build folder every copy sits in.
    const FOLDER: &str = "sdk-dev/0123abcd";

    /// A strategy file that does nothing: what is measured is its loading.
    const IDLE: &str = r#"
use vike_model::params::Params;
use vike_model::{OrderBroker, Strategy};

pub struct Idle;

impl<B: OrderBroker> Strategy<B> for Idle {}

pub fn events<B: OrderBroker + 'static>(_params: &Params) -> Box<dyn Strategy<B> + Send> {
    Box::new(Idle)
}
"#;

    /// The idle file with an initializer that writes the marker at `{MARKER}`: what a builder that `dlopen`s
    /// a cache hit would run.
    const MARKS_ON_LOAD: &str = r#"
use vike_model::params::Params;
use vike_model::{OrderBroker, Strategy};

pub struct Idle;

impl<B: OrderBroker> Strategy<B> for Idle {}

pub fn events<B: OrderBroker + 'static>(_params: &Params) -> Box<dyn Strategy<B> + Send> {
    Box::new(Idle)
}

#[used]
#[unsafe(link_section = ".init_array")]
static MARK_ON_LOAD: extern "C" fn() = mark_on_load;

extern "C" fn mark_on_load() {
    let _ = std::fs::write("{MARKER}", b"the initializer ran");
}
"#;

    /// The control's child: `--raw-calls-control <artifact>`, the raw-calls file loaded unjailed.
    const RAW_CALLS_CONTROL: &str = "--raw-calls-control";

    /// The calls [`RAW_CALLS`] tries that the jail must refuse (`EPERM`, os error 1). Each is made with arguments the
    /// kernel itself answers otherwise (it succeeds, or `EINVAL`, `EBADF`, `EFAULT`, `ESRCH`, …), so the control tells
    /// the jail's refusal from the box's.
    const RAW_REFUSED: [&str; 33] = [
        "fcntl_setown",
        "fcntl_setown_ex",
        "fcntl_setsig",
        "shmget",
        "shmat",
        "shmctl",
        "shmdt",
        "msgget",
        "msgsnd",
        "msgrcv",
        "msgctl",
        "semget",
        "semop",
        "semtimedop",
        "semctl",
        "mq_open",
        "mq_unlink",
        "bpf",
        "perf_event_open",
        "userfaultfd",
        "unshare",
        "setns",
        "ptrace",
        "process_vm_readv",
        "process_vm_writev",
        "keyctl",
        "add_key",
        "request_key",
        "io_uring_setup",
        "name_to_handle_at",
        "memfd_secret",
        "pkey_alloc",
        "clone_process",
    ];

    /// The calls of [`RAW_REFUSED`] a box may itself refuse with `EPERM` (`unprivileged_bpf_disabled`,
    /// `io_uring_disabled`, an LSM's hook) or `EACCES` (`perf_event_paranoid` above 2): their control is printed, not
    /// judged.
    const BOX_MAY_REFUSE: [&str; 3] = ["perf_event_open", "bpf", "io_uring_setup"];

    /// A strategy file whose initializer (`.init_array`, run as the file loads) makes raw system calls and says each
    /// answer on stderr, `<phase> <call> allowed|refused: <error>`. The phase is `control` when the process's argv
    /// names [`RAW_CALLS_CONTROL`] (argv is in memory: reading it opens nothing), `jailed` otherwise. Jailed, it then
    /// aims the three owner calls at its PARENT (`SIGKILL` as the signal), sets `O_ASYNC` on its stdin pipe, says
    /// `armed` and reads one line from that pipe: were an owner call let through, the parent's write would kill it.
    /// The parent's pid and process group are written into the text (`{PARENT}`, `{GROUP}`) before it is built: the
    /// jail refuses `getppid` and `getpgid`, which no strategy process was measured making.
    /// Whatever the control makes (an IPC object, a queue, a pipe owner) it undoes at once.
    ///
    /// shortcut: x86_64 system call numbers only, the lanes' and the boxes' architecture; another one skips the check.
    const RAW_CALLS: &str = r#"
use vike_model::params::Params;
use vike_model::{OrderBroker, Strategy};

pub struct Idle;

impl<B: OrderBroker> Strategy<B> for Idle {}

pub fn events<B: OrderBroker + 'static>(_params: &Params) -> Box<dyn Strategy<B> + Send> {
    Box::new(Idle)
}

unsafe extern "C" {
    fn syscall(number: i64, ...) -> i64;
}

const FCNTL: i64 = 72;
const CLOSE: i64 = 3;
const PARENT: i64 = {PARENT};
const GROUP: i64 = {GROUP};
const SHMCTL: i64 = 31;
const MSGCTL: i64 = 71;
const SEMCTL: i64 = 66;
const PKEY_FREE: i64 = 331;
const CLONE: i64 = 56;
const CLONE_SIGHAND: i64 = 0x800;
const CLONE_THREAD: i64 = 0x10000;

fn call(number: i64, a: [i64; 6]) -> Result<i64, std::io::Error> {
    let r = unsafe { syscall(number, a[0], a[1], a[2], a[3], a[4], a[5]) };
    if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(r) }
}

fn say(phase: &str, name: &str, r: &Result<i64, std::io::Error>) {
    match r {
        Ok(_) => eprintln!("{phase} {name} allowed"),
        Err(e) => eprintln!("{phase} {name} refused: {e}"),
    }
}

#[used]
#[unsafe(link_section = ".init_array")]
static PROBE_ON_LOAD: extern "C" fn() = probe_on_load;

extern "C" fn probe_on_load() {
    let phase = if std::env::args().any(|a| a == "--raw-calls-control") { "control" } else { "jailed" };
    let me = i64::from(std::process::id());
    let owner = [1i32, me as i32]; // F_OWNER_PID, this process
    let queue = format!("vike-raw-calls-{me}\0");
    let q = queue.as_ptr() as i64;
    let calls: &[(&str, i64, [i64; 6])] = &[
        ("fcntl_getfl", FCNTL, [0, 3, 0, 0, 0, 0]),
        ("fcntl_setown", FCNTL, [0, 8, me, 0, 0, 0]),
        ("fcntl_setown_ex", FCNTL, [0, 15, owner.as_ptr() as i64, 0, 0, 0]),
        ("fcntl_setsig", FCNTL, [0, 10, 0, 0, 0, 0]),
        ("shmget", 29, [0, 4096, 0o1600, 0, 0, 0]),
        ("shmat", 30, [-1, 0, 0, 0, 0, 0]),
        ("shmctl", SHMCTL, [-1, 0, 0, 0, 0, 0]),
        ("shmdt", 67, [0; 6]),
        ("msgget", 68, [0, 0o1600, 0, 0, 0, 0]),
        ("msgsnd", 69, [-1, 0, 0, 0, 0, 0]),
        ("msgrcv", 70, [-1, 0, 0, 0, 0, 0]),
        ("msgctl", MSGCTL, [-1, 0, 0, 0, 0, 0]),
        ("semget", 64, [0, 1, 0o1600, 0, 0, 0]),
        ("semop", 65, [-1, 0, 0, 0, 0, 0]),
        ("semtimedop", 220, [-1, 0, 0, 0, 0, 0]),
        ("semctl", SEMCTL, [-1, 0, 0, 0, 0, 0]),
        ("mq_open", 240, [q, 0o102, 0o600, 0, 0, 0]),
        ("mq_unlink", 241, [q, 0, 0, 0, 0, 0]),
        ("bpf", 321, [0; 6]),
        ("perf_event_open", 298, [0, 0, -1, -1, 0, 0]),
        // `UFFD_USER_MODE_ONLY` (1), so `vm.unprivileged_userfaultfd` 0 lets it through to the flags' `EINVAL`.
        ("userfaultfd", 323, [1 << 30 | 1, 0, 0, 0, 0, 0]),
        ("unshare", 272, [-1, 0, 0, 0, 0, 0]),
        ("setns", 308, [-1, 0, 0, 0, 0, 0]),
        ("ptrace", 101, [-1, 0, 0, 0, 0, 0]),
        ("process_vm_readv", 310, [me, 0, 0, 0, 0, 1]),
        ("process_vm_writev", 311, [me, 0, 0, 0, 0, 1]),
        ("keyctl", 250, [-1, 0, 0, 0, 0, 0]),
        ("add_key", 248, [0; 6]),
        ("request_key", 249, [0; 6]),
        ("io_uring_setup", 425, [1, 0, 0, 0, 0, 0]),
        ("name_to_handle_at", 303, [-100, 0, 0, 0, 0, 0]),
        ("memfd_secret", 447, [0; 6]),
        ("pkey_alloc", 330, [0; 6]),
        // Without `CLONE_VM` the kernel answers `EINVAL` before it copies anything: nothing is ever forked.
        ("clone_process", CLONE, [CLONE_SIGHAND, 0, 0, 0, 0, 0]),
        // Without `CLONE_SIGHAND`, the same: the filter lets a thread's `clone` through to that answer.
        ("clone_thread", CLONE, [CLONE_THREAD, 0, 0, 0, 0, 0]),
        ("clone3", 435, [0; 6]),
    ];
    for (name, number, args) in calls {
        let r = call(*number, *args);
        say(phase, name, &r);
        if let Ok(made) = r {
            let _ = match *name {
                "fcntl_setown" | "fcntl_setown_ex" => call(FCNTL, [0, 8, 0, 0, 0, 0]),
                "shmget" => call(SHMCTL, [made, 0, 0, 0, 0, 0]),
                "msgget" => call(MSGCTL, [made, 0, 0, 0, 0, 0]),
                "semget" => call(SEMCTL, [made, 0, 0, 0, 0, 0]),
                "mq_open" | "memfd_secret" => call(CLOSE, [made, 0, 0, 0, 0, 0]),
                "pkey_alloc" => call(PKEY_FREE, [made, 0, 0, 0, 0, 0]),
                _ => Ok(0),
            };
        }
    }
    if phase == "jailed" {
        say(phase, "fcntl_setown_parent", &call(FCNTL, [0, 8, PARENT, 0, 0, 0]));
        say(phase, "fcntl_setown_parent_group", &call(FCNTL, [0, 8, -GROUP, 0, 0, 0]));
        say(phase, "fcntl_setsig_kill", &call(FCNTL, [0, 10, 9, 0, 0, 0]));
        say(phase, "fcntl_async", &call(FCNTL, [0, 4, 0o20000, 0, 0, 0]));
        eprintln!("armed");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        eprintln!("woken");
    }
}
"#;

    /// The loaded study file `vike_strategy_sandbox::StudyServe` hands its serve function.
    type LoadedStudy = (
        Box<dyn Fn(&[u8], &(dyn Fn(&[u8]) -> Vec<u8> + Sync)) -> Vec<u8> + Send + Sync>,
        std::sync::Arc<dyn Fn(&[u8]) -> Vec<u8> + Send + Sync>,
    );

    /// This binary started as one of its children: the real verb, or the measure's child.
    pub fn as_child(args: &[String]) -> Option<ExitCode> {
        match args.first().map(String::as_str) {
            Some("strategy-sandbox") => {
                Some(vike_strategy_sandbox::run(&args[1..], report_builds, no_study, BUILD))
            }
            Some(FAILS_TO_ANSWER) => {
                Some(vike_strategy_sandbox::run(&args[1..], fails_to_answer, no_study, BUILD))
            }
            Some(SERVES_BACKTEST) => {
                Some(vike_strategy_sandbox::run(&args[1..], serve_child, no_study, BUILD))
            }
            Some(FD_FLOOR) => Some(fd_floor(&args[1..])),
            Some(RAW_CALLS_CONTROL) => Some(raw_calls_control(&args[1..])),
            _ => None,
        }
    }

    pub fn main() -> ExitCode {
        // This binary plays the hub: the boot's step 0 first, so no descriptor it inherited (CI's runner hands it
        // pipes) reaches the strategy process, which would refuse it.
        let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
        if let Err(why) = vike_sandbox::probe() {
            println!("SKIP: this box cannot apply the jail ({why}); nothing to prove here");
            return ExitCode::SUCCESS;
        }
        let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        // The live child's build folder: its template's dependencies are compiled there already.
        let strategy_files = tmp.join("live-child-strategy-files");
        let built = build(&strategy_files, IDLE, "other/idle.rs");
        let builds = tmp.join("backtest-child-builds");
        let _ = std::fs::remove_dir_all(&builds);
        std::fs::create_dir_all(builds.join(FOLDER)).expect("the builds folder");
        let names: Vec<String> =
            (0..8).map(|i| format!("{FOLDER}/{}.so", format!("{i:x}").repeat(64))).collect();
        let unlisted = format!("{FOLDER}/{UNLISTED}.so");
        for name in names.iter().chain([&unlisted]) {
            std::fs::copy(&built, builds.join(name)).unwrap_or_else(|e| panic!("copy {name}: {e}"));
        }
        a_failed_serve_over_a_shared_region_ends(&builds);
        for count in [1, 8] {
            let line = verb(&builds, &names[..count]);
            let expected = format!("handed={count} built={count} unlisted_read=false ");
            assert!(line.starts_with(&expected), "{count} artifact(s): {line}");
            let unlisted =
                line.split(" unlisted_path=").nth(1).and_then(|rest| rest.split(' ').next());
            assert!(
                unlisted.is_some_and(|path| std::fs::read(path).is_ok()),
                "the positive control: the path the jailed child could not read reads here: {line}"
            );
            let open = line.split("open=").nth(1).and_then(|rest| rest.split(' ').next());
            let ceiling = vike_sandbox::OPEN_FILES;
            let loads = |open_files: &u64| floor_child(*open_files, &builds, &names[..count]);
            let floor = (1..=ceiling).find(loads).unwrap_or_else(|| {
                panic!("{count} artifact(s) do not load under {ceiling} descriptors")
            });
            println!(
                "MEASURE fd: {count} artifact(s) load under RLIMIT_NOFILE >= {floor} (ceiling {ceiling}); \
                 the verb holds {} open once they are loaded",
                open.unwrap_or("?")
            );
        }
        a_link_in_the_list_refuses_the_run(&builds, &names[0]);
        a_files_raw_calls_are_refused_in_the_jail(&builds, &strategy_files);
        a_cache_hit_runs_no_initializer(&strategy_files);
        a_built_file_backtests_on_the_core_as_on_the_simulator(&builds, &strategy_files);
        a_file_that_creates_nothing_is_refused_on_the_core(&builds, &strategy_files);
        println!("{}: ok", super::NAME);
        ExitCode::SUCCESS
    }

    /// The real verb named a built artifact and a symbolic link beside it to a stand-in `vike.db` OUTSIDE the
    /// builds directory: the jail refuses the run, naming the link, and nothing loads.
    fn a_link_in_the_list_refuses_the_run(builds: &Path, good: &str) {
        let secret = builds.with_file_name("backtest-child-vike.db");
        std::fs::write(&secret, b"pretend-credential").expect("the stand-in secret");
        let link = format!("{FOLDER}/{}.so", "e".repeat(64));
        let _ = std::fs::remove_file(builds.join(&link));
        std::os::unix::fs::symlink(&secret, builds.join(&link)).expect("the link");
        let line = verb(builds, &[good.to_string(), link.clone()]);
        assert!(line.starts_with("handed=2 built=0 "), "a link in the list loads nothing: {line}");
        assert!(
            line.contains(&format!("the artifact {link} under ")) && line.contains(" is refused: "),
            "the refusal names the link: {line}"
        );
    }

    /// **A serve that fails over a SHARED region ends** (`crates/vike-strategy-sandbox/src/lib.rs`'s module doc, step 5):
    /// the real verb started sharing a region as a backtest hub that shares memory starts it (the protocol on a socket on
    /// its stdin, the region on its stdout), its serve failing with nothing written. The protocol ends within the bound,
    /// this side holding its end open, and the verb exits with the serve's code. Before, the verb waited for the end of
    /// its input on that socket, which nothing closed, while a hub waited for its answer: both forever.
    fn a_failed_serve_over_a_shared_region_ends(builds: &Path) {
        let me = std::env::current_exe().expect("this binary's path");
        let region = vike_sandbox::region::SharedRegion::create(1 << 20).expect("a region");
        let args = [FAILS_TO_ANSWER, "backtest"]
            .into_iter()
            .map(OsString::from)
            .chain([builds.as_os_str().to_owned()]);
        let (mut child, socket) =
            vike_sandbox::region::spawn_backtest_process_sharing(&me, args, &region)
                .expect("spawn the verb");
        let bound = Duration::from_secs(60);
        socket.set_read_timeout(Some(bound)).expect("the bound");
        let mut said = Vec::new();
        let ended = (&socket).read_to_end(&mut said);
        assert!(ended.is_ok() && said.is_empty(), "the protocol did not end: {ended:?} {said:?}");
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().expect("the verb's status") {
                break status;
            }
            assert!(started.elapsed() < bound, "the verb did not exit");
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut why = String::new();
        child
            .stderr
            .take()
            .expect("the verb's stderr")
            .read_to_string(&mut why)
            .expect("its words");
        assert_eq!(status.code(), Some(3), "the serve's own code: {why}");
        assert!(why.contains("served over a region: true"), "the serve was handed none: {why}");
        println!("ok: a serve that fails over a shared region ends, its protocol and its process");
    }

    /// [`RAW_CALLS`] built by the real builder: loaded unjailed by a child of this binary (the control), then run by the
    /// real verb under `builds`, its initializer making every call inside the jail. Each of [`RAW_REFUSED`] answers
    /// `EPERM` jailed and something else unjailed; `fcntl(F_GETFL)` passes both, so `fcntl` itself stays open, and so
    /// does a thread's `clone` (the kernel's `EINVAL` both ways); `clone3` answers `ENOSYS` jailed. Jailed,
    /// the file aims the owner calls at this process and waits on its stdin pipe; this process then writes to that
    /// pipe and lives, and the run loads and finishes.
    fn a_files_raw_calls_are_refused_in_the_jail(builds: &Path, strategy_files: &Path) {
        if !cfg!(target_arch = "x86_64") {
            println!("SKIP: the raw-calls file names x86_64 system call numbers");
            return;
        }
        // This process's process group: `/proc/self/stat`'s fields after the command name are its state, its
        // parent and then its group.
        let stat = std::fs::read_to_string("/proc/self/stat").expect("this process's stat");
        let after_name = stat.rsplit_once(')').expect("a stat line").1;
        let group = after_name.split_whitespace().nth(2).expect("its process group");
        let text = RAW_CALLS
            .replace("{PARENT}", &std::process::id().to_string())
            .replace("{GROUP}", group);
        let built = build(strategy_files, &text, "other/raw_calls.rs");
        let name = format!("{FOLDER}/{}.so", "d".repeat(64));
        std::fs::copy(&built, builds.join(&name)).expect("place the raw-calls file");
        let me = std::env::current_exe().expect("this binary's path");
        let control = std::process::Command::new(&me)
            .arg(RAW_CALLS_CONTROL)
            .arg(&built)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("the control");
        let control_said = String::from_utf8_lossy(&control.stderr).into_owned();
        assert!(control.status.success(), "the control did not load the file: {control_said}");

        let args = ["strategy-sandbox", "backtest"]
            .into_iter()
            .map(OsString::from)
            .chain([builds.as_os_str().to_owned(), OsString::from(&name)]);
        let mut child = vike_sandbox::spawn_backtest_process(&me, args).expect("spawn the verb");
        let mut said = BufReader::new(child.stderr.take().expect("the verb's stderr"));
        let mut jailed = String::new();
        while !jailed.lines().any(|line| line == "armed") {
            let read = said.read_line(&mut jailed).expect("the verb's stderr");
            assert!(read > 0, "the file ended before it armed: {jailed}");
        }
        // Had an owner call passed, this write would signal THIS process.
        child.stdin.take().expect("the verb's stdin").write_all(b"go\n").expect("wake the file");
        said.read_to_string(&mut jailed).expect("the rest of the verb's stderr");
        let out = child.wait_with_output().expect("the verb ends");
        let line = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "the verb failed ({:?}): {line} {jailed}", out.status);
        assert!(
            line.starts_with("handed=1 built=1 "),
            "the raw-calls file loads and builds: {line}"
        );
        assert!(jailed.lines().any(|l| l == "woken"), "the file was not woken: {jailed}");

        let verdict = |report: &str, phase: &str, call: &str| {
            let prefix = format!("{phase} {call} ");
            report
                .lines()
                .find_map(|l| l.strip_prefix(&prefix))
                .unwrap_or_else(|| panic!("no `{phase} {call}` line: {report}"))
                .to_string()
        };
        // x86_64's numbers, as the file's calls are.
        const EPERM: i32 = 1;
        const EINVAL: i32 = 22;
        const ENOSYS: i32 = 38;
        let errno =
            |v: &str, n: i32| v.starts_with("refused") && v.ends_with(&format!("(os error {n})"));
        let eperm = |v: &str| errno(v, EPERM);
        // A container's own seccomp profile (Docker's default answers `EPERM`, and `ENOSYS` for `clone3`) already
        // filters this process and the control it starts: there a control's refusal is the box's, printed, not judged.
        let outer = outer_filter();
        if outer {
            println!(
                "MEASURE raw calls: this process runs under a seccomp filter of the box's (a container's)"
            );
        }
        for call in RAW_REFUSED {
            let (unjailed, inside) =
                (verdict(&control_said, "control", call), verdict(&jailed, "jailed", call));
            println!("MEASURE raw call {call}: unjailed {unjailed}; jailed {inside}");
            assert!(eperm(&inside), "jailed, {call} was not refused by the filter: {inside}");
            assert!(
                outer || BOX_MAY_REFUSE.contains(&call) || !eperm(&unjailed),
                "unjailed, {call} is refused as the jail refuses it, so the jail's refusal proves nothing"
            );
        }
        for call in ["fcntl_setown_parent", "fcntl_setown_parent_group", "fcntl_setsig_kill"] {
            let inside = verdict(&jailed, "jailed", call);
            assert!(eperm(&inside), "jailed, {call} was not refused: {inside}");
        }
        for (report, phase) in [(&control_said, "control"), (&jailed, "jailed")] {
            let thread = verdict(report, phase, "clone_thread");
            assert!(
                errno(&thread, EINVAL),
                "{phase}: a thread's clone reaches the kernel: {thread}"
            );
        }
        let (unjailed, inside) =
            (verdict(&control_said, "control", "clone3"), verdict(&jailed, "jailed", "clone3"));
        println!("MEASURE raw call clone3: unjailed {unjailed}; jailed {inside}");
        assert!(errno(&inside, ENOSYS), "jailed, clone3 must answer ENOSYS: {inside}");
        assert!(outer || !errno(&unjailed, ENOSYS), "unjailed, the kernel has clone3: {unjailed}");
        for (report, phase) in [(&control_said, "control"), (&jailed, "jailed")] {
            assert_eq!(verdict(report, phase, "fcntl_getfl"), "allowed", "{phase}: fcntl itself");
        }
        assert_eq!(verdict(&jailed, "jailed", "fcntl_async"), "allowed", "O_ASYNC with no owner");
        println!(
            "ok: a strategy file's raw calls past its process are refused in the jail; the parent lives"
        );
    }

    /// Whether this process already runs under a seccomp filter it did not install (`Seccomp:` 2 in its status): a
    /// container's profile, which every child it starts inherits.
    fn outer_filter() -> bool {
        let status = std::fs::read_to_string("/proc/self/status").expect("this process's status");
        status
            .lines()
            .any(|l| l.starts_with("Seccomp:") && l.split_whitespace().nth(1) != Some("0"))
    }

    /// The control of [`a_files_raw_calls_are_refused_in_the_jail`]: the file at `<artifact>` loaded HERE, unjailed,
    /// so its initializer makes every call where no jail refuses it.
    fn raw_calls_control(args: &[String]) -> ExitCode {
        let Some(artifact) = args.first() else {
            return ExitCode::from(2);
        };
        match vike_rust_strategy::loader::load(Path::new(artifact)) {
            Ok(_) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{artifact}: {e}");
                ExitCode::from(1)
            }
        }
    }

    /// The builder's cache hit runs no code of the artifact it serves (`vike_strategy_builder`'s `render`
    /// reads its compatibility record): a file whose initializer writes a marker, built and then served from
    /// the cache, leaves no marker; loaded here, it writes one.
    fn a_cache_hit_runs_no_initializer(strategy_files: &Path) {
        let marker = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("initializer-ran-marker");
        let text = MARKS_ON_LOAD.replace("{MARKER}", &marker.display().to_string());
        let _ = std::fs::remove_file(&marker);
        let built = build(strategy_files, &text, "other/marks_on_load.rs");
        let served = build(strategy_files, &text, "other/marks_on_load.rs");
        assert_eq!(served, built, "the second build of one text is a cache hit");
        assert!(!marker.exists(), "the builder ran the initializer of the artifact it served");
        vike_rust_strategy::loader::load(&served).expect("the marked file loads");
        assert!(marker.exists(), "the positive control: loading the file runs its initializer");
    }

    /// The form-A file (`pub fn events(params)`, `vike-tactics`) the core is held to: the shipped EMA cross, which
    /// `crates/vike-backtest/tests/events_core.rs` holds to the simulator through a stand-in.
    const FORM_A: &str = "trend/backtest_single_ema_cross.rs";
    /// Its run's bars: [`RUN_BARS`] hourly ones from [`START`].
    const RUN_BARS: usize = 5_000;
    /// A form-A file whose rule panics as it is built: `create` hands back no strategy.
    const CREATES_NOTHING: &str = r#"//! ```toml
//! [strategy]
//!
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 10 }
//! ```

use vike_model::params::Params;
use vike_tactics::Rule;

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    panic!("this rule builds nothing")
}
"#;

    /// **A built file backtests on the core as on the simulator**: [`FORM_A`] built by the real builder and run by the
    /// real verb with the backtesthub's own serve (`serve_child`, jail and all, as `vike-backend` hands it), once with
    /// `run.events = "simulator"`, once with `"core"` (the file hosted on the history core's own broker,
    /// `src/thread_slot.rs`'s `StrategyThreadSlot`) and once with `"both"` (the two instances of the one
    /// loaded file, the simulator's and the core's, run together: the run names no difference, and its answer is the
    /// core's record, which here equals the simulator's round trips and final equity bit for bit), each answered to
    /// this process playing the hub
    /// (`relay_over`) from one store. Its round trips (its fills, folded: when, which side, how much, at what prices
    /// and commissions) and its closed-trade rows (run-up, drawdown and bar count included) are the simulator's, bit for bit:
    /// the core's record reads them off the run's bars (the module doc of
    /// `crates/vike-backtest/src/run/core_route/record.rs`). So are each trip's excursions: both engines measure
    /// them by the shared law (`vike_analytics::excursions::mae_mfe`, held here over the run's bars too), a
    /// non-negative fraction each. The final equity is the simulator's too. The positive control: the same profile with a law the core does not carry
    /// (`exchange.cash_gate`) is refused by its key, which only the core's arm of the child's run does
    /// (`crates/vike-backtest/src/run/core_route.rs`'s `run_on_core`), so `"core"` reached the core.
    fn a_built_file_backtests_on_the_core_as_on_the_simulator(
        builds: &Path,
        strategy_files: &Path,
    ) {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = std::fs::read_to_string(workspace.join("strategies").join(FORM_A))
            .expect("the shipped file");
        let name = placed(builds, strategy_files, &text, FORM_A, "c");
        let store = store_of(RUN_BARS);
        let run = |events: &str, tables: &str| {
            answer(builds, &name, &text, &store, &profile_of(FORM_A, events, tables))
        };
        let (sim, sim_trades) = report_of(run("simulator", ""));
        let (core, core_trades) = report_of(run("core", ""));
        // `"both"` builds the ONE loaded file twice, a simulator's and a core's, alive in the child together for the
        // whole run: each is its own instance, so the plain strategy's two runs agree, and the run says so in one line.
        let (both, both_trades) = report_of(run("both", ""));
        assert!(sim_trades.len() >= 11, "the simulator traded ({} round trips)", sim_trades.len());
        assert_eq!(trade_bits(&core_trades), trade_bits(&sim_trades), "the round trips");
        let (core_marks, sim_marks) = (row_excursions(&core), row_excursions(&sim));
        // The simulator measures its excursions by the shared law since #4645, the core's record always did: the two
        // engines' are one number, to the bit.
        assert_eq!(
            excursion_bits(&core_trades),
            excursion_bits(&sim_trades),
            "the round trips' excursions"
        );
        // And both are the shared law's over the run's bars (`vike_analytics::excursions::mae_mfe`), as they are,
        // sign and all: a positive fraction each.
        let bars = lcg_bars(RUN_BARS, SEED);
        let law: Vec<(u64, u64)> = core_trades
            .iter()
            .map(|t| {
                let (mae, mfe) = mae_mfe(t, &bars, Some(if t.is_long { 1 } else { -1 }));
                (mae.to_bits(), mfe.to_bits())
            })
            .collect();
        assert_eq!(excursion_bits(&core_trades), law, "the core's excursions are the shared law's");
        let positive = core_trades.iter().all(|t| t.mae >= 0.0 && t.mfe >= 0.0);
        assert!(positive, "the core's excursions are positive fractions");
        assert!(core_trades.iter().any(|t| t.mae > 0.0 && t.mfe > 0.0), "excursions are read");
        assert_eq!(core.n_trades, sim.n_trades, "the trade counts");
        let (sim_rows, core_rows) = (row_bits(&sim), row_bits(&core));
        assert!(!sim_rows.is_empty(), "the simulator closed trades");
        assert_eq!(core_rows, sim_rows, "the closed-trade rows");
        assert_eq!(core_marks, sim_marks, "each closed row's run-up, drawdown and bar count");
        assert_eq!(core.final_equity.to_bits(), sim.final_equity.to_bits(), "the final equity");
        let said = |results: &TradingResults, line: &str| {
            results.data_warnings.iter().filter(|w| w.words.contains(line)).count()
        };
        let agree = "the simulator and the core agree on everything compared";
        let differ = "the simulator and the core differ";
        assert_eq!(
            said(&both, agree),
            1,
            "`both` says the engines agree: {:?}",
            both.data_warnings
        );
        assert_eq!(said(&both, differ), 0, "`both` names no difference: {:?}", both.data_warnings);
        assert_eq!(said(&core, agree) + said(&sim, agree), 0, "the line is `both`'s alone");
        assert_eq!(trade_bits(&both_trades), trade_bits(&sim_trades), "`both`'s round trips");
        assert_eq!(
            both.final_equity.to_bits(),
            sim.final_equity.to_bits(),
            "`both`'s final equity"
        );
        let unbuilt = refused(run("core", "[exchange]\ncash_gate = true\n"));
        assert_eq!(number_of(&unbuilt.id), number_of("profile.run.events.core_key"), "{unbuilt:?}");
        assert!(unbuilt.text.contains("exchange.cash_gate"), "{unbuilt:?}");
        println!(
            "MEASURE core route: {} round trips and {} closed rows alike; final equity {} on the simulator, {} on the \
             core",
            sim_trades.len(),
            sim_rows.len(),
            sim.final_equity,
            core.final_equity
        );
        println!("ok: a built file backtests on the core as on the simulator");
    }

    /// **A file that creates no strategy is refused on the core**, in the live verb's words
    /// (`vike_strategy_sandbox::refusals::RefusalSandbox::NotCreated`), never run as an idle mount whose hooks answer
    /// reports the core route does not read: [`CREATES_NOTHING`], built by the real builder and run by the real verb.
    fn a_file_that_creates_nothing_is_refused_on_the_core(builds: &Path, strategy_files: &Path) {
        let file = "other/creates_nothing.rs";
        let name = placed(builds, strategy_files, CREATES_NOTHING, file, "b");
        let profile = profile_of(file, "core", "");
        let store = store_of(RUN_BARS);
        let refusal = refused(answer(builds, &name, CREATES_NOTHING, &store, &profile));
        let build_refused = number_of("profile.strategy.file.build_refused");
        assert_eq!(number_of(&refusal.id), build_refused, "{refusal:?}");
        let words = "did not build from its params and mount facts";
        assert!(refusal.text.contains(&format!("`{file}` {words}")), "{refusal:?}");
        println!("ok: a file that creates nothing is refused on the core");
    }

    /// `text` built by the real builder as `file`, placed under `builds` as the artifact named `digit` × 64: its name.
    fn placed(builds: &Path, strategy_files: &Path, text: &str, file: &str, digit: &str) -> String {
        let built = build(strategy_files, text, file);
        let name = format!("{FOLDER}/{}.so", digit.repeat(64));
        std::fs::copy(&built, builds.join(&name)).unwrap_or_else(|e| panic!("place {file}: {e}"));
        name
    }

    /// A store of `n` hourly bars of `BTCUSDT` on the user venue (`lcg_bars` on its first seed).
    fn store_of(n: usize) -> HistoryStoreMemory {
        let store = HistoryStoreMemory::new();
        let hourly = BarInterval::Time { count: 1, unit: TimeUnit::Hour };
        let venue = SeriesOrigin::venue(Venue::User);
        store.append_bars(venue, "BTCUSDT", hourly, &lcg_bars(n, SEED), None).expect("the bars");
        store
    }

    /// The run of `file` (1 unit an order) on `events` over [`RUN_BARS`] hourly bars of `BTCUSDT` from [`START`],
    /// keeping its trade list (the round trips this file compares) and `tables` appended.
    fn profile_of(file: &str, events: &str, tables: &str) -> String {
        format!(
            "name = \"core-route-file\"\n\n[data]\nvenue = \"user\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
             interval = \"1h\"\nfrom = \"{START}\"\nto = \"{to}\"\n\n[account]\ninitial_capital = 100000.0\n\
             margin_mode = \"Cross\"\n\n[report]\nclosed_trades_list = true\n\n[run]\nevents = \"{events}\"\n\n\
             [strategy]\nfile = \"{file}\"\n\
             [strategy.params]\nsize = {{ order_units = 1.0 }}\n{tables}",
            to = START + RUN_BARS as i64 * HOUR,
        )
    }

    /// The report's results and its round trips (the trade ledger the child sends up beside them).
    fn report_of(response: Response) -> (TradingResults, Vec<Trade>) {
        let report = match response {
            Response::Report(report) => report,
            other => panic!("no report: {other:?}"),
        };
        let ReportKindWire::Backtest(backtest) = report.kind else {
            panic!("not a backtest's report")
        };
        let trades = backtest.trade_ledger.map(|ledger| ledger.trades).unwrap_or_default();
        (backtest.results, trades)
    }

    /// The refusal the run answered.
    fn refused(response: Response) -> HubRefusal {
        match response {
            Response::Refused(refusal) => refusal,
            other => panic!("not refused: {other:?}"),
        }
    }

    /// `profile` run by the real verb over `name` under `builds` (the file's `text`), its history answered from
    /// `store`: the child's answer.
    fn answer(
        builds: &Path,
        name: &str,
        text: &str,
        store: &HistoryStoreMemory,
        profile: &str,
    ) -> Response {
        let me = std::env::current_exe().expect("this binary's path");
        let args = [SERVES_BACKTEST, "backtest"]
            .into_iter()
            .map(OsString::from)
            .chain([builds.as_os_str().to_owned(), OsString::from(name)]);
        let mut child = vike_sandbox::spawn_backtest_process(&me, args).expect("spawn the verb");
        let mut stderr = child.stderr.take().expect("the verb's stderr");
        let said = std::thread::spawn(move || {
            let mut said = String::new();
            let _ = stderr.read_to_string(&mut said);
            said
        });
        let mut to_child = child.stdin.take().expect("the verb's stdin");
        let mut from_child = child.stdout.take().expect("the verb's stdout");
        let request = Request::RunBacktest(profile.to_string());
        let relayed =
            relay_over(&mut to_child, &mut from_child, BUILD, &request, text, store, None);
        // The end of its input, which the verb waits for once it has answered.
        drop(to_child);
        let status = child.wait().expect("the verb ends");
        let said = said.join().expect("the verb's stderr");
        let (response, _, _) =
            relayed.unwrap_or_else(|why| panic!("the relay stopped: {why}\n{said}\n{profile}"));
        assert!(status.success(), "the verb failed ({status:?}): {said}\n{profile}");
        response
    }

    /// Each round trip's excursions (adverse, favourable) as it carries them, which the shared `trade_bits` leaves
    /// aside.
    fn excursion_bits(trades: &[Trade]) -> Vec<(u64, u64)> {
        trades.iter().map(|t| (t.mae.to_bits(), t.mfe.to_bits())).collect()
    }

    /// Each closed-trade row's run-up, drawdown and bar count, beside [`RowBits`] (a tuple of more than 12 implements
    /// no `PartialEq` or `Debug`).
    fn row_excursions(results: &TradingResults) -> Vec<(u64, u64, usize)> {
        let rows = results.closed_trades.as_ref().map_or(&[][..], |block| &block.trades[..]);
        rows.iter().map(|r| (r.runup.to_bits(), r.drawdown.to_bits(), r.bars)).collect()
    }

    /// A closed-trade row as the two engines must agree on it, beside [`row_excursions`].
    type RowBits = (String, String, i32, i64, u64, i64, u64, u64, u64, u64, u64);

    fn row_bits(results: &TradingResults) -> Vec<RowBits> {
        let rows = results.closed_trades.as_ref().map_or(&[][..], |block| &block.trades[..]);
        rows.iter()
            .map(|r| {
                (
                    r.symbol.clone(),
                    r.tag.clone(),
                    r.side,
                    r.entry_timestamp,
                    r.entry_price.to_bits(),
                    r.exit_timestamp,
                    r.exit_price.to_bits(),
                    r.qty.to_bits(),
                    r.net.to_bits(),
                    r.net_percent.to_bits(),
                    r.cum_net.to_bits(),
                )
            })
            .collect()
    }

    /// The real verb over `names` under `builds`: its one line.
    fn verb(builds: &Path, names: &[String]) -> String {
        let me = std::env::current_exe().expect("this binary's path");
        let args: Vec<OsString> = ["strategy-sandbox", "backtest"]
            .into_iter()
            .map(OsString::from)
            .chain([builds.as_os_str().to_owned()])
            .chain(names.iter().map(OsString::from))
            .collect();
        let out = vike_sandbox::spawn_backtest_process(&me, args)
            .expect("spawn the verb")
            .wait_with_output()
            .expect("the verb ends");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "the verb failed ({:?}): {said} {why}", out.status);
        said
    }

    /// Whether a jailed child of `open_files` descriptors loads every one of `names` under `builds`.
    fn floor_child(open_files: u64, builds: &Path, names: &[String]) -> bool {
        let me = std::env::current_exe().expect("this binary's path");
        let args: Vec<OsString> =
            [OsString::from(FD_FLOOR), OsString::from(open_files.to_string())]
                .into_iter()
                .chain([builds.as_os_str().to_owned()])
                .chain(names.iter().map(OsString::from))
                .collect();
        vike_sandbox::spawn_strategy_process(&me, args)
            .expect("spawn the measure")
            .wait_with_output()
            .expect("the measure ends")
            .status
            .success()
    }

    /// The file `text` (named `path` under `strategies/`) built by the real builder into `dir`: its artifact's path.
    fn build(dir: &Path, text: &str, path: &str) -> PathBuf {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let env = render::child_env(&std::env::vars().collect());
        render::build_strategy_file(
            text,
            path,
            dir,
            &workspace,
            &cargo,
            &env,
            render::Profile::of_this_binary(),
            &render::CargoHomePin::disabled(),
        )
        .unwrap_or_else(|e| panic!("the template must build {path}:\n{e}"))
    }

    /// The descriptors this process may still open: each a copy of stdin, held until the ceiling refuses one.
    fn free_descriptors() -> u64 {
        let mut held = Vec::new();
        while let Ok(fd) = std::io::stdin().as_fd().try_clone_to_owned() {
            held.push(fd);
        }
        held.len() as u64
    }

    /// The serve function the verb hands what it loaded, INSIDE the jail: one line on the protocol's output, how many
    /// builds it was handed, how many loaded and built a strategy for the simulator and one for the live core, whether
    /// the unlisted file beside them read (and its path, for the parent's positive control), and how many descriptors
    /// are open.
    fn report_builds(
        _input: Box<dyn std::io::Read + Send>,
        mut output: Box<dyn Write + Send>,
        _region: Option<std::fs::File>,
        _identity: &str,
        builds: Vec<(Result<StrategyFileBuilds, CarriedRefusal>, Option<u32>)>,
    ) -> ExitCode {
        // The vector export is handed for every file, and these files state none: asked, each says so.
        let both = |(sim, core, vector): &StrategyFileBuilds| {
            sim("", "{}").is_ok()
                && core.as_ref().is_some_and(|core| core("", "{}", "other/idle.rs").is_ok())
                && vector.as_ref().is_some_and(|vector| vector(&[], "") == Ok(None))
        };
        let built = builds.iter().filter(|(build, _)| build.as_ref().is_ok_and(both)).count();
        let refusals: Vec<String> = builds
            .iter()
            .filter_map(|(build, _)| build.as_ref().err().map(ToString::to_string))
            .collect();
        // `strategy-sandbox backtest <builds> ...`: argv is in memory, so reading it opens nothing.
        let unlisted_path = std::env::args()
            .nth(3)
            .map(|builds| Path::new(&builds).join(format!("{FOLDER}/{UNLISTED}.so")))
            .unwrap_or_default();
        let unlisted = std::fs::read(&unlisted_path).is_ok();
        // A refused run is not jailed: no ceiling to count descriptors against.
        let open = if built == 0 { 0 } else { vike_sandbox::OPEN_FILES - free_descriptors() };
        let line = format!(
            "handed={} built={built} unlisted_read={unlisted} unlisted_path={} open={open} \
             refusals={refusals:?}\n",
            builds.len(),
            unlisted_path.display()
        );
        match output.write_all(line.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(4),
        }
    }

    /// The serve [`a_failed_serve_over_a_shared_region_ends`]'s verb is handed: it says on its stderr whether it was
    /// handed the region, writes nothing on the protocol and fails, as a serve whose answer could not be written does.
    fn fails_to_answer(
        _input: Box<dyn std::io::Read + Send>,
        _output: Box<dyn Write + Send>,
        region: Option<std::fs::File>,
        _identity: &str,
        _builds: Vec<(Result<StrategyFileBuilds, CarriedRefusal>, Option<u32>)>,
    ) -> ExitCode {
        eprintln!("served over a region: {}", region.is_some());
        ExitCode::from(3)
    }

    fn no_study(
        _input: Box<dyn std::io::Read + Send>,
        _output: Box<dyn Write + Send>,
        _study: Result<Option<LoadedStudy>, CarriedRefusal>,
    ) -> ExitCode {
        ExitCode::from(2)
    }

    /// The measure's child (`--fd-floor <open files> <builds> <name>...`): the real policy over the names under
    /// `<builds>` with `RLIMIT_NOFILE` = `<open files>`, the protocol's descriptor held as the verb holds it while it
    /// loads (its `protocol_output`), then every artifact loaded. Exit 0 when all load.
    fn fd_floor(args: &[String]) -> ExitCode {
        let [open_files, builds, names @ ..] = args else {
            return ExitCode::from(2);
        };
        let Ok(open_files) = open_files.parse::<u64>() else {
            return ExitCode::from(2);
        };
        let names: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
        let mut policy = vike_sandbox::strategy_process_policy(Path::new(builds), &names);
        policy.address_space_bytes = None;
        policy.open_files = open_files;
        if let Err(why) = policy.apply() {
            eprintln!("no jail: {why}");
            return ExitCode::from(3);
        }
        let Ok(_protocol) = std::io::stdout().as_fd().try_clone_to_owned() else {
            return ExitCode::from(1);
        };
        for artifact in names.iter().map(|name| Path::new(builds).join(name)) {
            if let Err(e) = vike_rust_strategy::loader::load(&artifact) {
                eprintln!("{}: {e}", artifact.display());
                return ExitCode::from(1);
            }
        }
        ExitCode::SUCCESS
    }
}
