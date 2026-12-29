//! `vike-trader journal move-aside DIR --to DEST` — the deploy's move of a journal its new build cannot read
//! (`deploy/docker/vikectl`'s `move_journal_aside`, on the owner's `allow_journal_move`), made as the boot makes its
//! own move aside: the journal's stream file read under its lock, the directory renamed to DEST, and DEST recorded as
//! the PREDECESSOR of the fresh journal at DIR by the one writer of a predecessor
//! (`vike_journal::JournalExecutionStream::record_predecessor`), so the new build's publisher still sends what the
//! datahub had not stored of the moved journal (decision 0295).
//!
//! Hidden from `--help`: a deploy step, not a reading tool. It refuses, nothing moved, a relative path (the stream
//! file names where the journal went, and a daemon in another working directory reads it), a DIR that is no
//! directory, a DEST that exists, a journal a live writer holds (`vike_journal::lock::JournalLock`) and a stream file
//! that does not read (a fresh one would lose the journal's id, its floor and its undrained predecessors; the boot
//! refuses the same). A predecessor not written after the rename fails the verb with the journal moved: the deploy then
//! moves it back (`deploy/docker/vikectl`'s `journal_back`).
//!
//! shortcut: the predecessor is recorded whatever the moved journal's format, and a build whose stream reader no longer
//! reads that format (`crates/vike-journal/src/format.rs`'s `MIN_READ_ONLY_VERSION`) would stall its publisher on it;
//! refuse such a journal here when a floor step raises that.

use std::path::PathBuf;
use std::process::ExitCode;

use vike_journal::JournalExecutionStream;
use vike_journal::lock::JournalLock;

use super::BIN;
use crate::cmd::args;
use crate::exit::Exit;

#[derive(clap::Args, Debug)]
pub(super) struct MoveAsideArgs {
    #[arg(
        value_name = "DIR",
        help = "the journal directory (config.journal_dir), an absolute path"
    )]
    dir: PathBuf,
    #[arg(
        long,
        value_name = "DEST",
        help = "where it goes: an absolute path that does not exist yet"
    )]
    to: PathBuf,
}

pub(super) fn run(a: &MoveAsideArgs) -> ExitCode {
    if !a.dir.is_absolute() || !a.to.is_absolute() {
        return args::refuse(
            BIN,
            format!(
                "move-aside takes absolute paths ({} --to {}): the stream file names where the journal went, and a \
                 daemon in another working directory reads it",
                a.dir.display(),
                a.to.display()
            ),
        );
    }
    let (dir, to) = (a.dir.as_path(), a.to.as_path());
    if !dir.is_dir() {
        return failed(format_args!(
            "{} is no journal directory; nothing was moved",
            dir.display()
        ));
    }
    if to.exists() {
        return failed(format_args!("{} exists already; nothing was moved", to.display()));
    }
    let lock = match JournalLock::acquire(dir) {
        Ok(lock) => lock,
        Err(e) => {
            return failed(format_args!(
                "the journal at {} is not free: {e}; nothing was moved",
                dir.display()
            ));
        }
    };
    let stream = match JournalExecutionStream::load(dir) {
        Ok(stream) => stream,
        Err(e) => return failed(format_args!("{e}; nothing was moved")),
    };
    // released before the rename, as the boot's move does: Windows renames no directory with a handle open inside
    drop(lock);
    if let Err(e) = std::fs::rename(dir, to) {
        return failed(format_args!("could not move {} to {}: {e}", dir.display(), to.display()));
    }
    let (journal_id, recorded) = JournalExecutionStream::record_predecessor(dir, to, stream);
    if let Err(e) = recorded {
        return failed(format_args!(
            "the journal IS moved to {}, but it is not recorded as the predecessor of {} ({e}): the new build would \
             never send what the datahub had not stored of journal {journal_id}",
            to.display(),
            dir.display()
        ));
    }
    println!(
        "journal moved aside: {} -> {}; {} names it as its predecessor {journal_id}, so what the datahub had not stored \
         of it is still sent",
        dir.display(),
        to.display(),
        dir.join(JournalExecutionStream::FILE).display()
    );
    Exit::Ok.into()
}

/// Say why the move stopped, where it stopped (as `show` says its failures), and fail the verb.
fn failed(words: std::fmt::Arguments) -> ExitCode {
    eprintln!("{BIN} move-aside: {words}");
    Exit::Failed.into()
}
