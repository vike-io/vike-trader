//! [`vike_sandbox::cgroup`] on a REAL delegated cgroup. This binary re-enters itself as a transient USER service with
//! `Delegate=yes` (`systemd-run --user`), so it is alone in a cgroup of its own, as the backtesthub is under its
//! supervisor, and claims it exactly as that daemon does. There:
//!
//! - **memory**: a child past its leaf's `memory.max` is killed by the kernel, and the leaf says so (`out_of_memory`);
//! - **tasks**: a fork loop stops at `pids.max`;
//! - **the kill**: `cgroup.kill` ends a whole tree (a shell and its children) and the dropped leaf is removed;
//! - **the cost**: what a busy child cost is the leaf's, and `cpu.max` is the cores asked;
//! - **the restart**: a claim from inside its `daemon` leaf takes the split as it is and ends a leaf left behind;
//! - **the fence**: closed over the jobs' folder alone (`daemon_fence`, as the backtesthub's boot closes it), the
//!   process still makes a leaf, moves a child into it from its own leaf, kills and removes it, and writes nothing of
//!   its own cgroup.
//!
//! And outside it, on any systemd box: **the fallback**, a cgroup this user may not write (`system.slice`), is refused
//! by name and left as it was. The fallback's other reasons are `src/cgroup_tests.rs`'s.
//!
//! ⚠ Where no user manager starts it (no `systemd-run`, no user bus: a CI runner's user) the delegated half SKIPS,
//! said LOUDLY on stdout. Its own `main` (`harness = false`): it answers nextest's `--list` itself, as one test.

