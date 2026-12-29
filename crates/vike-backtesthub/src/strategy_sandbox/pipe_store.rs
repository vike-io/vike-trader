//! [`PipeHistStore`]: the sandboxed child's history, read from the parent over the protocol channel.
//!
//! A READ-ONLY `HistoryStore`: each read verb on the run path crosses as one [`StoreRead`] and comes back as
//! the parent store's own answer (rows, value or `HistoryStoreError`, variant for variant), so the run inside the
//! child sees what it would have seen in the hub. Every other verb, writes and deletes included, is
//! refused here and never crosses (`Unsupported`, naming the sandbox). The defaults the trait builds on
//! the forwarded verbs (`bar_edges`, `load_bars_head`, the `_capped` reads) stay defaults. The kept
//! instrument rows and the operator's share splits are read like any other answer, for the venues the run names
//! (`HistoryStore::kept_instruments_and_splits_of`, one [`StoreRead::KeptInstruments`]), never sent whole.
//!
//! ⚠ **The answers are CACHED by request for the child's life** (one backtest request): a sweep's points
//! re-read their series per point (`SearchEvaluatorStore` does), and each would cross the pipe again. The cache
//! keeps an answer's ENCODED frames, not its rows: the first read decodes once and keeps the bodies it
//! read (no copy), and a repeat decodes them again, so no read pays a clone of a million bars. A failed
//! read is not cached: the next read of it asks again, and fails in its own words. ⚠ **A child that serves ONE run
//! keeps no BAR or TICK answer's frames** ([`reads_again`]): it reads each series once, so its columns frames (18 MB
//! for six months of 1m bars) are read into one reused buffer and dropped as they are decoded (a prefetched bar or tick
//! answer holds only its decoded rows, until its one reader takes them); every other answer is still kept. A bar or tick
//! answer's rows are sized ONCE, by the count the parent sends ahead of its parts, and each part is decoded straight
//! into them: the child holds one copy of them, never a page beside it nor a doubling `Vec`.
//!
//! ⚠ **Several reads in flight** (decision 0281's amendment of 2026-11-19). A read is NUMBERED as it is written,
//! the parent answers in that order, and each answer is read by its own reader in its turn, so the frames stay
//! positional with no tag. A run names its reads that wait on nothing ahead ([`HistoryStore::prefetch`]): they
//! are written back to back and their answers read by one thread of their own as they arrive (a bar or tick answer
//! decoded as it arrives, for its first reader to take), while the run's verbs ask in the run's own order and find
//! them waiting. A verb asking a read already in flight waits for it, never asks it twice. Before its last frames
//! the child reads every prefetched answer through ([`PipeHistStore::drain`]), so the parent never writes into a
//! child that reads no more.
//!
//! ⚠ **A child handed a shared region** (`super::bulk`'s module doc) reads a bar or tick part's columns body out of it
//! where the parent names one (`ReadAnswerFrame::InRegion`, in place of the part: [`read_through`]), and writes its LAST
//! frames (a summarized run's held parts, the saved run, the answer) into it, frame after frame ([`LastFrames`]), the
//! pipe carrying one `ChildFrame::InRegion` after them; what does not fit the region crosses the pipe, the same
//! bytes.

use std::any::Any;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtesthub_client::document::ParamscanRowSummaryDocument;
use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::refusals::RefusalBacktesthubRun;
use vike_backtesthub_client::report::ReportKindWire;
use vike_backtesthub_client::summary::CurvePageWire;
use vike_data::{
    BarDay, ChainRow, CohortRow, ExecFillRow, ExecOrderRow, HistoryStore, HistoryStoreError,
    PlannedRead, SeriesCoverage, SeriesId, TimestampRange,
};
use vike_datahub_client::proto::{
    BOOK_UPDATE_COLUMNS, ColumnRow, ColumnsMagic, DEPTH_COLUMNS, QUOTE_COLUMNS, TRADE_COLUMNS,
};
use vike_hub_protocol::child_pipe;
use vike_hub_protocol::frame::{MAX_FRAME_LEN, over_the_cap, read_frame_raw_into};
use vike_marketdata::PerpMetric;
use vike_marketdata::{Bar, L2BookUpdate, TickQuote, TickTrade};
use vike_model::{EquitySample, Market, StoreKindId, SymbolProperties, Trade};

use super::bulk::ChildBulk;
use super::wire::report_bulk::ReportBulk;
use super::wire::{
    ChildFrame, HeldTradesOut, KeptAnswer, ROWS_PER_FRAME, ReadAnswerFrame, StoreRead,
    is_columns_part, push_bar_part, push_tick_part, row_count,
};
use crate::run_summary::Summary;

/// The channel's output half and how many reads were written through it: a read is written and numbered under
/// this one lock, so the numbers are the order the parent answers in. `last_at`: for a child handed a shared region,
/// where its next last frame goes in it, until one does not fit (then `None`: the rest cross the pipe).
struct Output {
    out: Box<dyn Write + Send>,
    asked: u64,
    last_at: Option<u64>,
}

impl Output {
    /// Where the child's last frames go ([`LastFrames`]).
    fn last<'a>(&'a mut self, bulk: Option<&'a ChildBulk>) -> LastFrames<'a> {
        LastFrames { out: &mut self.out, at: &mut self.last_at, bulk }
    }
}

/// Where the child's last frames go: each into the region at the next offset while it fits (`ChildBulk::put_at`),
/// then the pipe, what the region holds named on the pipe first (`ChildFrame::InRegion`), so the parent reads every
/// frame in order. With no region, the pipe. `child_pipe`'s writers hand it ONE whole frame a call.
struct LastFrames<'a> {
    out: &'a mut Box<dyn Write + Send>,
    at: &'a mut Option<u64>,
    bulk: Option<&'a ChildBulk>,
}

