//! `vike-trader journal show <PATH>` — the command journal, ONE readable line per record, for a person. Its hidden
//! sibling `journal move-aside` is a deploy step that WRITES: [`move_aside`]'s module doc.
//!
//! The journal is binary (named msgpack for formats 34..=38, the typed rows of format 39, decision 0316); readability
//! belongs to the display (the owner, 2026-12-02). Each record is decoded by `vike_journal`'s own reader, so its field
//! names come from the schema and its words from the segment's dictionary and the venue code table, then printed as
//! one JSON object: `seq` and `kind` first, then the record's fields by name. The SAME record prints the SAME line from
//! a named segment and a typed one (`tests::a_named_and_a_typed_segment_print_the_same_lines`).
//!
//! `PATH` is a journal directory (its segments in index order) or one segment file. `--from SEQ` starts at that
//! sequence, `--kind KIND` keeps one record kind (the word a line prints: `Command`, `Snapshot`, `ExecutionReport`,
//! ...), `--limit N` stops after N lines.
//!
//! ⚠ READ-ONLY, and safe beside a live core: it reads files and nothing else (`vike_journal::Journal::walk_segment`),
//! takes no lock, writes, moves or repairs nothing, reads no setting and dials nothing. A walk that stops early (the
//! live segment's frame not yet whole, or a damaged one) is said on stderr, with the file and the cause, and the
//! lines before it stand. Each line is printed as its record is decoded, never after the rest of its segment: a
//! refusal's words are handles into a bounded text table that a whole segment's newer texts would empty
//! (`tests::a_segment_of_more_refusals_than_the_text_table_holds_prints_every_ones_words`).

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use vike_journal::{Journal, JournalRecord};
use vike_model::orders::client_id::with_order_table;
use vike_order_sessions::OrderSessions;

use crate::cmd::args;
use crate::exit::Exit;

mod move_aside;

/// The program name this verb is read under.
const BIN: &str = "vike-trader journal";

#[derive(clap::Parser, Debug)]
#[command(
    about = "Read the command journal as one readable line per record (show, which writes nothing)",
    after_help = "Every format reads the same way: the binary segments a node writes are decoded by this \
                  build's own reader. `show` takes no lock and changes no file, so it is safe beside a running \
                  node."
)]
struct Cli {
    #[command(subcommand)]
    sub: Sub,
}

#[derive(clap::Subcommand, Debug)]
enum Sub {
    /// Print every record of a journal directory or of one segment file as one JSON line: `seq`, `kind`, then the
    /// record's fields by name, its words resolved (symbols, venues, accounts, order ids).
    Show(ShowArgs),
    /// For a deploy (`vikectl`): move the journal at DIR aside to DEST, recorded as the predecessor of the fresh journal
    /// at DIR, as the boot's own move aside records one.
    #[command(hide = true)]
    MoveAside(move_aside::MoveAsideArgs),
}

#[derive(clap::Args, Debug)]
struct ShowArgs {
    #[arg(
        value_name = "PATH",
        help = "a journal directory (config.journal_dir) or one journal-NNNNNNNN.vjl file"
    )]
    path: PathBuf,
    #[arg(
        long,
        value_name = "SEQ",
        help = "start at this sequence (the records before it are not printed)"
    )]
    from: Option<u64>,
    #[arg(
        long,
        value_name = "KIND",
        help = "print only this record kind, the word a line's `kind` holds (Command, Snapshot, ExecutionReport, ...)"
    )]
    kind: Option<String>,
    #[arg(long, value_name = "N", help = "stop after N lines")]
    limit: Option<usize>,
}

/// This verb as a `clap` command, for the help before the boot and the published reference.
pub(crate) fn command() -> clap::Command {
    args::command::<Cli>(BIN)
}

