//! Why a Studio run FAILED ([`RunError`]), and the one worker-thread spawn every Studio caller waits on. A server's
//! failed run crosses as its refusal, `vike_backtesthub_client::refusals::RefusalBacktesthubRun` (`strategy: ` and
//! the words), as the hubs' refusal frame under its id since protocol 10.
//!
//! ⚠ The single run's `RunOutcome` and a sweep's `StudioParamscan`/`ParamscanEntry` stood here, the answers of the
//! server's Studio pipeline; they went with the Studio's three verbs (the research-cloud plan's row 5.4): a Studio run
//! is a profile run, answered by the profile verbs' summaries (`vike_backtesthub_client::summary`).

use std::sync::mpsc::{Receiver, channel};

/// Why a Run could not produce a result.
#[derive(Debug, Clone)]
pub enum RunError {
    /// The Rhai script failed to compile (parse/compile error, line/col in the message).
    Compile(String),
    /// The data slice could not be loaded, or yielded no bars/ticks.
    Data(String),
    /// A NATIVE strategy could not be built: an unknown registry name, or a params table the
    /// registry rejected. The native twin of [`RunError::Compile`] — kept a separate variant so
    /// the UI can say "no such strategy" instead of "compile error".
    Strategy(String),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Compile(msg) => write!(f, "compile error: {msg}"),
            RunError::Data(msg) => write!(f, "{msg}"),
            RunError::Strategy(msg) => write!(f, "strategy error: {msg}"),
        }
    }
}

impl std::error::Error for RunError {}

/// Spawn `f` on a worker thread; its single return value arrives on the returned receiver. The ONE
/// `channel()` + `thread::spawn` + `tx.send(f())` site behind the study runner and every
/// `vike-studio` worker (the remote backend's spawns, Compare all's included, `StudioChatPane::send`) —
/// the UI polls the receiver with `try_recv()` each frame so the work never blocks the egui update
/// loop.
pub fn spawn_outcome<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("ui-studio-job".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .expect("spawn outcome thread");
    rx
}
