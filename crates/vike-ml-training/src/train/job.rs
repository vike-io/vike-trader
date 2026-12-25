//! [`TrainerJob`]: the JOB a trainer process runs for. Every LightGBM or network-trainer run a learner starts
//! while a job is its thread's ([`TrainerJob::capture`]) is that job's CHILD until it exits: [`TrainerJob::end`]
//! kills every one still running and refuses any new one, so no fit outlives the job it trains for, and a job
//! that ends (finished, failed or stopped) waits for no trainer.
//!
//! **Which job.** The job is THIS THREAD's, set by the host on each thread that answers the job's fits, so no
//! learner constructor names one and a learner built for one job serves only it (the shape of
//! `vike_rhai::ScriptOutput`, a run's script output). A thread with no job runs its trainer exactly as before
//! (`Command::output`). The host also decides how many fits run at once: one trainer per thread it answers on.
//! A host whose job has a cgroup of its own hands each trainer there as it starts ([`TrainerJob::adopting`]).
//!
//! **How a held trainer is waited for.** Its exit is looked at every [`POLL`] rather than waited on, because the
//! job must be able to kill it meanwhile, and only the owner of a `Child` may kill it without the risk of
//! signalling a reaped pid's successor (`Child::kill` on a reaped child signals nothing). A trainer is ONE process
//! (LightGBM, the network trainer): a child of its own would hold the captured pipes open past the kill.

use std::cell::RefCell;
use std::io::{self, Read};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use vike_utility::mutex::lock;

/// How often a trainer its job holds is looked at: its exit is seen at most this late.
const POLL: Duration = Duration::from_millis(5);

/// What a trainer asked for after its job ended answers (`io::ErrorKind::Interrupted`).
const ENDED: &str = "the job this trainer would run for has ended";

thread_local! {
    /// The job this thread's trainers run for ([`TrainerJob::capture`]).
    static CURRENT: RefCell<Option<TrainerJob>> = const { RefCell::new(None) };
}

/// One job's trainer processes (the module doc). A clone is the same job.
#[derive(Clone, Default)]
pub struct TrainerJob(Arc<Mutex<Held>>, Option<Adopt>);

/// What each trainer's pid is handed the moment it started, before it trains ([`TrainerJob::adopting`]): its host's
/// job's own cgroup, so the trainer counts against the job's caps. Its refusal stops the trainer.
type Adopt = Arc<dyn Fn(u32) -> io::Result<()> + Send + Sync>;

/// What a job holds: whether it ended, and its trainers still running.
#[derive(Debug, Default)]
struct Held {
    ended: bool,
    running: Vec<Arc<Mutex<Child>>>,
}

impl TrainerJob {
    /// This job, with `adopt` handed each trainer's pid as it starts (the host's job's own cgroup, the research-cloud
    /// plan's row 4.3b): a trainer it refuses is killed and its fit answers that refusal.
    #[must_use]
    pub fn adopting(self, adopt: impl Fn(u32) -> io::Result<()> + Send + Sync + 'static) -> Self {
        TrainerJob(self.0, Some(Arc::new(adopt)))
    }

    /// Run `work` with this job as this thread's: every trainer a learner starts on this thread meanwhile is the
    /// job's. The job before it is this thread's again afterwards (unwinding too).
    pub fn capture<R>(&self, work: impl FnOnce() -> R) -> R {
        struct Restore(Option<TrainerJob>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _restore = Restore(CURRENT.replace(Some(self.clone())));
        work()
    }

    /// End the job: every trainer it holds is killed now, and none starts for it again.
    pub fn end(&self) {
        let mut held = lock(&self.0);
        held.ended = true;
        for child in &held.running {
            let _ = lock(child).kill();
        }
    }

    /// `command` run as one of this job's trainers ([`output`]).
    fn output(&self, command: &mut Command) -> io::Result<Output> {
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // Started under the job's lock, so a trainer either starts before `end` (which then kills it) or not at all.
        let child = {
            let mut held = lock(&self.0);
            if held.ended {
                return Err(io::Error::new(io::ErrorKind::Interrupted, ENDED));
            }
            let mut child = command.spawn()?;
            if let Some(Err(e)) = self.1.as_ref().map(|adopt| adopt(child.id())) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            let child = Arc::new(Mutex::new(child));
            held.running.push(Arc::clone(&child));
            child
        };
        let (stdout, stderr) = {
            let mut started = lock(&child);
            (started.stdout.take(), started.stderr.take())
        };
        let (status, stdout, stderr) = thread::scope(|scope| {
            // Both pipes drained while it runs, as `Command::output` drains them: a full pipe would stall it.
            let out = scope.spawn(|| drain(stdout));
            let err = scope.spawn(|| drain(stderr));
            let status = loop {
                let mut running = lock(&child);
                match running.try_wait() {
                    Ok(Some(status)) => break Ok(status),
                    Ok(None) => {}
                    Err(e) => {
                        let _ = running.kill();
                        let _ = running.wait();
                        break Err(e);
                    }
                }
                drop(running);
                thread::sleep(POLL);
            };
            (status, out.join().unwrap_or_default(), err.join().unwrap_or_default())
        });
        lock(&self.0).running.retain(|held| !Arc::ptr_eq(held, &child));
        Ok(Output { status: status?, stdout, stderr })
    }
}

/// `command` run to its exit with its stdout and stderr captured, as `Command::output` runs it: as a child of
/// this thread's job when it has one ([`TrainerJob::capture`]), killed if the job ends meanwhile.
///
/// # Errors
/// The spawn's or the wait's, or `io::ErrorKind::Interrupted` once this thread's job has ended.
pub(crate) fn output(command: &mut Command) -> io::Result<Output> {
    match CURRENT.with_borrow(Clone::clone) {
        Some(job) => job.output(command),
        None => command.output(),
    }
}

/// Everything `pipe` yields until it closes.
fn drain(pipe: Option<impl Read>) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut bytes);
    }
    bytes
}

#[cfg(test)]
#[cfg(unix)]
#[path = "job_tests.rs"]
mod job_tests;
