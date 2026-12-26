//! [`vike_sandbox::bounded::run`] on real process trees, each check a shell whose grandchild stands for a
//! build's rustc:
//!
//! - **limits**: a grandchild reads its own `RLIMIT_AS` and `RLIMIT_FSIZE` as set, and a write past the file
//!   cap ends its writer with the file at the cap;
//! - **deadline**: a tree still running at its deadline answers `OutOfTime`, and its grandchild is dead;
//! - **the parent's death**: this binary, re-entered as a parent that bounds a tree and then exits without
//!   waiting, leaves no process of that tree alive. Alive before the exit, as the control;
//! - **the environment**: the program gets exactly the variables it was given, none of the guard shell's;
//! - **the cost**: a tree answers the CPU its grandchild burned, and not a parallel tree's.
//!
//! Its own `main` (`harness = false`): the dying parent is this binary started with an argument libtest would
//! refuse. It answers nextest's `--list` itself, as one test.

const NAME: &str = "bounded_tree";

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
    println!("SKIP: a bounded process tree is Linux's; here it refuses by name");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead as _, BufReader};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use vike_sandbox::bounded::{Ended, Limits, run};

    use super::NAME;

    /// The dying parent: `--dying-parent <pid file>`.
    const DYING_PARENT: &str = "--dying-parent";
    /// A tree whose grandchild (`sleep`, standing for a rustc) writes its pid to `$1`, then waits for it.
    const SLEEPER: &str = "sleep 300 & echo $! > \"$1\"; wait";
    const LOOSE: Limits = Limits {
        deadline: Duration::from_secs(600),
        address_space_bytes: 4 << 30,
        file_size_bytes: 1 << 30,
    };

    pub fn main(args: &[String]) {
        if let [mode, pid_file] = args
            && mode == DYING_PARENT
        {
            dying_parent(Path::new(pid_file));
        }
        the_program_gets_exactly_its_environment();
        a_tree_answers_its_own_cpu_and_no_other_trees();
        limits_reach_a_grandchild();
        a_tree_past_its_deadline_dies_whole();
        a_dead_parent_takes_its_tree_with_it();
        println!("{NAME}: ok");
    }

    fn the_program_gets_exactly_its_environment() {
        let mut cmd = Command::new("/usr/bin/env");
        cmd.env_clear().env("VIKE_BOUNDED", "1");
        let Ended::Output { output: out, .. } = run(&cmd, &LOOSE).expect("ran") else {
            panic!("`env` ran out of time");
        };
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "VIKE_BOUNDED=1\n",
            "the program's environment"
        );
        println!("{NAME}: environment ok");
    }

    /// **What a tree cost is its own** (the module doc's "What the tree cost"): two trees at once, each a shell whose
    /// GRANDCHILD burns one CPU-second (perl spins until its own user and system time reach 1 s, however busy the box:
    /// the `times` it asks is a system call, so user time alone would let system time pile up beside it), answer at
    /// least 800 ms each, and neither the other's: the two reaps land close together, and a count shared between them
    /// would read 2 s.
    fn a_tree_answers_its_own_cpu_and_no_other_trees() {
        let burner = "perl -e 'while (1) { my ($u, $s) = times; last if $u + $s >= 1 }'; exit 0";
        let cpu_of = || {
            let Ended::Output { output, cpu_ms } =
                run(&shell(burner, Path::new("unused")), &LOOSE).expect("ran")
            else {
                panic!("the burner ran out of time");
            };
            assert!(output.status.success(), "the burner failed: {output:?}");
            cpu_ms
        };
        let (first, second) = std::thread::scope(|s| {
            let first = s.spawn(cpu_of);
            let second = cpu_of();
            (first.join().expect("the first tree"), second)
        });
        for cpu_ms in [first, second] {
            assert!((800..1900).contains(&cpu_ms), "a tree of one CPU-second answered {cpu_ms} ms");
        }
        println!("{NAME}: cpu ok ({first} ms, {second} ms)");
    }

    fn shell(script: &str, arg: &Path) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script, "sh"]).arg(arg).env("PATH", "/usr/bin:/bin");
        cmd
    }

    fn limits_reach_a_grandchild() {
        let dir = tempfile::tempdir().expect("scratch");
        let file = dir.path().join("big");
        let limits = Limits { address_space_bytes: 3 << 30, file_size_bytes: 1 << 20, ..LOOSE };
        let script = "cat /proc/self/limits; head -c 2097152 /dev/zero > \"$1\"; echo \"wrote=$?\"";
        let Ended::Output { output: out, .. } = run(&shell(script, &file), &limits).expect("ran")
        else {
            panic!("the limits check ran out of time");
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        let row = |name: &str| {
            stdout
                .lines()
                .find(|l| l.starts_with(name))
                .unwrap_or_else(|| panic!("no {name}:\n{stdout}"))
        };
        let both = |line: &str, bytes: u64| {
            line.split_whitespace().filter(|w| *w == bytes.to_string()).count() == 2
        };
        assert!(both(row("Max address space"), 3 << 30), "RLIMIT_AS not inherited:\n{stdout}");
        assert!(both(row("Max file size"), 1 << 20), "RLIMIT_FSIZE not inherited:\n{stdout}");
        assert!(!stdout.contains("wrote=0"), "a write past the file cap succeeded:\n{stdout}");
        let written = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        assert!(written <= 1 << 20, "the file grew past its cap: {written} bytes");
        println!("{NAME}: limits reach a grandchild ok");
    }

    fn a_tree_past_its_deadline_dies_whole() {
        let dir = tempfile::tempdir().expect("scratch");
        let pid_file = dir.path().join("pid");
        let limits = Limits { deadline: Duration::from_secs(2), ..LOOSE };
        let started = Instant::now();
        let ended = run(&shell(SLEEPER, &pid_file), &limits).expect("ran");
        assert!(matches!(ended, Ended::OutOfTime), "a tree past its deadline answered {ended:?}");
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the deadline took {:?}",
            started.elapsed()
        );
        let pid = read_pid(&pid_file);
        assert!(dies(pid), "the grandchild {pid} outlived its tree's deadline");
        println!("{NAME}: deadline ok");
    }

    fn a_dead_parent_takes_its_tree_with_it() {
        let dir = tempfile::tempdir().expect("scratch");
        let pid_file = dir.path().join("pid");
        let mut parent = Command::new(std::env::current_exe().expect("this binary"))
            .arg(DYING_PARENT)
            .arg(&pid_file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the dying parent starts");
        let mut ready = String::new();
        BufReader::new(parent.stdout.take().expect("piped"))
            .read_line(&mut ready)
            .expect("the dying parent says it is ready");
        assert_eq!(ready.trim(), "ready", "the dying parent said {ready:?}");
        let pid = read_pid(&pid_file);
        assert!(
            alive(pid),
            "the control: the grandchild {pid} is not running while its parent lives"
        );
        drop(parent.stdin.take());
        let status = parent.wait().expect("the dying parent ends");
        assert!(status.success(), "the dying parent ended {status}");
        assert!(dies(pid), "the grandchild {pid} outlived the parent that bounded its tree");
        println!("{NAME}: the parent's death ok");
    }

    /// Bound a sleeper tree on a thread, say `ready` once its grandchild runs, and exit when stdin ends,
    /// the tree still running: nothing but the process's own end closes the guard's pipe.
    fn dying_parent(pid_file: &Path) -> ! {
        let cmd = shell(SLEEPER, pid_file);
        std::thread::spawn(move || run(&cmd, &LOOSE));
        let _ = read_pid(pid_file);
        println!("ready");
        let _ = std::io::stdin().read_line(&mut String::new());
        std::process::exit(0)
    }

    /// The pid a sleeper tree wrote, once whole (a line), within 30 s.
    fn read_pid(file: &Path) -> u32 {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(text) = std::fs::read_to_string(file)
                && text.ends_with('\n')
            {
                return text.trim().parse().expect("a pid");
            }
            assert!(Instant::now() < until, "no pid in {} after 30 s", file.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whether `pid` runs: listed, and not a zombie (one killed and not yet reaped).
    fn alive(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| stat.rsplit_once(") ").map(|(_, rest)| !rest.starts_with('Z')))
            .unwrap_or(false)
    }

    /// Whether `pid` stops running within 10 s.
    fn dies(pid: u32) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while alive(pid) {
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }
}