impl Write for LastFrames<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.write_all(buf).map(|()| buf.len())
    }

    fn write_all(&mut self, frame: &[u8]) -> std::io::Result<()> {
        if let (Some(at), Some(bulk)) = (*self.at, self.bulk) {
            // A write the region refuses is one it has no room for: the pipe takes it.
            if bulk.put_at(at, frame).unwrap_or(false) {
                *self.at = Some(at + frame.len() as u64);
                return Ok(());
            }
            *self.at = None;
            if at > 0 {
                child_pipe::write_message(&mut *self.out, &ChildFrame::InRegion(at))?;
            }
        }
        self.out.write_all(frame)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self.at {
            Some(_) => Ok(()),
            None => self.out.flush(),
        }
    }
}

/// The channel's input half, the number of the answer it carries next, or why the channel was lost.
struct Input {
    input: Box<dyn Read + Send>,
    next: u64,
    lost: Option<HistoryStoreError>,
}

/// A read's place in the cache.
enum Slot {
    /// Asked, its answer not read yet: another reader of it waits ([`Shared::claim`]).
    Asked,
    /// Read.
    Landed(Landed),
}

/// A read answer as the cache keeps it: its frames (none for a columns answer a one-run child does not keep), and its
/// rows when a prefetch decoded them as they arrived ([`Decoding`]: a `Vec` of the read's row type), for the first
/// reader to take.
struct Landed {
    bodies: Option<Arc<Vec<Vec<u8>>>>,
    rows: Option<Box<dyn Any + Send>>,
}

/// What [`Shared::claim`] found for a read.
enum Claimed {
    /// The rows a prefetch decoded, taken by this first reader.
    Rows(Box<dyn Any + Send>),
    /// The answer's kept frames, to decode again.
    Frames(Arc<Vec<Vec<u8>>>),
    /// Nothing: the read is now ASKED by the caller, who [`Shared::settle`]s it.
    Mine,
}

/// What the store's readers share, the prefetch's thread included.
struct Shared {
    output: Mutex<Output>,
    input: Mutex<Input>,
    /// Signalled when an answer is read through ([`Input::next`] moves) or the channel is lost.
    turn: Condvar,
    // shortcut: unbounded for the one request a child serves (the encoded bodies of every distinct read).
    // Bound it if a measured run runs out of memory.
    cache: Mutex<HashMap<StoreRead, Slot>>,
    /// Signalled when an asked read lands or is forgotten.
    landed: Condvar,
    /// The region the parent shares with this child, when it handed one (`super::bulk`).
    bulk: Option<ChildBulk>,
}

/// See the module doc.
pub(crate) struct PipeHistStore {
    shared: Arc<Shared>,
    /// The threads reading prefetched answers, joined before the child's last frames ([`Self::drain`]).
    prefetching: Mutex<Vec<JoinHandle<()>>>,
    /// Whether a BAR or TICK answer's frames are kept for a repeat read ([`reads_again`]); every other answer's always
    /// are.
    keep_columns: bool,
}

/// Whether the child serving `request` may read one series twice, and so keeps each bar and tick answer's frames (the
/// module doc): a search's points, a walk's windows and a permutation test's runs re-read their series. A SINGLE run
/// (a profile's `RunBacktest` with no `[permutation]`, summarized or not) reads each one once.
/// A profile that does not parse keeps them, as every child did.
pub(super) fn reads_again(request: &Request) -> bool {
    match request {
        Request::Summarized(inner) => reads_again(inner),
        Request::RunBacktest(profile_toml) => !ProfileBacktest::from_toml_str_in(
            profile_toml,
            &vike_strategy::file::scan::StrategyRoots::mine_only(std::path::PathBuf::new()),
        )
        .is_ok_and(|profile| profile.permutation.is_none()),
        _ => true,
    }
}

/// The last frame `response` is written as (`PipeHistStore::send_last`): a `RunResult` as `ChildFrame::Run`, its
/// trades in columns; a single backtest's report as `ChildFrame::Report`, its closed rows and trade ledger in columns
/// (`super::wire::report_bulk`) and the phases its run recorded with no job beside them
/// (`crate::backtesthub_server::jobs::record_phases`); any other as `ChildFrame::Answer`.
pub(crate) fn answer_frame(response: Response) -> ChildFrame {
    // Taken whatever the answer, so a run's phases never ride a later answer of this thread.
    let phases = crate::backtesthub_server::jobs::take_recorded_phases();
    match response {
        Response::RunResult(mut record) => {
            let trades = std::mem::take(&mut record.trades);
            ChildFrame::Run(record, trades)
        }
        Response::Report(mut report) if matches!(report.kind, ReportKindWire::Backtest(_)) => {
            let bulk = ReportBulk { phases, ..ReportBulk::take_from(&mut report) };
            ChildFrame::Report(report, bulk)
        }
        other => ChildFrame::Answer(Box::new(other)),
    }
}

/// `mutex`'s guard, a poisoned one's too: nothing here leaves its data half-written.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What reading one answer through came to, the channel still in step.
enum Through {
    /// Its frames, and the first refusal of the reader's decode (the answer's error).
    Read(Vec<Vec<u8>>, Option<HistoryStoreError>),
    /// The parent store's refusal.
    Failed(HistoryStoreError),
}

