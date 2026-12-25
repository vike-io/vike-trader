//! The ORDER builds take a work directory's `build.lock` in (row 7.2 of the research-cloud plan): a waiting
//! [`Priority::Live`] build goes before an [`Priority::Owner`] one, which goes before a [`Priority::User`] one,
//! and within a priority they go in the order they arrived. `crate::render`'s `build_artifact` takes its
//! [`Turn`] here before the file lock and holds it until the lock is released.
//!
//! ⚠ **A running build is never stopped for a waiting one.** A live mount's build that arrives while a user's
//! runs waits for it to end: by itself, or at its deadline (`crate::jail::BUILD_LIMITS`), which is the most a
//! build can make a live one wait. Stopping it would throw away cargo's half-built units, and the next build
//! of that folder would pay them again.
//!
//! ⚠ **The order is THIS PROCESS's.** The builder service is one process, and its connections are its threads,
//! so every build it serves is ordered here. Another process building into the same folder (the deploy's
//! prebuild, a test) still waits on the file lock, which serves in no stated order.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use crate::builder::Priority;

/// Who holds and who waits, for every work directory of this process.
struct Queue {
    /// The next arrival's number.
    arrivals: u64,
    /// The work directories whose turn is taken.
    held: BTreeSet<PathBuf>,
    /// Who waits, each `(work directory, priority, arrival)`: the first of a directory's is next.
    waiting: BTreeSet<(PathBuf, Priority, u64)>,
}

static QUEUE: Mutex<Queue> =
    Mutex::new(Queue { arrivals: 0, held: BTreeSet::new(), waiting: BTreeSet::new() });
static TURN_ENDED: Condvar = Condvar::new();

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A build's turn at its work directory: held until dropped.
pub(crate) struct Turn {
    dir: PathBuf,
}

impl Drop for Turn {
    fn drop(&mut self) {
        queue().held.remove(&self.dir);
        TURN_ENDED.notify_all();
    }
}

/// Wait for `dir`'s turn at `priority` (the module doc's order), and take it.
pub(crate) fn take_turn(dir: &Path, priority: Priority) -> Turn {
    let mut q = queue();
    let me = (dir.to_path_buf(), priority, q.arrivals);
    q.arrivals += 1;
    q.waiting.insert(me.clone());
    while q.held.contains(dir) || next_of(&q, dir) != Some(&me) {
        q = TURN_ENDED.wait(q).unwrap_or_else(PoisonError::into_inner);
    }
    q.waiting.remove(&me);
    q.held.insert(dir.to_path_buf());
    Turn { dir: dir.to_path_buf() }
}

/// The first waiter of `dir`, by priority then arrival.
fn next_of<'a>(q: &'a Queue, dir: &Path) -> Option<&'a (PathBuf, Priority, u64)> {
    q.waiting.range((dir.to_path_buf(), Priority::Live, 0)..).next().filter(|(d, ..)| d == dir)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    use super::*;

    fn waiting_at(dir: &Path) -> usize {
        queue().waiting.iter().filter(|(d, ..)| d == dir).count()
    }

    /// Three builds queue behind a running one, a user's first, then an owner's, then a live one: they are
    /// served live, owner, user. A second user's, queued last, goes after the first user's. Another work
    /// directory's turn is not held up by any of them.
    #[test]
    fn a_waiting_live_build_goes_first_then_owner_then_user_each_in_arrival_order() {
        let dir = Path::new("/queue-test/work-a");
        let running = take_turn(dir, Priority::User);
        let (served, order) = channel();
        let waiters: Vec<_> = [
            ("user-1", Priority::User),
            ("owner", Priority::Owner),
            ("live", Priority::Live),
            ("user-2", Priority::User),
        ]
        .into_iter()
        .enumerate()
        .map(|(n, (name, priority))| {
            let served = served.clone();
            let thread = std::thread::spawn(move || {
                let _turn = take_turn(dir, priority);
                served.send(name).expect("the test listens");
            });
            // Each waits before the next arrives, so the arrival order is the listed one.
            let until = Instant::now() + Duration::from_secs(10);
            while waiting_at(dir) < n + 1 {
                assert!(Instant::now() < until, "{name} never queued");
                std::thread::yield_now();
            }
            thread
        })
        .collect();
        let elsewhere = take_turn(Path::new("/queue-test/work-b"), Priority::User);
        drop(elsewhere);
        drop(running);
        for thread in waiters {
            thread.join().expect("a waiter ended");
        }
        let order: Vec<&str> = order.try_iter().collect();
        assert_eq!(order, ["live", "owner", "user-1", "user-2"]);
    }
}