pub(crate) fn run(argv: impl Iterator<Item = String>) -> ExitCode {
    let a = match args::parse::<Cli, _, _>(BIN, argv) {
        Ok(Cli { sub: Sub::Show(a) }) => a,
        Ok(Cli { sub: Sub::MoveAside(m) }) => return move_aside::run(&m),
        Err(stop) => return args::finish(&stop),
    };
    let segments = if a.path.is_dir() {
        match Journal::segment_paths(&a.path) {
            Ok(paths) => paths,
            Err(e) => {
                eprintln!("{BIN}: {}: {e}", a.path.display());
                return Exit::Failed.into();
            }
        }
    } else if a.path.is_file() {
        vec![a.path.clone()]
    } else {
        return args::refuse(
            BIN,
            format!("{}: no such journal directory or segment file", a.path.display()),
        );
    };
    let mut stdout = std::io::stdout().lock();
    match show(&segments, &a, &mut stdout, &mut std::io::stderr()) {
        Ok(()) => Exit::Ok.into(),
        Err(e) => {
            eprintln!("{BIN}: {e}");
            Exit::Failed.into()
        }
    }
}

/// Print `segments`' records, in order, as [`line`]s under `a`'s filters. A segment whose walk stopped early is said
/// on `notes` and the next one is read. An order key a record carries is read into one table and printed through it.
fn show(
    segments: &[PathBuf],
    a: &ShowArgs,
    out: &mut dyn std::io::Write,
    notes: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    let mut printed = 0usize;
    // the dump's own table: each id is read into it and said from it, here only
    let sessions = std::sync::Arc::new(OrderSessions::new());
    for (pos, path) in segments.iter().enumerate() {
        // each record is printed as it is decoded, never after the rest of its segment: its error's texts are handles
        // into a bounded table that a whole segment's newer texts would empty (`Journal::walk_segment`)
        let (mut done, mut failed) = (false, None);
        let (records, halt) = Journal::walk_segment(path, &sessions, |record| {
            if a.limit.is_some_and(|n| printed >= n) {
                done = true;
                return false;
            }
            if a.from.is_some_and(|from| vike_journal::record_sequence(&record) < from) {
                return true;
            }
            let Some((kind, text)) = with_order_table(&sessions, || line(&record)) else {
                return true;
            };
            if a.kind.as_deref().is_some_and(|want| want != kind) {
                return true;
            }
            if let Err(e) = writeln!(out, "{text}") {
                failed = Some(e);
                return false;
            }
            printed += 1;
            true
        })?;
        if let Some(e) = failed {
            return Err(e);
        }
        if done {
            return Ok(());
        }
        if let Some(cause) = halt {
            let last = pos + 1 == segments.len();
            writeln!(
                notes,
                "{}: reading stopped after {} record(s): {} ({}){}",
                path.display(),
                records,
                cause.as_str(),
                cause.reading(),
                if last {
                    "; the newest segment of a running node may end in a frame not yet written"
                } else {
                    ""
                },
            )?;
        }
    }
    Ok(())
}

/// One record as `(kind, line)`: `{"seq":N,"kind":"<variant>", <the record's other fields by name>}`, the fields in
/// the order the schema's JSON keys sort, its order ids said in the table in scope. `None` for a record that does not
/// serialize (none does).
fn line(record: &JournalRecord) -> Option<(String, String)> {
    let serde_json::Value::Object(outer) = serde_json::to_value(record).ok()? else { return None };
    let (kind, body) = outer.into_iter().next()?;
    let serde_json::Value::Object(fields) = body else { return None };
    let mut text = format!(
        "{{\"seq\":{},\"kind\":{}",
        vike_journal::record_sequence(record),
        serde_json::Value::from(kind.as_str())
    );
    for (key, value) in fields.iter().filter(|(key, _)| key.as_str() != "sequence") {
        let _ = write!(text, ",{}:{value}", serde_json::Value::from(key.as_str()));
    }
    text.push('}');
    Some((kind, text))
}

#[cfg(test)]
#[path = "journal_tests.rs"]
mod tests;
