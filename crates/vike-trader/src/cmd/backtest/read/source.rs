//! **Where a run verb reads its runs: the backtest server, or with `--local` this machine** (the research-cloud plan's
//! row 4.5): `ls`, `show`, `diff`, `gate`, `tag` and `prune` read and write the SERVER's runs, as the Studio does. One
//! reader on the wire serves the CLI, the Studio and MCP: `Request::ListRuns` asked `whole` (every run's manifest and the
//! documents it holds, every mark) and `Request::ReadRunArtifact` (a run's own documents), beside `Request::TagRun` and
//! `Request::ListPrunableRuns` (`vike_backtesthub_client::proto::FEATURE_RUN_READS`; an older server is refused here,
//! nothing sent).
//!
//! **The verbs keep their one implementation over a run directory, and this is its one source.** [`RunSource::open`]
//! reads every page of the server's runs into a [`RunScan`] whose run directories sit in a scratch folder of this
//! process (`<project>/tmp`, else the system's; [`ScratchDir`] removes it when the verb ends) and writes the server's
//! marks there, so a selector resolves exactly as it did over a local folder; [`RunSource::fetch`] copies in the
//! documents a verb reads of the runs it chose. The scan's root is the server, by address, so every "no runs under …"
//! names it. ⚠ `show`'s `dir` is therefore that scratch copy: the server sends no folder of its own (u24).
//!
//! **`--local`** (`ls`, `show`, `diff`, `gate`) reads THIS machine's runs root instead, where `backtest run --local`
//! saves: `vike_runs::scan_runs` over it, its marks beside it, and nothing to fetch. Same scan, same renderers.
//!
//! Every page and document crosses under [`Scope::Write`]: the command table reads saved runs back only to a client that
//! may run one (`vike_backtesthub_client::proto::required_scope`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::study::{RUNS_PAGE_SIZE_MAX, RunStateWire, WireRunTagged};
use vike_client::resolved::{backtesthub_dial_address, hub_dial};
use vike_hub_protocol::auth::Scope;
use vike_model::time::{epoch_ms_to_utc_timestamp, epoch_ms_to_utc_timestamp_ms};
use vike_paths::scratch::ScratchDir;
use vike_runs::{
    REPORT_FILE, RunManifest, RunScan, ScannedRun, is_one_run_id, run_document_bit, valid_mark_name,
};

use crate::cmd::backtest::read::{Context, ReadArgs};
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliFlag;

/// The saved runs one reading verb reads: the backtest server's, or this machine's (`--local`).
pub(crate) struct RunSource {
    /// The connection every read and write of the verb goes over; `None` reading this machine's runs.
    client: Option<BacktesthubClient>,
    /// Where the server's documents are copied and its marks written: held for its `Drop`, which removes it.
    _scratch: Option<ScratchDir>,
    /// The marks a selector's `@<mark>` reads: the server's copy, or this machine's store.
    marks: Option<PathBuf>,
    /// The documents each server run holds, by run id.
    held: HashMap<String, u32>,
}

/// Dial the backtest server a reading verb names (`--addr`, else `config.backtest_addr`, else the default), and its
/// address.
pub(crate) fn dial(ctx: &Context<'_>, a: &ReadArgs) -> CommandResult<(BacktesthubClient, String)> {
    let addr = backtesthub_dial_address(a.addr.as_deref(), ctx.configured_address);
    Ok((BacktesthubClient::dial(&hub_dial(&addr, ctx.hub_proxy), ctx.keys, Scope::Write)?, addr))
}

/// A local file operation's failure, naming the path.
fn local(path: &Path, e: std::io::Error) -> String {
    format!("{}: {e}", path.display())
}

impl RunSource {
    /// The runs the verb reads, scanned: with `--local` this machine's runs root, else every page of the server's,
    /// whole. What the scan could not use is printed on stderr, `vike-trader backtest <verb>: …`, so a machine-readable
    /// answer stays one document.
    pub(crate) fn open(ctx: &Context<'_>, a: &ReadArgs) -> CommandResult<(Self, RunScan)> {
        let verb = a.sub.as_str();
        if a.local {
            let root = ctx.runs_root.ok_or_else(|| {
                CliError::failed(
                    "--local reads this machine's runs, and there is no project directory above the working \
                     directory to hold any. `vike-trader init` creates one, or name it with VIKE_USER_DATA_DIR.",
                )
            })?;
            let scan = vike_runs::scan_runs(root);
            for problem in &scan.diagnostics {
                eprintln!("vike-trader backtest {verb}: {problem}");
            }
            let marks = ctx.marks_root.map(Path::to_path_buf);
            return Ok((Self { client: None, _scratch: None, marks, held: HashMap::new() }, scan));
        }
        let (mut client, addr) = dial(ctx, a)?;
        let place = format!("the backtest server at {addr}");
        let root = ctx.scratch_root.map_or_else(std::env::temp_dir, Path::to_path_buf);
        let scratch =
            ScratchDir::create_in(&root, "vike-trader-server-runs").map_err(|e| local(&root, e))?;
        let mut scan =
            RunScan { root: PathBuf::from(place), runs: Vec::new(), diagnostics: Vec::new() };
        let mut held = HashMap::new();
        // Page 0 is the newest runs and each page is newest first (protocol 12): read in that order, then turned into
        // the scan's (oldest first).
        let mut newest_first = Vec::new();
        for page in 0.. {
            let got =
                client.list_runs_whole(page, RUNS_PAGE_SIZE_MAX).map_err(|e| e.to_string())?;
            if page == 0 {
                for problem in &got.diagnostics {
                    eprintln!("vike-trader backtest {verb}: {problem}");
                }
                for mark in &got.marks {
                    write_mark(scratch.path(), &mark.name, &mark.document)?;
                }
            }
            for row in got.runs {
                // A run saved between two pages shifts them by one: the run met twice is taken once. A run still being
                // written has no manifest yet, and is no run a verb reads.
                let unfinished =
                    !matches!(row.state, RunStateWire::Finished | RunStateWire::Trading);
                if unfinished || held.contains_key(&row.run_id) {
                    continue;
                }
                let manifest = row.manifest.map(serde_json::from_value::<RunManifest>);
                let Some(Ok(manifest)) = manifest.filter(|_| is_one_run_id(&row.run_id)) else {
                    eprintln!(
                        "vike-trader backtest {verb}: the server's run {:?} came with no manifest this build reads",
                        row.run_id
                    );
                    continue;
                };
                let dir = scratch.path().join("runs").join(&row.run_id);
                let has_report = row.documents & run_document_bit(REPORT_FILE) != 0;
                held.insert(row.run_id.clone(), row.documents);
                let figures = row.figures;
                newest_first.push(Arc::new(ScannedRun {
                    run_id: row.run_id,
                    dir,
                    manifest,
                    has_report,
                    figures,
                }));
            }
            if (page + 1).saturating_mul(got.page_size) >= got.total || got.page_size == 0 {
                break;
            }
        }
        newest_first.reverse();
        scan.runs = newest_first;
        let marks = Some(scratch.path().join("marks"));
        Ok((Self { client: Some(client), _scratch: Some(scratch), marks, held }, scan))
    }