const NAME: &str = "job_cgroup";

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
    {
        let refused = vike_sandbox::cgroup::JobCgroups::claim().expect_err("Linux's alone");
        assert_eq!(refused, vike_sandbox::cgroup::Unclaimed::NotLinux);
        println!("SKIP: a job's cgroup is Linux's; here the claim refuses by name");
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::Write as _;
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use vike_sandbox::cgroup::{DAEMON_LEAF, JobCgroups, JobLeaf, LeafLimits, Unclaimed};

    use super::NAME;

    /// The re-entry inside the transient service.
    const INSIDE: &str = "--inside-a-delegated-cgroup";
    /// The first line the re-entered binary prints: it ran, whatever it found.
    const STARTED: &str = "job_cgroup: inside a delegated service";
    /// The hog: `--hog <MiB>` allocates and touches that much once a line arrives on its stdin.
    const HOG: &str = "--hog";
    const LOOSE: LeafLimits = LeafLimits { memory_bytes: Some(1 << 30), cores: 2, tasks: 64 };

    pub fn main(args: &[String]) {
        if let [mode, mib] = args
            && mode == HOG
        {
            hog(mib.parse().expect("MiB"));
        }
        if args.iter().any(|a| a == INSIDE) {
            inside();
            return;
        }
        a_cgroup_this_user_may_not_write_is_not_claimed();
        delegated();
        println!("{NAME}: ok");
    }

    fn a_cgroup_this_user_may_not_write_is_not_claimed() {
        let system = Path::new("/sys/fs/cgroup/system.slice");
        if rustix::process::geteuid().is_root() || !system.is_dir() {
            println!("SKIP: the fallback check needs a non-root user on a systemd box");
            return;
        }
        let refused =
            JobCgroups::claim_in(system, std::process::id()).expect_err("not this user's");
        assert!(matches!(refused, Unclaimed::NotWritable(_)), "{refused:?}");
        assert!(!system.join(DAEMON_LEAF).exists(), "and nothing was made there");
        println!("{NAME}: fallback ok ({refused})");
    }

    fn delegated() {
        let me = std::env::current_exe().expect("this binary");
        let ran = Command::new("systemd-run")
            .args([
                "--user",
                "--quiet",
                "--collect",
                "--pipe",
                "--wait",
                "--property=Delegate=yes",
                "--",
            ])
            .arg(&me)
            .arg(INSIDE)
            .stdin(Stdio::null())
            .output();
        let out = match ran {
            Ok(out) => out,
            Err(e) => return skip(&format!("no systemd-run here ({e})")),
        };
        let (stdout, stderr) =
            (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        print!("{stdout}");
        if !stdout.contains(STARTED) {
            return skip(&format!(
                "no user manager started it ({}): {}",
                out.status,
                stderr.trim()
            ));
        }
        assert!(
            out.status.success(),
            "the delegated half failed ({}):\n{stdout}\n{stderr}",
            out.status
        );
    }

    fn skip(why: &str) {
        println!(
            "SKIP (LOUD): {NAME}'s delegated half did not run: {why}. A job's cgroup is proven only where a user \
             manager delegates cpu, memory and pids"
        );
    }

    /// The re-entered binary, alone in its delegated cgroup.
    fn inside() {
        println!("{STARTED}");
        let cgroups = match JobCgroups::claim() {
            Ok(cgroups) => cgroups,
            Err(why) => {
                println!("SKIP (LOUD): the delegated service's claim was refused: {why}");
                return;
            }
        };
        let own = own_cgroup();
        assert_eq!(
            own.file_name().and_then(|n| n.to_str()),
            Some(DAEMON_LEAF),
            "it moved itself: {own:?}"
        );
        assert_eq!(cgroups.root(), own.with_file_name("jobs"), "the jobs beside it");
        a_child_past_its_memory_is_killed(&cgroups);
        a_fork_loop_stops_at_its_tasks(&cgroups);
        the_kill_ends_the_whole_tree_and_the_leaf_goes(&cgroups);
        the_leaf_counts_what_its_processes_cost(&cgroups);
        a_restart_takes_the_split_and_ends_what_was_left(&cgroups, &own);
        // Last: a fence is for the rest of the process.
        under_its_fence_it_runs_jobs_in_their_folder_alone(&cgroups, &own);
        println!("{NAME}: delegated ok");
    }

    fn under_its_fence_it_runs_jobs_in_their_folder_alone(cgroups: &JobCgroups, own: &Path) {
        use vike_sandbox::daemon_fence::{DaemonFence, apply};
        let read =
            ["/usr", "/bin", "/lib", "/lib64", "/etc", "/proc", "/sys"].map(PathBuf::from).to_vec();
        let write = vec![cgroups.root().to_path_buf(), PathBuf::from("/dev/null")];
        let fence = DaemonFence { read, write, tcp: None, refuse_unix_sockets: false };
        if let Err(why) = apply(&fence) {
            println!("SKIP (LOUD): no fence closes here ({why}), so the fenced half did not run");
            return;
        }
        assert!(
            std::fs::write(own.join("memory.max"), "max").is_err(),
            "its own cgroup is outside the fence"
        );
        let leaf = cgroups.leaf(&LOOSE).expect("a leaf inside the fence");
        let mut tree = released(&leaf, &mut shell("read go; sleep 60 & wait"));
        assert!(until(|| processes(&leaf) == 2), "moved in from its own leaf, under the fence");
        leaf.kill();
        assert_eq!(tree.wait().expect("reaped").signal(), Some(9));
        let dir = leaf.dir().to_path_buf();
        drop(leaf);
        assert!(!dir.exists(), "removed under the fence");
        println!("{NAME}: fence ok");
    }

    fn a_child_past_its_memory_is_killed(cgroups: &JobCgroups) {
        let leaf =
            cgroups.leaf(&LeafLimits { memory_bytes: Some(64 << 20), ..LOOSE }).expect("a leaf");
        let me = std::env::current_exe().expect("this binary");
        let status = released(&leaf, Command::new(me).args([HOG, "256"])).wait().expect("reaped");
        assert_eq!(
            status.signal(),
            Some(9),
            "the kernel's kill past memory.max, not an exit: {status}"
        );
        assert!(leaf.out_of_memory(), "and its leaf says so");
        println!("{NAME}: memory ok");
    }

    fn a_fork_loop_stops_at_its_tasks(cgroups: &JobCgroups) {
        let leaf = cgroups.leaf(&LeafLimits { tasks: 8, ..LOOSE }).expect("a leaf");
        let looping = "read go; i=0; while [ $i -lt 64 ]; do sleep 60 & i=$((i+1)); done; wait";
        let mut looper = released(&leaf, &mut shell(looping));
        let hit = until(|| count(&leaf, "pids.events", "max").is_some_and(|n| n > 0));
        assert!(hit, "the loop never reached pids.max");
        let tasks = processes(&leaf);
        assert!(tasks <= 8, "{tasks} processes in a leaf of 8");
        leaf.kill();
        let _ = looper.wait();
        println!("{NAME}: tasks ok ({tasks} at the cap)");
    }

    fn the_kill_ends_the_whole_tree_and_the_leaf_goes(cgroups: &JobCgroups) {
        let leaf = cgroups.leaf(&LOOSE).expect("a leaf");
        let mut tree =
            released(&leaf, &mut shell("read go; sleep 60 & sleep 60 & sleep 60 & wait"));
        assert!(until(|| processes(&leaf) == 4), "the shell and its three children");
        leaf.kill();
        // Before the shell is reaped: a killed tree leaves the leaf even while its parent here has not waited.
        assert!(until(|| !populated(leaf.dir())), "a process outlived cgroup.kill");
        assert_eq!(tree.wait().expect("reaped").signal(), Some(9));
        let dir = leaf.dir().to_path_buf();
        drop(leaf);
        assert!(!dir.exists(), "a dropped leaf is removed");
        println!("{NAME}: kill ok");
    }

    fn the_leaf_counts_what_its_processes_cost(cgroups: &JobCgroups) {
        let leaf = cgroups.leaf(&LOOSE).expect("a leaf");
        let cpu_max = std::fs::read_to_string(leaf.dir().join("cpu.max")).expect("cpu.max");
        assert_eq!(cpu_max.trim(), "200000 100000", "two cores a period");
        assert_eq!(leaf.cost(), None, "nothing placed, nothing spent");
        // A busy shell, then a child holding 32 MiB: the leaf counts both, each charged from its placing on.
        let busy = "read go; i=0; while [ $i -lt 300000 ]; do i=$((i+1)); done";
        assert!(released(&leaf, &mut shell(busy)).wait().expect("reaped").success());
        let me = std::env::current_exe().expect("this binary");
        assert!(
            released(&leaf, Command::new(me).args([HOG, "32"])).wait().expect("reaped").success()
        );
        let spent = leaf.cost().expect("placed");
        assert!(spent.cpu_ms > 0 && spent.peak_bytes >= 32 << 20, "{spent:?}");
        println!("{NAME}: cost ok ({spent:?})");
    }

    fn a_restart_takes_the_split_and_ends_what_was_left(cgroups: &JobCgroups, own: &Path) {
        let left = cgroups.leaf(&LOOSE).expect("a leaf");
        let mut sleeper = shell("exec sleep 300").stdin(Stdio::null()).spawn().expect("a sleeper");
        left.place(sleeper.id()).expect("placed");
        let dir = left.dir().to_path_buf();
        // A dead daemon's job: its leaf never removed.
        std::mem::forget(left);
        let again = JobCgroups::claim_in(own, std::process::id()).expect("a restart's claim");
        assert_eq!(again.root(), cgroups.root());
        assert!(!dir.exists(), "the leaf left behind is removed");
        assert_eq!(sleeper.wait().expect("reaped").signal(), Some(9), "and its process killed");
        println!("{NAME}: restart ok");
    }

    /// Allocate and touch `mib` MiB once a line arrives, then exit 0: alive past the cap is a failure.
    fn hog(mib: usize) -> ! {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        let held = vec![1u8; mib << 20];
        std::hint::black_box(&held);
        std::process::exit(0)
    }

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    /// Start `command` waiting on its stdin, place it in `leaf`, then let it go.
    fn released(leaf: &JobLeaf, command: &mut Command) -> Child {
        let mut child = command.stdin(Stdio::piped()).spawn().expect("started");
        leaf.place(child.id()).expect("placed in its leaf");
        child.stdin.take().expect("piped").write_all(b"go\n").expect("released");
        child
    }

    fn own_cgroup() -> PathBuf {
        let text = std::fs::read_to_string("/proc/self/cgroup").expect("/proc/self/cgroup");
        let rel = text.lines().find_map(|line| line.strip_prefix("0::")).expect("a v2 path");
        Path::new("/sys/fs/cgroup").join(rel.trim_start_matches('/'))
    }

    fn processes(leaf: &JobLeaf) -> usize {
        std::fs::read_to_string(leaf.dir().join("cgroup.procs"))
            .map_or(0, |procs| procs.lines().count())
    }

    fn populated(dir: &Path) -> bool {
        std::fs::read_to_string(dir.join("cgroup.events"))
            .is_ok_and(|e| e.lines().any(|l| l == "populated 1"))
    }

    fn count(leaf: &JobLeaf, file: &str, key: &str) -> Option<u64> {
        let text = std::fs::read_to_string(leaf.dir().join(file)).ok()?;
        text.lines().find_map(|line| line.strip_prefix(key)?.trim().parse().ok())
    }

    /// Whether `done` holds within ten seconds.
    fn until(done: impl Fn() -> bool) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        done()
    }
}
