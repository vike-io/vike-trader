//! **Whose panic it is** (the refusal frame's spec, v8 I8): [`StrategyPanic`], a STRATEGY's panic payload, the one
//! source of [`crate::Foreign::panic`], built only by [`StrategyPanic::catch`] (around `catch_unwind`) and
//! [`StrategyPanic::join`] (around `JoinHandle::join`). A strategy's call runs our host code inside it, so the site
//! cannot tell by where it catches: a chained panic hook records each panic's file, and a file with a `crates/vike-`
//! segment is OURS ([`PanicCaught::Ours`], its payload for the log only), anything else the strategy's.
//!
//! The hook is installed once, at the first `catch` or `join`, by `take_hook` then `set_hook`, so the hook before it
//! (`vike_log`'s) still runs. Bounds: template glue a build copies into a strategy's folder reads as the strategy's,
//! and a joined thread that panicked before the hook was installed has no record, so it reads as the strategy's too
//! (a strategy thread is joined by a process that caught or joined before, or calls `catch` inside the thread).

use std::any::Any;
use std::panic::{self, UnwindSafe};
use std::sync::{Mutex, Once, PoisonError};
use std::thread::{JoinHandle, ThreadId};

/// A strategy's panic: its payload's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategyPanic(Box<str>);

/// What a caught panic was: a strategy's, whose words may travel ([`crate::Foreign::panic`]), or ours, whose words
/// go to the log and never into a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanicCaught {
    /// The strategy's code panicked.
    Strategy(StrategyPanic),
    /// Our own code panicked: its payload, for the log.
    Ours(String),
}

/// The newest panics' (thread, ours) records, the oldest dropped past [`RECORDS`].
static PANICS: Mutex<Vec<(ThreadId, bool)>> = Mutex::new(Vec::new());
const RECORDS: usize = 64;
static HOOK: Once = Once::new();

impl StrategyPanic {
    /// `call`, a strategy's, with its panic caught and sorted.
    ///
    /// # Errors
    /// The caught panic: the strategy's, or ours.
    pub fn catch<T>(call: impl FnOnce() -> T + UnwindSafe) -> Result<T, PanicCaught> {
        install_hook();
        panic::catch_unwind(call).map_err(|payload| sort(std::thread::current().id(), &*payload))
    }

    /// `handle`'s thread, a strategy's, joined, its panic sorted.
    ///
    /// # Errors
    /// The joined thread's panic: the strategy's, or ours.
    pub fn join<T>(handle: JoinHandle<T>) -> Result<T, PanicCaught> {
        install_hook();
        let thread = handle.thread().id();
        handle.join().map_err(|payload| sort(thread, &*payload))
    }

    pub(crate) fn words(&self) -> &str {
        &self.0
    }
}

fn install_hook() {
    HOOK.call_once(|| {
        let before = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            let ours = info.location().is_some_and(|at| is_ours(at.file()));
            let mut panics = PANICS.lock().unwrap_or_else(PoisonError::into_inner);
            if panics.len() == RECORDS {
                panics.remove(0);
            }
            panics.push((std::thread::current().id(), ours));
            drop(panics);
            before(info);
        }));
    });
}

/// A file of this workspace's crates.
fn is_ours(file: &str) -> bool {
    file.contains("crates/vike-") || file.contains("crates\\vike-")
}

/// `payload`, caught on `thread`, as the strategy's or ours by the newest record of that thread.
fn sort(thread: ThreadId, payload: &(dyn Any + Send)) -> PanicCaught {
    let words = payload
        .downcast_ref::<&str>()
        .map(|words| (*words).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| String::from("Box<dyn Any>"));
    let mut panics = PANICS.lock().unwrap_or_else(PoisonError::into_inner);
    let ours =
        panics.iter().rposition(|(of, _)| *of == thread).is_some_and(|at| panics.remove(at).1);
    if ours { PanicCaught::Ours(words) } else { PanicCaught::Strategy(StrategyPanic(words.into())) }
}

#[cfg(test)]
mod tests {
    use super::{PanicCaught, StrategyPanic, is_ours};

    #[test]
    fn a_panic_in_this_workspace_is_ours() {
        // no real file: a path the tree holds would read, to the CI planner, as one this crate reads as text
        assert!(is_ours("crates/vike-planned/src/no_such_file.rs"));
        assert!(is_ours("C:\\Projects\\x\\crates\\vike-errors\\src\\lib.rs"));
        assert!(!is_ours("strategies/momentum/src/lib.rs"));
        // this test's own file is under crates/vike-errors, so its panic is ours
        let caught = StrategyPanic::catch(|| panic!("ours"));
        assert_eq!(caught, Err(PanicCaught::Ours(String::from("ours"))));
        let joined = StrategyPanic::join(std::thread::spawn(|| -> u8 { panic!("ours too") }));
        assert_eq!(joined, Err(PanicCaught::Ours(String::from("ours too"))));
        assert_eq!(StrategyPanic::catch(|| 7), Ok(7));
    }
}