/// One answer read from `input` through `Done` (or its one `Failed`), each part body handed to `each` as it
/// arrives and kept when `keep` (an answer not kept is read into ONE buffer, reused part after part). A columns body
/// the parent wrote into the shared region (`ReadAnswerFrame::InRegion`) is read out of `bulk` and handed on as a part
/// read off the pipe is. `Err` is a channel that can no longer be read in step: lost, or a frame that is no answer
/// frame.
fn read_through(
    input: &mut impl Read,
    keep: bool,
    bulk: Option<&ChildBulk>,
    mut each: impl FnMut(&[u8]) -> Result<(), HistoryStoreError>,
) -> Result<Through, HistoryStoreError> {
    let (mut bodies, mut refused, mut body) = (Vec::new(), None, Vec::new());
    loop {
        read_frame_raw_into(input, &mut body).map_err(lost)?;
        // A bar or tick part is a columns body in place of a `Rows`; every other frame is msgpack.
        if !is_columns_part(&body) {
            match frame_of::<serde::de::IgnoredAny>(&body)? {
                ReadAnswerFrame::Rows(_) | ReadAnswerFrame::Count(_) => {}
                ReadAnswerFrame::Done => return Ok(Through::Read(bodies, refused)),
                ReadAnswerFrame::Failed(e) => return Ok(Through::Failed(e)),
                ReadAnswerFrame::InRegion { at, len } => {
                    let bulk = bulk.ok_or_else(|| {
                        garbled("the parent named a shared region this child was not handed")
                    })?;
                    bulk.take(at, len, &mut body).map_err(lost)?;
                }
            }
        }
        if refused.is_none() {
            refused = each(&body).err();
        }
        if keep {
            // Taken whole, so the next part is read into a fresh allocation.
            bodies.push(std::mem::take(&mut body));
        }
    }
}

impl Shared {
    /// Write `reads` back to back, numbered in order: the first one's number (the rest follow it), how many were
    /// written, and the fault that stopped the rest. A frame over the cap is refused with nothing written
    /// (`child_pipe::write_message`), so the channel stays in step; any other fault loses it for every reader.
    fn ask(&self, reads: &[StoreRead]) -> (u64, usize, Option<HistoryStoreError>) {
        let mut output = lock(&self.output);
        let first = output.asked;
        for (written, read) in reads.iter().enumerate() {
            if let Err(e) =
                child_pipe::write_message(&mut output.out, &ChildFrame::Read(read.clone()))
            {
                drop(output);
                let in_step = e.kind() == std::io::ErrorKind::InvalidData;
                let e = lost(e);
                if !in_step {
                    lock(&self.input).lost.get_or_insert_with(|| e.clone());
                    self.turn.notify_all();
                }
                return (first, written, Some(e));
            }
            output.asked += 1;
        }
        (first, reads.len(), None)
    }

    /// Answer number `number`, read once every answer before it is, each part body handed to `each` as it
    /// arrives: its frames (none kept unless `keep`), or the store's refusal, or the first refusal of `each` (the
    /// rest still read through `Done`, so the channel stays in step), or the lost channel.
    fn answer(
        &self,
        number: u64,
        keep: bool,
        each: impl FnMut(&[u8]) -> Result<(), HistoryStoreError>,
    ) -> Result<Vec<Vec<u8>>, HistoryStoreError> {
        let mut input = lock(&self.input);
        while input.next != number && input.lost.is_none() {
            input = self.turn.wait(input).unwrap_or_else(PoisonError::into_inner);
        }
        if let Some(e) = &input.lost {
            return Err(e.clone());
        }
        let through = read_through(&mut input.input, keep, self.bulk.as_ref(), each);
        match &through {
            Ok(_) => input.next += 1,
            Err(e) => input.lost = Some(e.clone()),
        }
        drop(input);
        self.turn.notify_all();
        match through? {
            Through::Read(bodies, None) => Ok(bodies),
            Through::Read(_, Some(e)) | Through::Failed(e) => Err(e),
        }
    }

    /// The cache's answer to `key`, waiting while another reader has it asked: the decoded rows no reader took yet,
    /// else the kept frames, else [`Claimed::Mine`] with `key` now ASKED by the caller. A slot whose frames were not
    /// kept is gone once its rows are taken.
    fn claim(&self, key: &StoreRead) -> Claimed {
        let mut cache = lock(&self.cache);
        loop {
            match cache.get_mut(key) {
                Some(Slot::Landed(landed)) => {
                    if let Some(rows) = landed.rows.take() {
                        if landed.bodies.is_none() {
                            cache.remove(key);
                        }
                        return Claimed::Rows(rows);
                    }
                    if let Some(bodies) = &landed.bodies {
                        return Claimed::Frames(Arc::clone(bodies));
                    }
                    cache.insert(key.clone(), Slot::Asked);
                    return Claimed::Mine;
                }
                Some(Slot::Asked) => {
                    cache = self.landed.wait(cache).unwrap_or_else(PoisonError::into_inner);
                }
                None => {
                    cache.insert(key.clone(), Slot::Asked);
                    return Claimed::Mine;
                }
            }
        }
    }

    /// `key` read: kept (`Some`: its frames and any bars decoded for its first reader), or forgotten, a failed read
    /// being cached by nobody (`None`). Every reader waiting on it wakes.
    fn settle(&self, key: StoreRead, landed: Option<Landed>) {
        let mut cache = lock(&self.cache);
        match landed {
            Some(landed) => {
                cache.insert(key, Slot::Landed(landed));
            }
            None => {
                cache.remove(&key);
            }
        }
        drop(cache);
        self.landed.notify_all();
    }
}

/// One part of a BAR answer decoded into `rows`: the count the parent states first sizes them ONCE, then each
/// bar-columns part is appended as it arrives ([`push_bar_part`]).
fn bar_part_of(body: &[u8], rows: &mut Vec<Bar>) -> Result<(), HistoryStoreError> {
    match row_count(body) {
        Some(count) => {
            rows.reserve_exact(count);
            Ok(())
        }
        None => push_bar_part(body, rows),
    }
}

/// [`bar_part_of`] for a TICK answer of `magic` ([`push_tick_part`]).
fn tick_part_of<R: ColumnRow>(
    body: &[u8],
    magic: &ColumnsMagic,
    rows: &mut Vec<R>,
) -> Result<(), HistoryStoreError> {
    match row_count(body) {
        Some(count) => {
            rows.reserve_exact(count);
            Ok(())
        }
        None => push_tick_part(body, magic, rows),
    }
}