    /// Where the marks a selector's `@<mark>` reads are.
    pub(crate) fn marks_root(&self) -> Option<&Path> {
        self.marks.as_deref()
    }

    /// Have the server write `run_id`'s tags, note and mark (`Request::TagRun`). Only the server's runs are tagged:
    /// `tag` takes no `--local`, refused at parse time, so a local source here is that refusal again.
    pub(crate) fn tag(
        &mut self,
        run_id: &str,
        add: &[String],
        note: Option<&str>,
        mark: Option<&str>,
    ) -> CommandResult<WireRunTagged> {
        match self.client.as_mut() {
            Some(client) => {
                Ok(client.tag_run(run_id, add, note, mark).map_err(|e| e.to_string())?)
            }
            None => Err(CliError::usage(
                RefusalCliFlag::UnknownOption { flag: "--local".to_string() }.rendered(),
            )),
        }
    }

    /// Copy `run`'s documents among `files` that the server holds into its directory, each read whole, page by page.
    /// One the run does not hold stays absent, which every reader takes as the ordinary "this run kept none". A local
    /// run's documents are on disk already: nothing to copy.
    pub(crate) fn fetch(&mut self, run: &ScannedRun, files: &[&str]) -> CommandResult<()> {
        let Some(client) = self.client.as_mut() else { return Ok(()) };
        let held = self.held.get(&run.run_id).copied().unwrap_or_default();
        std::fs::create_dir_all(&run.dir).map_err(|e| local(&run.dir, e))?;
        for file in files.iter().filter(|f| held & run_document_bit(f) != 0) {
            let path = run.dir.join(file);
            if path.exists() {
                continue;
            }
            let mut bytes = Vec::new();
            loop {
                let offset = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                let page = client
                    .read_run_artifact(&run.run_id, file, offset, 0)
                    .map_err(|e| e.to_string())?;
                bytes.extend_from_slice(&page.data);
                if page.data.is_empty()
                    || u64::try_from(bytes.len()).unwrap_or(u64::MAX) >= page.total
                {
                    break;
                }
            }
            std::fs::write(&path, &bytes).map_err(|e| local(&path, e))?;
        }
        Ok(())
    }
}

/// A time the server parsed off a manifest or a mark (protocol 10 carries it as epoch ms) in the RFC-3339 words the
/// run's own documents hold: `vike_model::time::utc_rfc3339`'s, the spelling every manifest and mark is written in,
/// for a whole second, and with its milliseconds otherwise (a time written in another spelling prints normalized).
pub(crate) fn rfc3339_of(ms: i64) -> String {
    if ms.rem_euclid(1000) == 0 {
        epoch_ms_to_utc_timestamp(ms)
    } else {
        epoch_ms_to_utc_timestamp_ms(ms)
    }
}

/// Write the server's mark `name` (its document verbatim) where `vike_runs::read_mark` finds it under `scratch/marks`.
/// A name that is no mark name is never made a path: it is skipped, said on stderr.
fn write_mark(scratch: &Path, name: &str, document: &serde_json::Value) -> CommandResult<()> {
    if let Err(why) = valid_mark_name(name) {
        eprintln!("vike-trader backtest: the server's mark {name:?} is skipped: {why}");
        return Ok(());
    }
    let path = scratch.join("marks").join(format!("{name}.json"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| local(parent, e))?;
    }
    std::fs::write(&path, document.to_string()).map_err(|e| local(&path, e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// A time the server parsed prints back in the words `vike_model::time::utc_rfc3339` wrote it in, and keeps the
    /// milliseconds of a time written with them.
    #[test]
    fn a_parsed_time_prints_back_in_the_manifests_words() {
        let written = vike_model::time::utc_rfc3339(1_763_424_000);
        assert_eq!(super::rfc3339_of(1_763_424_000_000), written);
        assert_eq!(super::rfc3339_of(1_763_424_000_250), "2025-11-18T00:00:00.250Z");
    }
}
