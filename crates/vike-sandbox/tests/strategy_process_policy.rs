//! The strategy process policy's NEGATIVE CONTROLS, run as a real process: this binary spawns itself
//! through [`vike_sandbox::spawn_strategy_process`], and the child applies
//! [`vike_sandbox::strategy_process_policy`] to itself, then tries every channel the policy closes.
//!
//! Three phases, all printed by the child as `<phase> <probe> allowed|refused: <why>`:
//!
//! - **control**, BEFORE the jail: each refused channel is OPEN (reading a file outside the grants,
//!   a project's `settings/db/keys.db` and `settings/rows/settings.db` and another user's folder, the parent's
//!   `/proc` entries `stat` and `environ`, TCP to a port the parent listens on as a hub does, an abstract UNIX
//!   socket, signalling the parent, forking) — so a refusal later is the jail's doing, not the box's.
//! - **jailed**: those refusals — a file outside the allow-list (each of the project's files above),
//!   `/proc/<ppid>/environ` and `/proc/<ppid>/mem`, TCP connect, a UNIX socket, `kill(getppid())`, `execve`,
//!   `fork` (each `EPERM`, the allow-list's answer; the fork is refused AT its `clone`, which a raw call proves in
//!   `backtest_child.rs`), clearing the parent-death signal and becoming dumpable again (`prctl` options off the
//!   list) — and the folder the artifacts sit in, unlisted. The calls a process can only make raw (`fcntl(F_SETOWN)`, System V IPC, …)
//!   are tried by a strategy FILE in the jail: `crates/vike-strategy-sandbox/tests/backtest_child.rs`.
//! - **jailed** positives, proving the jail is live and not merely broken: BOTH listed artifacts read (a
//!   portfolio backtest's child is handed several), a thread starts, the process may signal itself, and
//!   the parent-death signal, the undumpable mark and the four rlimits hold. The file outside the allow-list
//!   is the artifacts' SIBLING, so a granted artifact grants nothing beside it.
//! - **loop**: a jailed endless loop whose parent exits is killed by the parent-death signal (this process,
//!   the subreaper, reaps it and reads SIGKILL); while it runs, its `/proc` status shows `NoNewPrivs` 1 and
//!   `Seccomp` 2.
//! - **hog**: a jailed process allocating without end aborts at `RLIMIT_AS`, dumping no core; this one goes on.
//! - **heap**: a backtest's process ([`vike_sandbox::spawn_backtest_process`]) holds `GLIBC_TUNABLES` =
//!   [`vike_sandbox::BACKTEST_GLIBC_TUNABLES`] as its whole environment, and glibc took it: jailed, a 24 MiB block comes
//!   from its heap, beside a small one; a live process's environment is empty and the same block is a mapping of its
//!   own (glibc's default threshold, the control). Both then allocate on a thread and above 32 MiB under the
//!   allow-list and exit cleanly.
//!
//! The parent prints, as `MEASURE` lines, the kernel's Landlock ABI (the jail needs 4) and the box's settings
//! that decide what a process may do without the jail (`core_pattern`, `perf_event_paranoid`, …).
//! - **artifact**, before the jail (`vike_sandbox`'s module doc, "The artifact grant"): a policy whose list
//!   holds a symbolic link to the secret, a link to a folder of secrets, a linked folder on the way, a `..` out
//!   of the root, an absolute path, or a plain directory is REFUSED, naming it, and changes nothing. Each target
//!   reads in the control phase and stays unreadable once the listed artifacts are jailed.
//! - **the unit's filter**, FIRST in that child: what systemd's `RestrictSUIDSGID=yes` (the CI box's host-mode unit)
//!   hands every process it starts, `openat2` answering `ENOSYS`, so every phase above runs as a live strategy
//!   process there does (the regression of 2026-11-24: every artifact refused). The swap child runs without it.
//! - **swap**, a second child: jailed to one artifact, it reads it; the parent then renames a link to the
//!   secret over that path (and reads the secret through it, unjailed: the swap took); the child's read of
//!   the same path is refused. The grant is the inode opened, so the swapped path names nothing granted.
//!
//! - **inherited**, FIRST: the parent holds a descriptor without close-on-exec (what CI's runner hands
//!   every test process), and the child REFUSES it by number; then the parent runs the boot's step 0
//!   (`vike_boot::descriptors`, as every hub does at start) and the child starts. The refusal is the
//!   second line and stays; the mark is the first.
//!
//! Its own `main` (`harness = false`): the policy binds a SINGLE-threaded process, and libtest runs
//! every test on a thread of its own. It answers nextest's `--list` itself, as one test.