/// The rows a prefetch decodes a COLUMNS answer into as it arrives (a bar read's or a tick read's), so a child that
/// keeps no columns frame holds none of a prefetched answer either; every other answer is kept as its frames.
enum Decoding {
    Bars(Vec<Bar>),
    Quotes(Vec<TickQuote>),
    Trades(Vec<TickTrade>),
    Books(Vec<L2BookUpdate>),
}

impl Decoding {
    /// The decoding `read`'s answer takes, `None` for a read answered in msgpack.
    fn of(read: &StoreRead) -> Option<Self> {
        match read {
            StoreRead::LoadBars { .. } | StoreRead::LoadBarsSourcedCapped { .. } => {
                Some(Self::Bars(Vec::new()))
            }
            StoreRead::ScanQuotes { .. } => Some(Self::Quotes(Vec::new())),
            StoreRead::ScanTrades { .. } => Some(Self::Trades(Vec::new())),
            StoreRead::ScanBookUpdates { .. } => Some(Self::Books(Vec::new())),
            StoreRead::InMarket { read, .. } => Self::of(read),
            _ => None,
        }
    }

    /// One part of the answer, decoded into the rows.
    fn push(&mut self, body: &[u8]) -> Result<(), HistoryStoreError> {
        match self {
            Self::Bars(rows) => bar_part_of(body, rows),
            Self::Quotes(rows) => tick_part_of(body, &QUOTE_COLUMNS, rows),
            Self::Trades(rows) => tick_part_of(body, &TRADE_COLUMNS, rows),
            Self::Books(rows) => tick_part_of(body, &BOOK_UPDATE_COLUMNS, rows),
        }
    }

    /// The decoded rows, for their reader to take ([`taken`]).
    fn into_rows(self) -> Box<dyn Any + Send> {
        match self {
            Self::Bars(rows) => Box::new(rows),
            Self::Quotes(rows) => Box::new(rows),
            Self::Trades(rows) => Box::new(rows),
            Self::Books(rows) => Box::new(rows),
        }
    }
}

/// The rows a prefetch decoded for a read, as the `Vec` of the read's own row type ([`Decoding::of`]).
fn taken<R: 'static>(rows: Box<dyn Any + Send>) -> Vec<R> {
    *rows.downcast::<Vec<R>>().unwrap_or_else(|_| unreachable!("a read's rows are its row type"))
}

/// The words of a frame that is not the answer part it should be.
fn garbled(e: impl std::fmt::Display) -> HistoryStoreError {
    HistoryStoreError::Io(format!("the strategy sandbox read an answer it cannot decode: {e}"))
}

/// One msgpack answer frame's body, decoded.
fn frame_of<'a, P: Deserialize<'a>>(
    body: &'a [u8],
) -> Result<ReadAnswerFrame<P>, HistoryStoreError> {
    rmp_serde::from_slice(body).map_err(garbled)
}

/// The words of a lost channel: the parent is gone or cut the child off.
fn lost(e: std::io::Error) -> HistoryStoreError {
    HistoryStoreError::Io(format!("the strategy sandbox lost the channel to its parent: {e}"))
}

/// Every verb this store does not serve.
fn not_served(verb: &str) -> HistoryStoreError {
    HistoryStoreError::Unsupported(format!(
        "{verb} is not served to a strategy sandbox, which reads history only"
    ))
}

impl PipeHistStore {
    /// A store that keeps every answer for a repeat read, over no region (the tests').
    #[cfg(test)]
    pub(crate) fn new(input: Box<dyn Read + Send>, output: Box<dyn Write + Send>) -> Self {
        Self::over(input, output, None)
    }

    /// [`Self::new`] over `bulk`, the region the parent shares with this child when it handed one.
    fn over(
        input: Box<dyn Read + Send>,
        output: Box<dyn Write + Send>,
        bulk: Option<ChildBulk>,
    ) -> Self {
        let last_at = bulk.as_ref().map(|_| 0);
        let shared = Shared {
            output: Mutex::new(Output { out: output, asked: 0, last_at }),
            input: Mutex::new(Input { input, next: 0, lost: None }),
            turn: Condvar::new(),
            cache: Mutex::new(HashMap::new()),
            landed: Condvar::new(),
            bulk,
        };
        Self { shared: Arc::new(shared), prefetching: Mutex::new(Vec::new()), keep_columns: true }
    }

    /// The store of the child serving `request`, over `bulk` (the region its parent shares with it, `super::bulk`):
    /// [`Self::new`]'s, keeping no bar or tick answer's frames when the child reads each series once
    /// ([`reads_again`]).
    pub(crate) fn serving(
        request: &Request,
        input: Box<dyn Read + Send>,
        output: Box<dyn Write + Send>,
        bulk: Option<ChildBulk>,
    ) -> Self {
        Self { keep_columns: reads_again(request), ..Self::over(input, output, bulk) }
    }

    /// Read every prefetched answer through ([`HistoryStore::prefetch`]'s thread), so that nothing the parent still
    /// writes is left unread once the child's last frames go up and it stops reading.
    fn drain(&self) {
        for reader in std::mem::take(&mut *lock(&self.prefetching)) {
            let _ = reader.join();
        }
    }

