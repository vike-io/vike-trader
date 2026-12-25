//! A trainer is its job's child: its output captured as `Command::output` captures it, killed when the job ends,
//! refused once it ended; a thread with no job runs its trainer as before.

use std::time::Duration;

use super::*;

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

#[test]
fn a_trainer_of_a_job_is_captured_as_command_output_captures_it() {
    let job = TrainerJob::default();
    let out = job.capture(|| output(&mut shell("echo out; echo err >&2; exit 3"))).expect("ran");
    assert_eq!(out.stdout, b"out\n");
    assert_eq!(out.stderr, b"err\n");
    assert_eq!(out.status.code(), Some(3));
    assert!(lock(&job.0).running.is_empty(), "an exited trainer is no longer held");
}

/// `sleep 30` ends with success when it is let be, so a failed status within seconds is the kill. `exec`, so the
/// trainer IS the sleep: a trainer is one process, and a shell's own child would hold its pipes after the kill.
#[test]
fn ending_its_job_kills_a_running_trainer_and_refuses_the_next() {
    let job = TrainerJob::default();
    let started = std::time::Instant::now();
    let killed = thread::scope(|scope| {
        let running = scope.spawn(|| job.capture(|| output(&mut shell("exec sleep 30"))));
        while lock(&job.0).running.is_empty() {
            thread::sleep(Duration::from_millis(1));
        }
        job.end();
        running.join().expect("the waiting thread returns")
    });
    assert!(!killed.expect("waited for").status.success(), "killed, not finished");
    assert!(started.elapsed() < Duration::from_secs(10), "at once, not after its 30 s");
    let refused =
        job.capture(|| output(&mut shell("true"))).expect_err("an ended job starts nothing");
    assert_eq!(refused.kind(), io::ErrorKind::Interrupted);
    assert!(output(&mut shell("true")).expect("a thread with no job").status.success());
}

/// A job that ADOPTS its trainers (its host's job's own cgroup, row 4.3b) is handed each one's pid as it starts; a
/// trainer it refuses is stopped and its fit answers that refusal.
#[test]
fn an_adopting_job_is_handed_each_trainer_and_a_refused_one_answers_the_refusal() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&seen);
    let job = TrainerJob::default().adopting(move |pid| {
        lock(&record).push(pid);
        Ok(())
    });
    let out = job.capture(|| output(&mut shell("echo $$"))).expect("ran");
    let pid: u32 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("its pid");
    assert_eq!(*lock(&seen), vec![pid], "the trainer, by its pid");
    let refusing = TrainerJob::default().adopting(|_| Err(io::Error::other("no cgroup")));
    let refused = refusing.capture(|| output(&mut shell("echo ran"))).expect_err("refused");
    assert_eq!(refused.to_string(), "no cgroup");
    assert!(lock(&refusing.0).running.is_empty(), "and it is not held");
}