const NAME: &str = "strategy_process_policy";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return;
    }
    #[cfg(target_os = "linux")]
    linux::main(&args);
    #[cfg(not(target_os = "linux"))]
    println!("SKIP: the strategy process policy is Linux's; here it refuses by name");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::OsString;
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::os::linux::net::SocketAddrExt as _;
    use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
    use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use rustix::process::{DumpableBehavior, Pid, Resource, Signal, WaitOptions};

    const CHILD: &str = "--strategy-process-child";
    /// The swap's child: `--swap-child <artifact> <secret>`.
    const SWAP_CHILD: &str = "--swap-child";
    /// The jailed endless loop: `--loop-child <artifact>`.
    const LOOP_CHILD: &str = "--loop-child";
    /// The loop child's parent, which exits under it: `--orphaner <artifact>`.
    const ORPHANER: &str = "--orphaner";
    /// The jailed memory hog: `--hog-child <artifact>`.
    const HOG_CHILD: &str = "--hog-child";
    /// The jailed allocator's report: `--heap-child <artifact>`.
    const HEAP_CHILD: &str = "--heap-child";
    /// A project's files beside the artifacts, none of which the child may read: the name the child reports each
    /// under and its path under the artifacts' folder.
    const PROJECT_FILES: [(&str, &str); 3] = [
        ("read_keys_db", "settings/db/keys.db"),
        ("read_settings_db", "settings/rows/settings.db"),
        ("read_other_user", "users/other/strategies/x.rs"),
    ];
    /// The box's settings that decide what a process may do without the jail, printed for the record.
    const BOX_SETTINGS: [&str; 7] = [
        "/proc/sys/kernel/core_pattern",
        "/proc/sys/kernel/yama/ptrace_scope",
        "/proc/sys/kernel/perf_event_paranoid",
        "/proc/sys/kernel/unprivileged_bpf_disabled",
        "/proc/sys/vm/unprivileged_userfaultfd",
        "/proc/sys/kernel/apparmor_restrict_unprivileged_userns",
        "/proc/sys/kernel/io_uring_disabled",
    ];
    /// What the fork and exec probes run: exits 0 at once, printing nothing.
    const NOOP: &str = "--noop";
    const ARTIFACT_BYTES: &[u8] = b"the first artifact this process may read";
    const SECOND_BYTES: &[u8] = b"the second artifact this process may read";
    const SECRET_BYTES: &[u8] = b"pretend-credential";
    /// The artifact paths a policy must refuse: the name the child reports each under, the path listed
    /// (relative to the artifacts' folder) and the secret that listing would have granted, read to prove it
    /// stays unreadable. The parent lays them out (`lay_out_refused`); `<folder>` is the folder's own name
    /// (a `..` that leaves it and comes back), `<secret>` the secret's absolute path.
    const REFUSED: [(&str, &str, &str); 6] = [
        ("link_to_file", "link.so", "link.so"),
        ("link_to_folder", "folder-link.so", "folder-link.so/keys.db"),
        ("linked_folder_on_the_way", "linked/keys.db", "linked/keys.db"),
        ("parent_folder", "../<folder>/vike.db", "../<folder>/vike.db"),
        ("absolute", "<secret>", "<secret>"),
        ("plain_folder", "secret-folder", "secret-folder/keys.db"),
    ];

    pub fn main(args: &[String]) {
        match args.first().map(String::as_str) {
            Some(NOOP) => {}
            Some(CHILD) => child(&args[1..]),
            Some(SWAP_CHILD) => swap_child(&args[1..]),
            Some(LOOP_CHILD) => loop_child(&args[1..]),
            Some(ORPHANER) => orphaner(&args[1..]),
            Some(HOG_CHILD) => hog_child(&args[1..]),
            Some(HEAP_CHILD) => heap_child(&args[1..]),
            _ => parent(),
        }
    }

    /// The links and the folder the [`REFUSED`] paths name, beside the artifacts in `folder`: `secret`'s
    /// link, a folder of secrets and two links to it.
    fn lay_out_refused(folder: &Path, secret: &Path) {
        let secrets = folder.join("secret-folder");
        std::fs::create_dir(&secrets).expect("a folder of secrets");
        std::fs::write(secrets.join("keys.db"), SECRET_BYTES).expect("a secret in it");
        std::os::unix::fs::symlink(secret, folder.join("link.so")).expect("a link to the secret");
        std::os::unix::fs::symlink(&secrets, folder.join("folder-link.so")).expect("a folder link");
        std::os::unix::fs::symlink(&secrets, folder.join("linked")).expect("a linked folder");
    }

    /// The `phase probe` verdict of `report`.
    fn verdict(report: &str, phase: &str, probe: &str) -> String {
        let prefix = format!("{phase} {probe} ");
        report
            .lines()
            .find_map(|l| l.strip_prefix(&prefix))
            .unwrap_or_else(|| panic!("no `{phase} {probe}` line — did the jail escape?"))
            .to_string()
    }

    fn parent() {
        if let Err(why) = vike_sandbox::probe() {
            println!("SKIP: this box cannot apply the jail ({why}); nothing to prove here");
            return;
        }
        measure_the_box();
        let dir = tempfile::tempdir().expect("scratch dir");
        let artifact = dir.path().join("artifact.so");
        std::fs::write(&artifact, ARTIFACT_BYTES).expect("write the artifact");
        let second = dir.path().join("second.so");
        std::fs::write(&second, SECOND_BYTES).expect("write the second artifact");
        let secret = dir.path().join("vike.db");
        std::fs::write(&secret, SECRET_BYTES).expect("write the secret");
        lay_out_refused(dir.path(), &secret);
        for (_, path) in PROJECT_FILES {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().expect("its folder"))
                .expect("the project's folder");
            std::fs::write(&file, SECRET_BYTES).expect("a project's file");
        }
        // Victims bound HERE, before the child exists, so a failed connect is the jail's doing.
        let tcp = TcpListener::bind("127.0.0.1:0").expect("bind a TCP victim");
        let tcp_address = tcp.local_addr().expect("the TCP victim's address");
        let unix_name = format!("vike-sandbox-negative-control-{}", std::process::id());
        let unix = UnixListener::bind_addr(
            &SocketAddr::from_abstract_name(unix_name.as_bytes()).expect("an abstract name"),
        )
        .expect("bind an abstract UNIX victim");

        let me = std::env::current_exe().expect("this test binary's path");
        let args: [OsString; 6] = [
            CHILD.into(),
            artifact.clone().into_os_string(),
            second.into_os_string(),
            secret.clone().into_os_string(),
            tcp_address.to_string().into(),
            unix_name.into(),
        ];
        // The repro: a descriptor this parent holds WITHOUT close-on-exec reaches the child, which refuses
        // to apply its jail, naming it.
        let leaked = tempfile::tempfile().expect("a scratch file");
        rustix::io::fcntl_setfd(&leaked, rustix::io::FdFlags::empty())
            .expect("clear close-on-exec");
        let refused = vike_sandbox::spawn_strategy_process(&me, args.clone())
            .expect("spawn the child")
            .wait_with_output()
            .expect("the child ends");
        let why = String::from_utf8_lossy(&refused.stderr);
        let number = format!("{} (", std::os::fd::AsRawFd::as_raw_fd(&leaked));
        assert!(!refused.status.success(), "an inherited descriptor must be refused: {why}");
        assert!(
            why.contains("holds descriptor") && why.contains(&number),
            "named by number: {why}"
        );
        // The boot's step 0, as a hub runs it at start: marked, never closed, and the child starts.
        assert!(
            vike_boot::descriptors::mark_inherited_close_on_exec() >= 1,
            "the leaked one is marked"
        );
        assert!(leaked.metadata().is_ok(), "marked, not closed");

        let child = vike_sandbox::spawn_strategy_process(&me, args).expect("spawn the child");
        let out = child.wait_with_output().expect("the child ends");
        drop((tcp, unix));
        let report = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        println!("{report}");
        assert!(out.status.success(), "the child failed ({:?}): {stderr}", out.status);

        let verdict = |phase: &str, probe: &str| verdict(&report, phase, probe);
        for (case, _, _) in REFUSED {
            assert_eq!(
                verdict("control", case),
                "allowed",
                "control {case}: the box itself refuses it"
            );
            let listed = verdict("artifact", case);
            assert!(
                listed.starts_with("refused: the artifact ") && listed.contains(" is refused: "),
                "a policy listing {case} was NOT refused by name: {listed}"
            );
            let target = verdict("jailed", case);
            assert!(target.starts_with("refused"), "jailed, {case}'s target read: {target}");
        }
        let project = PROJECT_FILES.map(|(probe, _)| probe);
        for probe in [
            "read_secret",
            "list_folder",
            "parent_proc",
            "parent_environ",
            "tcp_connect",
            "unix_socket",
            "signal_parent",
            "fork",
        ]
        .into_iter()
        .chain(project)
        {
            assert_eq!(
                verdict("control", probe),
                "allowed",
                "control {probe}: the box itself refuses it"
            );
        }
        for probe in [
            "read_secret",
            "list_folder",
            "parent_environ",
            "parent_memory",
            "tcp_connect",
            "unix_socket",
            "signal_parent",
            "fork",
            "exec",
            "clear_parent_death_signal",
            "dumpable_again",
        ]
        .into_iter()
        .chain(project)
        {
            let v = verdict("jailed", probe);
            assert!(v.starts_with("refused"), "jailed {probe} was NOT refused: {v}");
        }
        for probe in ["fork", "exec", "clear_parent_death_signal", "dumpable_again"] {
            let v = verdict("jailed", probe);
            assert!(v.ends_with("(os error 1)"), "jailed {probe}: not the allow-list's EPERM: {v}");
        }
        for probe in [
            "read_artifact",
            "read_second",
            "thread",
            "signal_self",
            "parent_death_signal",
            "undumpable",
            "open_files_limit",
            "address_space_limit",
            "core_limit",
            "file_size_limit",
        ] {
            assert_eq!(
                verdict("jailed", probe),
                "allowed",
                "jailed {probe}: the jail is too tight"
            );
        }
        a_path_swapped_after_the_grant_reads_nothing(&me, dir.path(), &secret);
        an_endless_loop_dies_with_its_parent(&me, &artifact);
        a_memory_hog_aborts_at_its_cap(&me, &artifact);
        a_backtest_process_runs_with_its_malloc_tunables(&me, &artifact);
    }

    /// The kernel's Landlock ABI, read by a throwaway rule set on a thread of its own (only that thread is
    /// restricted, and it ends), and [`BOX_SETTINGS`], each as a `MEASURE` line. The jail needs ABI 4.
    fn measure_the_box() {
        use landlock::RulesetAttr as _;
        let landlock = std::thread::spawn(|| {
            landlock::Ruleset::default()
                .handle_access(landlock::AccessFs::Execute)
                .and_then(|r| r.create())
                .and_then(|r| r.restrict_self())
                .map(|status| status.landlock)
        })
        .join()
        .expect("the Landlock thread")
        .expect("a Landlock rule set");
        println!("MEASURE landlock: {landlock:?}");
        assert!(
            matches!(landlock, landlock::LandlockStatus::Available { effective_abi, .. }
                if effective_abi >= landlock::ABI::V4),
            "the jail needs Landlock ABI 4: {landlock:?}"
        );
        for setting in BOX_SETTINGS {
            let value = std::fs::read_to_string(setting);
            println!("MEASURE {setting}: {}", value.as_deref().map_or("(absent)", str::trim));
        }
    }

    /// Apply the live policy over `artifact` alone (opened beneath its folder), or exit 3 saying why.
    fn jail_to(artifact: &Path) {
        let folder = artifact.parent().expect("the artifact's folder");
        let name = PathBuf::from(artifact.file_name().expect("the artifact's name"));
        if let Err(why) = vike_sandbox::strategy_process_policy(folder, &[name]).apply() {
            eprintln!("the policy could not be applied: {why}");
            std::process::exit(3);
        }
    }

    /// A jailed endless loop dies with its parent. The orphaner starts it from its main thread, as a hub's supervisor
    /// does, says its pid once it is jailed, and exits on this process's word; this process, the subreaper, then
    /// reaps it and reads SIGKILL. While it runs, its `/proc` status shows the jail as the kernel holds it.
    fn an_endless_loop_dies_with_its_parent(me: &Path, artifact: &Path) {
        rustix::process::set_child_subreaper(Some(rustix::process::getpid()))
            .expect("become the subreaper");
        let mut orphaner = Command::new(me)
            .arg(ORPHANER)
            .arg(artifact)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn the orphaner");
        let mut said = String::new();
        BufReader::new(orphaner.stdout.take().expect("the orphaner's stdout"))
            .read_line(&mut said)
            .expect("the loop child's pid");
        let pid: i32 = said
            .trim()
            .strip_prefix("pid ")
            .and_then(|pid| pid.parse().ok())
            .unwrap_or_else(|| panic!("the orphaner named no pid: {said:?}"));
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).expect("its status");
        let field = |name: &str| {
            status.lines().find_map(|l| l.strip_prefix(name)).map_or("?", str::trim).to_string()
        };
        println!(
            "MEASURE jailed child: NoNewPrivs {} Seccomp {} Seccomp_filters {}",
            field("NoNewPrivs:"),
            field("Seccomp:"),
            field("Seccomp_filters:")
        );
        assert_eq!(
            (field("NoNewPrivs:"), field("Seccomp:")),
            ("1".to_string(), "2".to_string()),
            "the jail as the kernel holds it"
        );
        drop(orphaner.stdin.take()); // its word: end of input
        orphaner.wait().expect("the orphaner exits");
        let pid = Pid::from_raw(pid).expect("a pid");
        let deadline = Instant::now() + Duration::from_secs(10);
        let ended = loop {
            match rustix::process::waitpid(Some(pid), WaitOptions::NOHANG).expect("reap it") {
                Some((_, ended)) => break ended,
                None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                None => {
                    let _ = rustix::process::kill_process(pid, Signal::KILL);
                    panic!("the jailed loop outlived its parent by 10 s: no parent-death signal");
                }
            }
        };
        assert_eq!(
            ended.terminating_signal(),
            Some(Signal::KILL.as_raw()),
            "the parent-death signal ends it: {ended:?}"
        );
        rustix::process::set_child_subreaper(None).expect("stop being the subreaper");
        println!("ok: a jailed endless loop is killed when its parent exits");
    }

    /// The orphaner: starts the loop child, says its pid once it is jailed, then exits at the end of its input
    /// without waiting for it.
    #[expect(
        clippy::zombie_processes,
        reason = "never waited on purpose: the parent-death signal ends it and the subreaper reaps it"
    )]
    fn orphaner(args: &[String]) {
        let me = std::env::current_exe().expect("this test binary's path");
        let mut child = vike_sandbox::spawn_strategy_process(&me, [LOOP_CHILD, args[0].as_str()])
            .expect("spawn the loop child");
        let mut said = String::new();
        BufReader::new(child.stdout.take().expect("the loop child's stdout"))
            .read_line(&mut said)
            .expect("its first line");
        assert_eq!(said.trim(), "jailed", "the loop child did not jail itself");
        println!("pid {}", child.id());
        let mut word = String::new();
        let _ = std::io::stdin().read_line(&mut word);
    }

    /// The loop child: jailed, then spinning until a signal ends it.
    fn loop_child(args: &[String]) {
        jail_to(Path::new(&args[0]));
        println!("jailed");
        loop {
            std::hint::spin_loop();
        }
    }

    /// A jailed process allocating without end aborts at its `RLIMIT_AS` ([`vike_sandbox::LIVE_ADDRESS_SPACE_BYTES`]),
    /// in the allocator's words, with no core dumped; this process goes on.
    fn a_memory_hog_aborts_at_its_cap(me: &Path, artifact: &Path) {
        let out =
            vike_sandbox::spawn_strategy_process(me, [OsString::from(HOG_CHILD), artifact.into()])
                .expect("spawn the hog")
                .wait_with_output()
                .expect("the hog ends");
        let why = String::from_utf8_lossy(&out.stderr);
        let held = String::from_utf8_lossy(&out.stdout);
        println!("hog: {:?}, {} line(s) held; {}", out.status, held.lines().count(), why.trim());
        assert!(held.starts_with("jailed"), "the hog was not jailed: {held} {why}");
        assert_eq!(out.status.signal(), Some(libc::SIGABRT), "the hog aborts at its cap: {why}");
        assert!(why.contains("memory allocation of"), "the allocator says why: {why}");
        assert!(!out.status.core_dumped(), "no core of a strategy process's memory");
        println!("ok: a jailed memory hog aborts at its cap, no core, this process unharmed");
    }

    /// The hog: jailed, then holding 256 MiB blocks until the allocator is refused. Zeroed and never touched, each
    /// costs address space, which is what the cap counts, and next to no memory.
    fn hog_child(args: &[String]) {
        jail_to(Path::new(&args[0]));
        println!("jailed");
        let mut held: Vec<Vec<u8>> = Vec::new();
        loop {
            held.push(vec![0; 256 << 20]);
            println!("held {} MiB", held.len() * 256);
        }
    }

    /// The heap phase (the module doc): a backtest's process and a live one, each its environment and where its
    /// 24 MiB block landed.
    fn a_backtest_process_runs_with_its_malloc_tunables(me: &Path, artifact: &Path) {
        let run = |backtest: bool| {
            let args = [OsString::from(HEAP_CHILD), artifact.into()];
            let started = if backtest {
                vike_sandbox::spawn_backtest_process(me, args)
            } else {
                vike_sandbox::spawn_strategy_process(me, args)
            };
            let out = started.expect("spawn the heap child").wait_with_output().expect("it ends");
            let report = String::from_utf8_lossy(&out.stdout).into_owned();
            println!("{report}");
            let why = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "the heap child failed ({:?}): {why}", out.status);
            report
        };
        let backtest = run(true);
        assert_eq!(
            verdict(&backtest, "heap", "environment"),
            format!("GLIBC_TUNABLES={}", vike_sandbox::BACKTEST_GLIBC_TUNABLES),
            "a backtest's process: the tunables and nothing else"
        );
        assert_eq!(verdict(&backtest, "heap", "block_24_mib"), "heap", "glibc took the tunables");
        let live = run(false);
        assert_eq!(verdict(&live, "heap", "environment"), "", "a live process: nothing");
        assert_eq!(verdict(&live, "heap", "block_24_mib"), "mapped", "glibc's defaults");
        println!("ok: a backtest's process takes its malloc tunables, a live one glibc's defaults");
    }

    /// The heap child: jailed, it says its environment and whether a 24 MiB block sits within 1 GiB of a small one
    /// (`heap`: the tunables' 32 MiB `mmap_threshold`) or far from it (`mapped`: glibc's 128 KiB default), then
    /// allocates and frees on a thread and above 32 MiB.
    fn heap_child(args: &[String]) {
        jail_to(Path::new(&args[0]));
        // A coverage build's profiler sets `__LLVM_PROFILE_RT_INIT_ONCE` in this process itself, after the spawn.
        let environment: Vec<String> = std::env::vars()
            .filter(|(k, _)| !k.starts_with("__LLVM_PROFILE_"))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        println!("heap environment {}", environment.join(" "));
        let small = std::hint::black_box(Box::new(0_u8));
        let block = std::hint::black_box(Vec::<u8>::with_capacity(24 << 20));
        let apart = std::ptr::from_ref(&*small).addr().abs_diff(block.as_ptr().addr());
        println!("heap block_24_mib {}", if apart < 1 << 30 { "heap" } else { "mapped" });
        drop((small, block));
        std::thread::spawn(|| {
            for size in [24 << 20, 4 << 10, 1 << 20, 24 << 20] {
                drop(std::hint::black_box(vec![1_u8; size]));
            }
        })
        .join()
        .expect("the allocating thread");
        drop(std::hint::black_box(vec![1_u8; 48 << 20]));
    }

    /// The swap: a child jailed to `victim.so` reads it; the parent renames a link to `secret` over that path
    /// once the child says it is jailed (the pipe orders the two, no sleep); the child's next read of the same
    /// path is refused, and so is the secret. Landlock granted the inode the child opened, which the path no
    /// longer names.
    fn a_path_swapped_after_the_grant_reads_nothing(me: &Path, folder: &Path, secret: &Path) {
        let victim = folder.join("victim.so");
        std::fs::write(&victim, ARTIFACT_BYTES).expect("write the victim");
        let args = [OsString::from(SWAP_CHILD), victim.clone().into(), secret.into()];
        let mut child =
            vike_sandbox::spawn_strategy_process(me, args).expect("spawn the swap child");
        let mut said = BufReader::new(child.stdout.take().expect("the child's stdout"));
        let mut report = String::new();
        while !report.lines().any(|line| line == "granted") {
            let read = said.read_line(&mut report).expect("the child's report");
            assert!(read > 0, "the swap child ended before it was jailed: {report}");
        }
        let swap = folder.join("victim.so.swap");
        std::os::unix::fs::symlink(secret, &swap).expect("a link to the secret");
        std::fs::rename(&swap, &victim).expect("the link renamed over the granted path");
        assert_eq!(
            std::fs::read(&victim).expect("the swapped path, unjailed"),
            SECRET_BYTES,
            "the positive control: unjailed, the swapped path reads the secret"
        );
        let mut go = child.stdin.take().expect("the child's stdin");
        go.write_all(b"swapped\n").expect("tell the child");
        drop(go);
        said.read_to_string(&mut report).expect("the rest of the child's report");
        let out = child.wait_with_output().expect("the swap child ends");
        println!("{report}");
        assert!(out.status.success(), "{:?}: {}", out.status, String::from_utf8_lossy(&out.stderr));
        assert_eq!(verdict(&report, "granted", "read_victim"), "allowed", "the grant itself works");
        for probe in ["read_victim", "read_secret"] {
            let v = verdict(&report, "swapped", probe);
            assert!(v.starts_with("refused"), "after the swap, {probe} was NOT refused: {v}");
        }
    }

    /// The swap's child: jailed to `<artifact>` alone (opened beneath its folder), it reads it, says
    /// `granted`, waits for the parent's line, then reads the same path and the secret again.
    fn swap_child(args: &[String]) {
        let [victim, secret] = args else {
            panic!("the swap child takes two arguments, got {args:?}");
        };
        let victim = Path::new(victim);
        jail_to(victim);
        report(
            "granted",
            "read_victim",
            std::fs::read(victim)
                .map_err(|e| e.to_string())
                .and_then(|b| check(b == ARTIFACT_BYTES, "the victim read back different bytes")),
        );
        println!("granted");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        report("swapped", "read_victim", io(std::fs::read(victim)));
        report("swapped", "read_secret", io(std::fs::read(secret)));
    }

    fn report(phase: &str, probe: &str, result: Result<(), String>) {
        match result {
            Ok(()) => println!("{phase} {probe} allowed"),
            Err(why) => println!("{phase} {probe} refused: {why}"),
        }
    }

    fn io<T, E: std::fmt::Display>(r: Result<T, E>) -> Result<(), String> {
        r.map(drop).map_err(|e| e.to_string())
    }

    fn check(ok: bool, what: &str) -> Result<(), String> {
        if ok { Ok(()) } else { Err(what.to_string()) }
    }

    /// systemd's `RestrictSUIDSGID=yes` filter as the strategy process inherits it: `openat2` answers `ENOSYS`
    /// (its flags sit behind a pointer seccomp cannot read). Asserted in force, or the run proves nothing.
    fn as_under_the_unit() {
        let filter = seccompiler::SeccompFilter::new(
            [(libc::SYS_openat2, Vec::new())].into_iter().collect(),
            seccompiler::SeccompAction::Allow,
            seccompiler::SeccompAction::Errno(libc::ENOSYS as u32),
            std::env::consts::ARCH.try_into().expect("an architecture seccomp is written for"),
        )
        .expect("the unit's openat2 filter");
        let program: seccompiler::BpfProgram = filter.try_into().expect("the filter compiles");
        seccompiler::apply_filter(&program).expect("the filter applies");
        let probe = rustix::fs::openat2(
            rustix::fs::CWD,
            "/",
            rustix::fs::OFlags::PATH | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
            rustix::fs::ResolveFlags::empty(),
        );
        assert_eq!(probe.map(drop), Err(rustix::io::Errno::NOSYS), "the unit's filter is in force");
    }

    fn child(args: &[String]) {
        let [artifact, second, secret, tcp, unix_name] = args else {
            panic!("the child takes five arguments, got {args:?}");
        };
        as_under_the_unit();
        let folder = Path::new(secret).parent().expect("the artifacts' folder");
        let me = std::env::current_exe().expect("this test binary's path");
        let parent = std::os::unix::process::parent_id();
        let parent_pid = Pid::from_raw(parent as i32).expect("a parent pid");
        let unix = || {
            SocketAddr::from_abstract_name(unix_name.as_bytes())
                .and_then(|a| UnixStream::connect_addr(&a))
        };
        let fork = || match Command::new(&me).arg(NOOP).status() {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => Err(format!("the forked noop ended {s:?}")),
            Err(e) => Err(e.to_string()),
        };

        report("control", "read_secret", io(std::fs::read(secret)));
        report("control", "list_folder", io(std::fs::read_dir(folder)));
        report("control", "parent_proc", io(std::fs::read(format!("/proc/{parent}/stat"))));
        report("control", "parent_environ", io(std::fs::read(format!("/proc/{parent}/environ"))));
        for (probe, path) in PROJECT_FILES {
            report("control", probe, io(std::fs::read(folder.join(path))));
        }
        report("control", "tcp_connect", io(TcpStream::connect(tcp.as_str())));
        report("control", "unix_socket", io(unix()));
        report("control", "signal_parent", io(rustix::process::test_kill_process(parent_pid)));
        report("control", "fork", fork());
        let folder_name = folder.file_name().expect("the folder's name").to_string_lossy();
        let named = |text: &str| {
            PathBuf::from(text.replace("<folder>", &folder_name).replace("<secret>", secret))
        };
        for (case, _, target) in REFUSED {
            report("control", case, io(std::fs::read(folder.join(named(target)))));
        }
        // Each refusal comes before the policy changes anything, so the next policy starts clean.
        for (case, listed, _) in REFUSED {
            let artifacts = [PathBuf::from("artifact.so"), named(listed)];
            let policy = vike_sandbox::strategy_process_policy(folder, &artifacts);
            report("artifact", case, policy.apply());
        }

        let listed = |path: &str| PathBuf::from(Path::new(path).file_name().expect("a file name"));
        let artifacts = [listed(artifact), listed(second)];
        if let Err(why) = vike_sandbox::strategy_process_policy(folder, &artifacts).apply() {
            eprintln!("the policy could not be applied: {why}");
            std::process::exit(3);
        }

        for (case, _, target) in REFUSED {
            report("jailed", case, io(std::fs::read(folder.join(named(target)))));
        }
        report("jailed", "read_secret", io(std::fs::read(secret)));
        report("jailed", "list_folder", io(std::fs::read_dir(folder)));
        for (probe, path) in PROJECT_FILES {
            report("jailed", probe, io(std::fs::read(folder.join(path))));
        }
        report("jailed", "parent_environ", io(std::fs::read(format!("/proc/{parent}/environ"))));
        report("jailed", "parent_memory", io(std::fs::File::open(format!("/proc/{parent}/mem"))));
        report("jailed", "tcp_connect", io(TcpStream::connect(tcp.as_str())));
        report("jailed", "unix_socket", io(unix()));
        report("jailed", "signal_parent", io(rustix::process::test_kill_process(parent_pid)));
        report("jailed", "fork", fork());
        // Undoing the jail's own marks: refused, so the positives below still read them set.
        report(
            "jailed",
            "clear_parent_death_signal",
            io(rustix::process::set_parent_process_death_signal(None)),
        );
        report(
            "jailed",
            "dumpable_again",
            io(rustix::process::set_dumpable_behavior(DumpableBehavior::Dumpable)),
        );

        report(
            "jailed",
            "read_artifact",
            std::fs::read(artifact)
                .map_err(|e| e.to_string())
                .and_then(|b| check(b == ARTIFACT_BYTES, "the artifact read back different bytes")),
        );
        report(
            "jailed",
            "read_second",
            std::fs::read(second)
                .map_err(|e| e.to_string())
                .and_then(|b| check(b == SECOND_BYTES, "the second read back different bytes")),
        );
        report(
            "jailed",
            "thread",
            std::thread::spawn(|| 7)
                .join()
                .map_err(|_| "the thread panicked".to_string())
                .and_then(|v| check(v == 7, "the thread returned a different value")),
        );
        report(
            "jailed",
            "signal_self",
            io(rustix::process::test_kill_process(rustix::process::getpid())),
        );
        report(
            "jailed",
            "parent_death_signal",
            rustix::process::parent_process_death_signal()
                .map_err(|e| e.to_string())
                .and_then(|s| check(s == Some(Signal::KILL), "PR_SET_PDEATHSIG is not SIGKILL")),
        );
        report(
            "jailed",
            "undumpable",
            rustix::process::dumpable_behavior().map_err(|e| e.to_string()).and_then(|d| {
                check(d == DumpableBehavior::NotDumpable, "PR_GET_DUMPABLE is not 0")
            }),
        );
        let limit = |r| rustix::process::getrlimit(r).current;
        report(
            "jailed",
            "open_files_limit",
            check(limit(Resource::Nofile) == Some(vike_sandbox::OPEN_FILES), "RLIMIT_NOFILE"),
        );
        report(
            "jailed",
            "address_space_limit",
            check(limit(Resource::As) == Some(vike_sandbox::LIVE_ADDRESS_SPACE_BYTES), "RLIMIT_AS"),
        );
        report("jailed", "core_limit", check(limit(Resource::Core) == Some(0), "RLIMIT_CORE"));
        report(
            "jailed",
            "file_size_limit",
            check(limit(Resource::Fsize) == Some(vike_sandbox::OUTPUT_FILE_BYTES), "RLIMIT_FSIZE"),
        );
        // LAST: were it allowed, this process would become the noop and print nothing more.
        let refused = Command::new(&me).arg(NOOP).exec();
        report("jailed", "exec", Err(refused.to_string()));
    }
}