    /// The output half for one of the child's LAST frames, every prefetched answer read first ([`Self::drain`]).
    fn last_frames(&self) -> MutexGuard<'_, Output> {
        self.drain();
        lock(&self.shared.output)
    }

    /// The parent store's kept rows and splits of `venues` (`None`: every venue's), each venue of `names` its rows of
    /// them: one value read ([`StoreRead::KeptInstruments`]), cached as every read is, each half with its own error.
    #[expect(clippy::type_complexity, reason = "the trait's two answers, side by side")]
    fn kept(
        &self,
        venues: Option<Vec<SeriesOrigin>>,
        names: Vec<vike_data::KeptNames>,
    ) -> (
        Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
        Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
    ) {
        match self.value::<KeptAnswer>(StoreRead::KeptInstruments { venues, names }) {
            Ok(kept) => kept,
            Err(e) => (Err(e.clone()), Err(e)),
        }
    }

    /// Write the finished answer `response` as its last frame ([`answer_frame`], [`Self::send_last`]): the tests'
    /// door; `super::serve_child` hands `send_last` its frame.
    #[cfg(test)]
    pub(crate) fn send_answer(&self, response: Response) -> std::io::Result<()> {
        self.send_last(answer_frame(response))
    }

    /// Write `answer`, the child's last frame, NAMED (`super::wire`'s module doc): a response's ([`answer_frame`]),
    /// or a summarized run's `ChildFrame::Summary` ([`Self::send_summary`]'s). A child handed a region then names on
    /// the pipe the last frames the region holds (`ChildFrame::InRegion`, [`LastFrames`]). An answer past the frame
    /// cap, which writes nothing, goes up as its refusal instead (`backtest.run.answer_too_large`, naming its size),
    /// so the run ends in those words rather than as a child that ended without an answer.
    pub(crate) fn send_last(&self, answer: ChildFrame) -> std::io::Result<()> {
        let bulk = self.shared.bulk.as_ref();
        let mut output = self.last_frames();
        let written = child_pipe::write_message_named(&mut output.last(bulk), &answer);
        if let Some(bytes) = written.as_ref().err().and_then(over_the_cap) {
            let limit = u64::from(MAX_FRAME_LEN);
            let refused = RefusalBacktesthubRun::AnswerTooLarge { bytes, limit };
            let refused = answer_frame(Response::Refused(refused.into()));
            child_pipe::write_message_named(&mut output.last(bulk), &refused)?;
        } else {
            written?;
        }
        match output.last_at.take() {
            Some(held) if held > 0 => {
                child_pipe::write_message(&mut output.out, &ChildFrame::InRegion(held))
            }
            _ => Ok(()),
        }
    }

    /// Write the saved run a summarized run left (`super::wire::ChildFrame::StudioRun`), ahead of the answer,
    /// NAMED (`super::wire`'s module doc): a single run's report with its closed rows in columns beside it, its trade
    /// ledger DROPPED here (the parent makes it from the run's held trades, `super::hold_from_child`, so it never
    /// crosses), and the phases its run recorded with no job ([`answer_frame`]'s). `Ok(Some(bytes))`: the frame would
    /// be `bytes` long, past the frame cap, and nothing was written.
    pub(crate) fn send_studio_run(
        &self,
        mut run: crate::backtesthub_server::saved_run::StudioRun,
    ) -> std::io::Result<Option<u64>> {
        let phases = crate::backtesthub_server::jobs::take_recorded_phases();
        let bulk = match &mut run.answer {
            Response::Report(report) => {
                ReportBulk { ledger: None, phases, ..ReportBulk::take_from(report) }
            }
            _ => ReportBulk::default(),
        };
        let run = ChildFrame::StudioRun(Box::new(run), bulk);
        let mut output = self.last_frames();
        match child_pipe::write_message_named(&mut output.last(self.shared.bulk.as_ref()), &run) {
            Ok(()) => Ok(None),
            // The cap refuses the frame before a byte of it is written, keeping its size (`send_last`'s rule).
            Err(e) => over_the_cap(&e).map(Some).ok_or(e),
        }
    }

    /// Write one row of a summarized PROFILE search (`super::wire::ChildFrame::ParamscanRow`): its summary and its
    /// whole JSON in one frame, or, when that frame would pass the cap (which writes nothing), its summary alone, so the
    /// answer is whole and the parent saves no run.
    pub(crate) fn send_paramscan_row(
        &self,
        row: ParamscanRowSummaryDocument,
        json: String,
    ) -> std::io::Result<()> {
        let mut output = self.last_frames();
        let whole = ChildFrame::ParamscanRow(Box::new(row.clone()), Some(json));
        // NAMED, as a summarized point is: a row's summary leaves fields out before its last (`wire`'s module doc).
        match child_pipe::write_message_named(&mut output.out, &whole) {
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                child_pipe::write_message_named(
                    &mut output.out,
                    &ChildFrame::ParamscanRow(Box::new(row), None),
                )
            }
            written => written,
        }
    }

    /// Write a summarized search's report with no rows (`super::wire::ChildFrame::ParamscanTail`), after its last row.
    pub(crate) fn send_paramscan_tail(&self, tail: String) -> std::io::Result<()> {
        child_pipe::write_message(&mut self.last_frames().out, &ChildFrame::ParamscanTail(tail))
    }

    /// Write what the parent holds of a SUMMARIZED single run and hand back the last frame to finish with
    /// ([`Self::send_last`]), the summary's document itself (`ChildFrame::Summary`): its trades in parts of
    /// [`ROWS_PER_FRAME`] (none for a run whose profile keeps no trade list), then its pinned event log as ONE `ChildFrame::HeldLog` when it carries one, else its whole
    /// curve in parts of [`ROWS_PER_FRAME`] steps. A log over the frame cap is refused with nothing written, and the
    /// curve goes up in its place. An answer with nothing to hold is its own last frame ([`answer_frame`]).
    pub(crate) fn send_summary(&self, summary: Summary) -> std::io::Result<ChildFrame> {
        fn send_trades(out: &mut impl Write, trades: &[Trade]) -> std::io::Result<()> {
            // Each part's frame written from the trades in place, none cloned (`HeldTradesOut`).
            for part in trades.chunks(ROWS_PER_FRAME) {
                child_pipe::write_message(out, &HeldTradesOut::HeldTrades(part))?;
            }
            Ok(())
        }
        let mut output = self.last_frames();
        let mut out = output.last(self.shared.bulk.as_ref());
        match summary {
            Summary::Run(summary, trades, curve, log) => {
                // A run whose profile keeps no trade list sends none (the parent reads that off its own request).
                if let Some(trades) = &trades {
                    send_trades(&mut out, trades)?;
                }
                if let Some(log) = log {
                    match child_pipe::write_message(&mut out, &ChildFrame::HeldLog(log)) {
                        Ok(()) => return Ok(ChildFrame::Summary(summary)),
                        // Over the cap, nothing was written: the curve goes up instead.
                        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {}
                        Err(e) => return Err(e),
                    }
                }
                // The whole curve in parts of `ROWS_PER_FRAME` steps, each cut as a curve page is.
                for part in 0..curve.equity.len().div_ceil(ROWS_PER_FRAME) {
                    let page =
                        CurvePageWire::of(&curve.equity, &curve.timestamp, part, ROWS_PER_FRAME);
                    child_pipe::write_message(&mut out, &ChildFrame::HeldCurve(page))?;
                }
                Ok(ChildFrame::Summary(summary))
            }
            Summary::Answer(answer) => Ok(answer_frame(*answer)),
        }
    }

    /// `read`'s answer, each encoded `Rows` part body handed to `each` in order: from the cache (waiting while it is
    /// in flight), or asked and read from the parent until `Done` in its turn, then cached when `keep` (a `Failed`
    /// is the store's error, not cached). A body read from the parent is decoded AS IT ARRIVES, so the child decodes
    /// one part while the parent encodes the next; an answer not kept is read into ONE buffer, reused part after
    /// part. A part `each` refuses is the answer's error, returned once the rest is read through `Done` (the channel
    /// stays in step) and not cached. `Some(rows)` in place of `each`'s calls: the rows a prefetch decoded as they
    /// arrived ([`Decoding`]), taken by this first reader of them.
    fn parts(
        &self,
        read: StoreRead,
        keep: bool,
        mut each: impl FnMut(&[u8]) -> Result<(), HistoryStoreError>,
    ) -> Result<Option<Box<dyn Any + Send>>, HistoryStoreError> {
        match self.shared.claim(&read) {
            Claimed::Rows(rows) => return Ok(Some(rows)),
            Claimed::Frames(bodies) => {
                bodies.iter().try_for_each(|body| each(body))?;
                return Ok(None);
            }
            Claimed::Mine => {}
        }
        let answered = match self.shared.ask(std::slice::from_ref(&read)) {
            (_, _, Some(refused)) => Err(refused),
            (number, _, None) => self.shared.answer(number, keep, &mut each),
        };
        let (landed, outcome) = match answered {
            Ok(bodies) => {
                let kept = keep.then(|| Landed { bodies: Some(Arc::new(bodies)), rows: None });
                (kept, Ok(None))
            }
            Err(e) => (None, Err(e)),
        };
        self.shared.settle(read, landed);
        outcome
    }

    /// A row answer: its parts, appended.
    fn rows<T: DeserializeOwned>(&self, read: StoreRead) -> Result<Vec<T>, HistoryStoreError> {
        let mut rows = Vec::new();
        self.parts(read, true, |body| {
            rows.append(&mut part_of::<Vec<T>>(body)?);
            Ok(())
        })?;
        Ok(rows)
    }

    /// A BAR answer: the count the parent states first sizes the rows ONCE (a repeat read of a kept answer replays
    /// it from the cache), then each bar-columns part is decoded into them as it arrives ([`bar_part_of`]); or the
    /// rows a prefetch decoded the same way.
    fn bars(&self, read: StoreRead) -> Result<Vec<Bar>, HistoryStoreError> {
        let mut rows = Vec::new();
        let decoded = self.parts(read, self.keep_columns, |body| bar_part_of(body, &mut rows))?;
        Ok(decoded.map_or(rows, taken))
    }

    /// A TICK answer, as [`Self::bars`] reads a bar answer: the count the parent states first sizes the rows ONCE,
    /// then each `magic` columns part is decoded into them as it arrives ([`tick_part_of`]); or the rows a prefetch
    /// decoded the same way (a tick replay names its lane reads ahead).
    fn ticks<R: ColumnRow + Send>(
        &self,
        read: StoreRead,
        magic: &ColumnsMagic,
    ) -> Result<Vec<R>, HistoryStoreError> {
        let mut rows = Vec::new();
        let decoded =
            self.parts(read, self.keep_columns, |body| tick_part_of(body, magic, &mut rows))?;
        Ok(decoded.map_or(rows, taken))
    }

    /// [`HistoryStore::prefetch`]: each of `reads` the cache neither holds nor has in flight, written back to back
    /// and its answer read, in its turn, by ONE thread of its own as it arrives (a bar or tick answer decoded as it
    /// arrives, [`Decoding`], for its first reader to take), then cached as a verb's read is (a failed one forgotten,
    /// so its verb asks it again). A thread that cannot start asks nothing, and every verb asks for itself.
    fn ask_ahead(&self, reads: &[PlannedRead]) {
        let (mut asked, mut keys) = (Vec::new(), Vec::new());
        {
            let mut cache = lock(&self.shared.cache);
            for read in reads.iter().map(StoreRead::from) {
                if !cache.contains_key(&read) {
                    cache.insert(read.clone(), Slot::Asked);
                    keys.push((read.clone(), Decoding::of(&read)));
                    asked.push(read);
                }
            }
        }
        if asked.is_empty() {
            return;
        }
        let (to_reader, numbered) = mpsc::channel::<(u64, Vec<(StoreRead, Option<Decoding>)>)>();
        let (shared, keep_columns) = (Arc::clone(&self.shared), self.keep_columns);
        let reader = thread::Builder::new().name("pipe-prefetch".into()).spawn(move || {
            let Ok((first, landing)) = numbered.recv() else { return };
            for ((key, mut decoding), number) in landing.into_iter().zip(first..) {
                let keep = decoding.is_none() || keep_columns;
                let answered = shared.answer(number, keep, |body| match decoding.as_mut() {
                    Some(rows) => rows.push(body),
                    None => Ok(()),
                });
                let landed = answered.ok().map(|bodies| Landed {
                    bodies: keep.then(|| Arc::new(bodies)),
                    rows: decoding.map(Decoding::into_rows),
                });
                shared.settle(key, landed);
            }
        });
        let Ok(reader) = reader else {
            keys.into_iter().for_each(|(key, _)| self.shared.settle(key, None));
            return;
        };
        lock(&self.prefetching).push(reader);
        let (first, written, _) = self.shared.ask(&asked);
        // The reads that were not written are forgotten, so each verb asks for itself.
        let unasked = keys.split_off(written);
        let _ = to_reader.send((first, keys));
        unasked.into_iter().for_each(|(key, _)| self.shared.settle(key, None));
    }

    /// A single-value answer: its one part.
    fn value<V: DeserializeOwned>(&self, read: StoreRead) -> Result<V, HistoryStoreError> {
        let mut value = None;
        self.parts(read, true, |body| {
            if value.is_none() {
                value = Some(part_of::<V>(body)?);
            }
            Ok(())
        })?;
        value.ok_or_else(|| {
            HistoryStoreError::Io(
                "the strategy sandbox's parent answered a value with no value".into(),
            )
        })
    }
}

