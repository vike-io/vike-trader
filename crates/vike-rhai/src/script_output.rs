//! **A run's script output**: what a script's `print` and `debug` write while a run holds one, kept for that run in
//! memory up to [`SCRIPT_OUTPUT_CAP`] bytes and written beside it as ONE file (the backtesthub's saved run,
//! `vike_runs::SCRIPT_OUTPUT_FILE`), never into the host's log.
//!
//! ⚠ **Why not the log.** Without one, `crate::engine::host`'s `redirect_script_output` sends a `print` to the
//! `tracing` facade, so a script on a shared daemon writes lines into that daemon's log: lines that can look like the
//! daemon's own (an `ERROR` it never raised), and that travel in a support bundle. A run that holds a [`ScriptOutput`]
//! keeps them as its own file instead.
//!
//! **Which run.** The output is THIS THREAD's ([`ScriptOutput::capture`]): an engine reads it when it is BUILT, so a
//! strategy, a user indicator and a study built inside the capture write into it for as long as they live. A run
//! whose strategies are built on other threads carries it there itself (`vike_backtest`'s search pool sets it on each
//! worker, [`ScriptOutput::set_current`]). The live core installs none, so a mount there writes to `tracing` as before.
//!
//! The same buffer takes a sandboxed child's stdout and stderr, which the backtesthub's relay feeds it
//! ([`ScriptOutput::push`]): one file per run whichever language wrote it. Inside that child a Rhai backtest's output
//! is [`ScriptOutput::to_stderr`], which keeps nothing and writes every byte to the child's stderr as it comes, so the
//! parent's buffer applies the one cap.
//!
//! **The cap** keeps the FIRST [`SCRIPT_OUTPUT_CAP`] bytes and counts the rest, so a `print` per bar over a long run
//! costs a bounded file; a cut output ends with a line that says how much was not kept, and is no longer than the cap
//! with that line in it ([`ScriptOutput::file_bytes`]).

use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};

/// The most bytes of script output one run keeps (1 MiB): the first ones, the rest counted ([`ScriptOutput`]).
pub const SCRIPT_OUTPUT_CAP: usize = 1 << 20;

/// The room a cut output's last line takes inside [`SCRIPT_OUTPUT_CAP`] ([`ScriptOutput::file_bytes`]): a line break,
/// the line's words and a `u64` count fit it.
const CUT_LINE_ROOM: usize = 128;

thread_local! {
    /// The script output of the run this thread works for ([`ScriptOutput::capture`], [`ScriptOutput::set_current`]).
    static CURRENT: RefCell<Option<ScriptOutput>> = const { RefCell::new(None) };
}

/// One run's script output, shared by every engine and thread of the run (a clone is the same buffer).
#[derive(Clone, Debug, Default)]
pub struct ScriptOutput(Arc<Mutex<Kept>>);

/// What a [`ScriptOutput`] holds: the kept bytes, and how many more were written past the cap.
#[derive(Debug, Default)]
struct Kept {
    bytes: Vec<u8>,
    cut: u64,
    /// Nothing kept: every byte goes to this process's stderr as it is written ([`ScriptOutput::to_stderr`]).
    to_stderr: bool,
}

impl ScriptOutput {
    /// An output that keeps nothing and writes every byte to this process's stderr as it comes: a sandboxed
    /// backtest child's, whose stderr its parent's relay [`Self::push`]es into the run's own output, cap and all.
    #[must_use]
    pub fn to_stderr() -> Self {
        Self(Arc::new(Mutex::new(Kept { to_stderr: true, ..Kept::default() })))
    }

    /// Append `bytes`: what fits under [`SCRIPT_OUTPUT_CAP`] is kept, the rest only counted.
    pub fn push(&self, bytes: &[u8]) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.to_stderr {
            // Under the lock, so the lines of a run's several threads stay whole.
            let _ = std::io::Write::write_all(&mut std::io::stderr(), bytes);
            return;
        }
        let room = SCRIPT_OUTPUT_CAP.saturating_sub(kept.bytes.len()).min(bytes.len());
        kept.bytes.extend_from_slice(&bytes[..room]);
        kept.cut += (bytes.len() - room) as u64;
    }

    /// Append `text` as one line.
    pub fn line(&self, text: &str) {
        self.push(format!("{text}\n").as_bytes());
    }

    /// The file's bytes, never more than [`SCRIPT_OUTPUT_CAP`]: `None` when nothing was written; an output past the cap
    /// ends with a line saying how many bytes were not kept.
    pub fn file_bytes(&self) -> Option<Vec<u8>> {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.bytes.is_empty() && kept.cut == 0 {
            return None;
        }
        let mut file = kept.bytes.clone();
        if kept.cut > 0 {
            // The last line takes its room from the kept bytes, and no character is left cut in half: a reader's limit
            // is the same 1 MiB of text (`crates/vike-backtesthub-client/src/home_files.rs`'s `HOME_FILE_MAX_BYTES`),
            // so a file one line longer than the cap, or ending in half a character, is a log nobody can read.
            let mut keep = file.len().min(SCRIPT_OUTPUT_CAP - CUT_LINE_ROOM);
            for _ in 0..3 {
                if file.get(keep).is_some_and(|byte| byte & 0xC0 == 0x80) {
                    keep -= 1;
                }
            }
            let cut = kept.cut + (file.len() - keep) as u64;
            file.truncate(keep);
            if !file.ends_with(b"\n") {
                file.push(b'\n');
            }
            let cut = format!(
                "[script output cut: {cut} more bytes past the {SCRIPT_OUTPUT_CAP}-byte cap were not kept]\n"
            );
            file.extend_from_slice(cut.as_bytes());
        }
        Some(file)
    }

    /// Run `run` with this output as this thread's, the one before it restored afterwards (unwinding too).
    pub fn capture<R>(&self, run: impl FnOnce() -> R) -> R {
        struct Restore(Option<ScriptOutput>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _restore = Restore(CURRENT.replace(Some(self.clone())));
        run()
    }

    /// This thread's output, if the run it works for holds one.
    pub fn current() -> Option<Self> {
        CURRENT.with_borrow(Clone::clone)
    }

    /// Make `output` this thread's for the rest of its life: what a worker pool built for one run sets on each of its
    /// threads as it starts.
    pub fn set_current(output: Option<Self>) {
        CURRENT.set(output);
    }
}

#[path = "script_output_tests.rs"]
#[cfg(test)]
mod script_output_tests;