/// A `Rows` part's payload, decoded.
fn part_of<'a, P: Deserialize<'a>>(body: &'a [u8]) -> Result<P, HistoryStoreError> {
    match frame_of::<P>(body)? {
        ReadAnswerFrame::Rows(part) => Ok(part),
        _ => Err(garbled("an answer part is not a part")),
    }
}

/// A [`PipeHistStore`]'s handle of ONE market of a provider's series (`HistoryStore::in_market`): its bar and tick
/// reads cross as [`StoreRead::InMarket`], which the parent answers from its store's market handle, and every other
/// verb refuses, never answered from the series that names no market.
struct PipeMarket<'a> {
    pipe: &'a PipeHistStore,
    market: Market,
}

impl PipeMarket<'_> {
    fn in_market(&self, read: StoreRead) -> StoreRead {
        StoreRead::InMarket { market: self.market, read: Box::new(read) }
    }
}

/// What a [`PipeMarket`] answers a verb it does not read.
fn no_market_verb(verb: &'static str) -> HistoryStoreError {
    let refusal = vike_data::refusals::RefusalData::MarketVerbNotRead { verb };
    HistoryStoreError::Unsupported(refusal.rendered())
}

impl HistoryStore for PipeMarket<'_> {
    fn load_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        let read = StoreRead::LoadBars { venue, symbol: symbol.into(), interval, range };
        self.pipe.bars(self.in_market(read))
    }

    fn load_bars_sourced_capped(
        &self,
        venue: SeriesOrigin,
        source: &str,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        let read = StoreRead::LoadBarsSourcedCapped {
            venue,
            source: source.into(),
            symbol: symbol.into(),
            interval,
            range,
            budget,
        };
        self.pipe.bars(self.in_market(read))
    }

    fn scan_quotes(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<TickQuote>, HistoryStoreError> {
        let read = StoreRead::ScanQuotes { venue, symbol: symbol.into(), range };
        self.pipe.ticks(self.in_market(read), &QUOTE_COLUMNS)
    }

    fn scan_trades(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<TickTrade>, HistoryStoreError> {
        let read = StoreRead::ScanTrades { venue, symbol: symbol.into(), range };
        self.pipe.ticks(self.in_market(read), &TRADE_COLUMNS)
    }

    fn scan_book_updates(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        let read = StoreRead::ScanBookUpdates { venue, symbol: symbol.into(), range };
        self.pipe.ticks(self.in_market(read), &BOOK_UPDATE_COLUMNS)
    }

    vike_data::hist_store_stubs!(refuse(no_market_verb): writes, scan_symbol_properties, scan_equity,
        scan_exec_fills, scan_exec_orders);
}

impl HistoryStore for PipeHistStore {
    fn load_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        self.bars(StoreRead::LoadBars { venue, symbol: symbol.into(), interval, range })
    }

    fn load_bars_sourced_capped(
        &self,
        venue: SeriesOrigin,
        source: &str,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        self.bars(StoreRead::LoadBarsSourcedCapped {
            venue,
            source: source.into(),
            symbol: symbol.into(),
            interval,
            range,
            budget,
        })
    }

    fn scan_quotes(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<TickQuote>, HistoryStoreError> {
        self.ticks(StoreRead::ScanQuotes { venue, symbol: symbol.into(), range }, &QUOTE_COLUMNS)
    }

    fn scan_trades(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<TickTrade>, HistoryStoreError> {
        self.ticks(StoreRead::ScanTrades { venue, symbol: symbol.into(), range }, &TRADE_COLUMNS)
    }

    fn scan_book_updates(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        self.ticks(
            StoreRead::ScanBookUpdates { venue, symbol: symbol.into(), range },
            &BOOK_UPDATE_COLUMNS,
        )
    }

    fn scan_depth(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        self.ticks(StoreRead::ScanDepth { venue, symbol: symbol.into(), range }, &DEPTH_COLUMNS)
    }

    fn scan_cohort(
        &self,
        venue: SeriesOrigin,
        asset: &str,
        range: TimestampRange,
    ) -> Result<Vec<CohortRow>, HistoryStoreError> {
        self.rows(StoreRead::ScanCohort { venue, asset: asset.into(), range })
    }

    fn scan_perp_metrics(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<PerpMetric>, HistoryStoreError> {
        self.rows(StoreRead::ScanPerpMetrics { venue, symbol: symbol.into(), range })
    }

    fn scan_chain(
        &self,
        venue: SeriesOrigin,
        underlying: &str,
        range: TimestampRange,
    ) -> Result<Vec<ChainRow>, HistoryStoreError> {
        self.rows(StoreRead::ScanChain { venue, underlying: underlying.into(), range })
    }

    fn properties_as_of(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        ts: i64,
    ) -> Result<Option<SymbolProperties>, HistoryStoreError> {
        self.value(StoreRead::PropertiesAsOf { venue, symbol: symbol.into(), timestamp: ts })
    }

    fn trade_ordinal(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        at: i64,
    ) -> Result<Option<i64>, HistoryStoreError> {
        self.value(StoreRead::TradeOrdinal { venue, symbol: symbol.into(), at })
    }

    fn list_series(&self) -> Result<Vec<SeriesId>, HistoryStoreError> {
        self.rows(StoreRead::ListSeries)
    }

    /// [`PipeMarket`]: this pipe's bar and tick reads of one market, each crossing as [`StoreRead::InMarket`].
    fn in_market(
        &self,
        market: Market,
    ) -> Result<Box<dyn HistoryStore + Send + Sync + '_>, HistoryStoreError> {
        Ok(Box::new(PipeMarket { pipe: self, market }))
    }

    fn prefetch(&self, reads: &[PlannedRead]) {
        self.ask_ahead(reads);
    }

    /// The parent store's answer for a BAR read: the pin check `super::pinned_log` makes, one value read
    /// ([`StoreRead::BarDays`]). No other kind is asked through the pipe (a child stamps only the bars its run
    /// marked), so any other is unknown here, the trait's own answer.
    fn series_days(
        &self,
        kind: StoreKindId,
        venue: SeriesOrigin,
        source: Option<&str>,
        symbol: &str,
        interval: Option<BarInterval>,
        range: TimestampRange,
    ) -> Result<Option<Vec<BarDay>>, HistoryStoreError> {
        let (StoreKindId::Bar, Some(interval)) = (kind, interval) else { return Ok(None) };
        self.value(StoreRead::BarDays {
            venue,
            source: source.map(str::to_string),
            symbol: symbol.into(),
            interval,
            range,
        })
    }

    fn inventory(&self) -> Result<Vec<(SeriesId, SeriesCoverage)>, HistoryStoreError> {
        self.rows(StoreRead::Inventory)
    }

    fn inventory_of(
        &self,
        kinds: &[StoreKindId],
        venues: &[SeriesOrigin],
    ) -> Result<Vec<(SeriesId, SeriesCoverage)>, HistoryStoreError> {
        self.rows(StoreRead::InventoryOf { kinds: kinds.to_vec(), venues: venues.to_vec() })
    }

    fn series_gaps(&self, id: &SeriesId) -> Result<Vec<(i64, i64)>, HistoryStoreError> {
        self.rows(StoreRead::SeriesGaps(id.clone()))
    }

    fn series_facts(
        &self,
        id: &SeriesId,
    ) -> Result<(SeriesCoverage, Vec<String>), HistoryStoreError> {
        self.value(StoreRead::SeriesFacts(id.clone()))
    }

    fn kept_instruments(&self) -> Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError> {
        self.kept(None, Vec::new()).0
    }

    fn stock_splits(&self) -> Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError> {
        self.kept(None, Vec::new()).1
    }

    fn kept_instruments_and_splits(
        &self,
    ) -> (
        Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
        Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
    ) {
        self.kept(None, Vec::new())
    }

    fn kept_instruments_and_splits_of(
        &self,
        venues: &[SeriesOrigin],
    ) -> (
        Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
        Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
    ) {
        self.kept(Some(venues.to_vec()), Vec::new())
    }

    fn kept_instruments_and_splits_of_names(
        &self,
        venues: &[SeriesOrigin],
        names: &[vike_data::KeptNames],
    ) -> (
        Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
        Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
    ) {
        self.kept(Some(venues.to_vec()), names.to_vec())
    }

    /// [`StoreRead::ScanProperties`], one value: `None` is a parent store that does not serve the scan, answered as
    /// `Unsupported`, so the run asks day by day.
    fn scan_symbol_properties(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<(i64, SymbolProperties)>, HistoryStoreError> {
        let read = StoreRead::ScanProperties { venue, symbol: symbol.into(), range };
        self.value::<Option<Vec<(i64, SymbolProperties)>>>(read)?.ok_or_else(|| {
            // not-a-refusal: a capability answer the run reads as "ask day by day" (`dated_ticks`); it reaches no person
            HistoryStoreError::Unsupported(
                "scan_symbol_properties: the hub's store does not serve the properties scan".into(),
            )
        })
    }

    fn scan_equity(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: TimestampRange,
    ) -> Result<Vec<EquitySample>, HistoryStoreError> {
        Err(not_served("scan_equity"))
    }

    fn scan_exec_fills(
        &self,
        _: SeriesOrigin,
        _: &str,
    ) -> Result<Vec<ExecFillRow>, HistoryStoreError> {
        Err(not_served("scan_exec_fills"))
    }

    fn scan_exec_orders(
        &self,
        _: SeriesOrigin,
        _: &str,
    ) -> Result<Vec<ExecOrderRow>, HistoryStoreError> {
        Err(not_served("scan_exec_orders"))
    }

    fn append_bars(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: BarInterval,
        _: &[Bar],
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("append_bars"))
    }

    fn append_quotes(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: &[TickQuote],
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("append_quotes"))
    }

    fn append_trades(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: &[TickTrade],
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("append_trades"))
    }

    fn append_book_updates(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: &[L2BookUpdate],
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("append_book_updates"))
    }

    fn append_symbol_properties(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: &[(i64, SymbolProperties)],
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("append_symbol_properties"))
    }

    fn append_equity(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: &[EquitySample],
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("append_equity"))
    }

    fn append_exec_fills(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: &[ExecFillRow],
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("append_exec_fills"))
    }

    fn append_exec_orders(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: &[ExecOrderRow],
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("append_exec_orders"))
    }

    fn resample_quotes_to_bars(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: BarInterval,
        _: TimestampRange,
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("resample_quotes_to_bars"))
    }

    fn resample_trades_to_bars(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: BarInterval,
        _: TimestampRange,
        _: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Err(not_served("resample_trades_to_bars"))
    }
}
