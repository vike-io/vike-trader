//! The `append_*` verbs of [`Journal`]: one per record variant a live core journals, each
//! building the borrowed write twin of the record and handing it to [`Journal::append`].
//!
//! Every verb has the same shape on purpose: [`Journal::append`] settles a `Snapshot` the write thread is
//! encoding (so the sequence it reads is the next one), raises the header the record needs, encodes the
//! record TYPED (format 39, decision 0316: `crate::codec`, its words through the segment's table) into the ONE payload
//! buffer the journal keeps and frames it, behind the ONE dictionary frame its new words need ([`Journal::frame_typed`]);
//! the framing, the roll trigger and the sync cadence stay in the parent with the state they mutate. An
//! execution report alone frames LAZILY (`append_execution_report`), and a cadence `Snapshot` is ENCODED on the
//! write thread (`append_snap_deferred`). These verbs are the entry points the fold calls, so the `p99` core-hop
//! gate covers them: add no work here. The one exception is an ORDER's write-ahead record (an order command, a
//! strategy submit, a conditional's fire, a margin-call release): it wakes the write thread first
//! (`Journal::wake_writer`, decision 0279's amendment of 2026-11-27), the unpark its fence would otherwise do a few
//! microseconds later, so the wake-up runs while the core decides the order.

use std::io;
use std::sync::Arc;

use vike_execution::{Command, EngineSnapshot, Ingest};
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender, with_order_table_render};

use super::Journal;
use crate::codec::dictionary::SegmentDictionary;
use crate::codec::records::{encode_dictionary_frame, encode_record};
use crate::codec::wire::CodecError;
use crate::format::{
    HEADER, intent_version_needed, release_version_needed, snap_version_needed, version_needed,
};
use crate::record::{
    JournalRecord, JournalRecordRef, JournalSnapshotBooks, JournalSnapshotParts,
    OrderEmulationRecord, PortfolioSample,
};

/// A record the typed codec refuses (a value no build journals): the append fails, as a full disk fails it.
fn unwritable(e: CodecError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("a journal record is not writable: {e}"))
}

/// The owned twin of a held strategy submit's record ([`Journal::append_or_hold`]'s): `None` for a kind no hold holds.
fn held_submit(record: &JournalRecordRef<'_>) -> Option<JournalRecord> {
    match *record {
        JournalRecordRef::StrategySubmit { sequence, now_ms, mount_id, intent, route_key } => {
            Some(JournalRecord::StrategySubmit {
                sequence,
                now_ms,
                mount_id,
                intent: intent.clone(),
                route_key,
            })
        }
        JournalRecordRef::MintedSubmit { sequence, now_ms, request, route_key, replaces } => {
            Some(JournalRecord::MintedSubmit {
                sequence,
                now_ms,
                request: request.clone(),
                route_key,
                replaces: replaces.copied(),
            })
        }
        _ => None,
    }
}

/// The bytes a dictionary frame of `words` takes in a segment: none when there is no word.
fn dictionary_frame_len(words: &[u8]) -> usize {
    if words.is_empty() { 0 } else { 8 + words.len() }
}

/// `f` with `sessions` as this thread's order table (what a key's serde renders through: the named payload of a test's
/// journal, `vike_execution::state_hash`), or as it is when the journal has none.
fn in_table<R>(sessions: Option<&Arc<dyn OrderSessionsRender>>, f: impl FnOnce() -> R) -> R {
    match sessions {
        Some(sessions) => with_order_table_render(sessions, f),
        None => f(),
    }
}

/// A `Snapshot`'s typed payload, encoded on the write thread: its words in a table of its own (it resolves through no
/// segment's), its order keys through `sessions`. `None` for one the codec refuses (a bug): the core's settle fails
/// then, as it does for a panicked encode (`crate::handoff`'s `SnapshotSlot`).
fn snapshot_payload(
    record: &JournalRecordRef<'_>,
    sessions: Option<&dyn OrderSessionsRender>,
) -> Option<Vec<u8>> {
    let mut payload = Vec::new();
    match encode_record(&mut payload, record, &mut SegmentDictionary::default(), sessions) {
        Ok(()) => Some(payload),
        Err(e) => {
            tracing::error!(error = %e, "journal: the codec refused a Snapshot");
            None
        }
    }
}

/// The `Snapshot` record over borrowed parts: the ONE spelling the synchronous [`Journal::append_snap`] and the write
/// thread's encode of [`Journal::append_snap_deferred`] share, so both write the same bytes.
fn snapshot_record<'a>(
    sequence: u64,
    now_ms: i64,
    engines: &'a [EngineSnapshot],
    order_client_id_session: &'a str,
    order_client_id_sequence: u64,
    arm_sequence: u64,
    books: JournalSnapshotParts<'a>,
    hash: u64,
) -> JournalRecordRef<'a> {
    JournalRecordRef::Snapshot {
        sequence,
        now_ms,
        engines,
        order_client_id_session,
        order_client_id_sequence,
        arm_sequence,
        order_emulation_arms: books.order_emulation_arms,
        contingencies: books.contingencies,
        mount_attribution: books.mount_attribution,
        gateway_cursors: books.gateway_cursors,
        held_releases: books.held_releases,
        recent_order_client_ids: books.recent_order_client_ids,
        emulated: books.emulated,
        closed_trades: books.closed_trades,
        awaiting_engines: books.awaiting_engines,
        order_client_id_mounts: books.order_client_id_mounts,
        order_client_id_past_sessions: books.order_client_id_past_sessions,
        rebalances: books.rebalances,
        mount_pnl_peaks: books.mount_pnl_peaks,
        takes: books.takes,
        modifies: books.modifies,
        hash,
    }
}

/// One write-ahead record of a strategy submit, HELD by [`Journal::defer_submits`] until it is framed or dropped:
/// OWNED, under the sequence it takes when framed (nothing else frames before it), so the core lends it nothing it
/// must keep. Its words are not in the segment's table until it is framed: a `Snapshot` settled or a roll before then
/// starts a new table, which a payload encoded at the hold would name stale ids in.
pub(super) struct DeferredSubmit {
    needed: u32,
    record: JournalRecord,
}

impl Journal {
    /// The one append: settle a `Snapshot` the write thread is encoding (it takes the sequence it was handed, so it
    /// is framed BEFORE this record), frame what [`Self::defer_submits`] holds, raise the header to `needed`, encode
    /// `record(sequence)` into the kept payload buffer (no allocation once it has grown) and frame it, eager or
    /// `lazy` ([`Self::frame_record`]). Returns the sequence.
    fn append<'r>(
        &mut self,
        needed: u32,
        lazy: bool,
        record: impl FnOnce(u64) -> JournalRecordRef<'r>,
    ) -> io::Result<u64> {
        self.settle_snapshot()?;
        if self.deferred.is_some() {
            self.end_deferred_submits()?;
        }
        self.require_version(needed);
        let sequence = self.sequence;
        self.frame_record(&record(sequence), lazy)?;
        Ok(sequence)
    }

    /// Encode `record` into the kept payload buffer and frame it under the next sequence: typed
    /// ([`Self::frame_typed`]), or named in a test's `Journal::open_named` journal.
    fn frame_record(&mut self, record: &JournalRecordRef<'_>, lazy: bool) -> io::Result<()> {
        let mut payload = std::mem::take(&mut self.codec.payload);
        payload.clear();
        #[cfg(any(test, feature = "test-support"))]
        if self.codec.named {
            in_table(self.codec.sessions.as_ref(), || {
                crate::frame::encode_into(&mut payload, record)
            });
            let framed = self.frame_into_stage(&payload, lazy);
            self.codec.payload = payload;
            return framed;
        }
        let framed = self.frame_typed(&mut payload, record, lazy);
        self.codec.payload = payload;
        framed
    }

    /// **A typed record and the words it names first** (format 39, decision 0316): `record` encoded through the
    /// segment's table, and the words it defined go in ONE dictionary frame right before it. Both land in this
    /// segment: when they do not fit, the record is encoded again against a new table (every word it names defined
    /// again in front of it) and the journal rolls to a segment sized for both, so a record never names an id its
    /// segment does not define. The roll is the only extra cost, and it falls only there. On an error nothing is framed
    /// and the table is as it was.
    ///
    /// A record that wrote a list param, at any depth of any record kind, raises the segment to
    /// [`crate::format::LIST_VERSION`] here, and one that wrote a typed param kind to
    /// [`crate::format::TYPED_PARAM_VERSION`], before either frame is staged: the ONE place every typed frame passes
    /// (`append`, a deferred submit's framing, `append_or_hold`'s end), so no record kind can miss it. A `Snapshot`
    /// encoded on the write thread is stamped by `snap_version_needed` instead.
    fn frame_typed(
        &mut self,
        payload: &mut Vec<u8>,
        record: &JournalRecordRef<'_>,
        lazy: bool,
    ) -> io::Result<()> {
        let mark = self.codec.dict.len();
        let codec = &mut *self.codec;
        encode_record(payload, record, &mut codec.dict, codec.sessions.as_deref())
            .map_err(unwritable)?;
        if crate::codec::enums::wrote_a_typed_param() {
            self.require_version(crate::format::TYPED_PARAM_VERSION);
        } else if crate::codec::enums::wrote_a_list() {
            self.require_version(crate::format::LIST_VERSION);
        }
        let mut words = std::mem::take(&mut self.codec.words);
        words.clear();
        encode_dictionary_frame(&mut words, &mut self.codec.dict);
        let framed = self.frame_with_words(payload, &mut words, record, lazy, mark);
        self.codec.words = words;
        framed
    }

    /// [`Self::frame_typed`]'s frames: the dictionary frame `words` (none when empty) and the record `payload`, rolled
    /// first, with both encoded again against the new segment's table, when they do not fit this one.
    fn frame_with_words(
        &mut self,
        payload: &mut Vec<u8>,
        words: &mut Vec<u8>,
        record: &JournalRecordRef<'_>,
        lazy: bool,
        mark: usize,
    ) -> io::Result<()> {
        if self.cursor + dictionary_frame_len(words) + 8 + payload.len() > self.stage.len() {
            // the words this segment would have defined are not written: forget them before anything can fail
            self.codec.dict.truncate(mark);
            let mut fresh = SegmentDictionary::default();
            payload.clear();
            encode_record(payload, record, &mut fresh, self.codec.sessions.as_deref())
                .map_err(unwritable)?;
            words.clear();
            encode_dictionary_frame(words, &mut fresh);
            self.roll(HEADER + dictionary_frame_len(words) + 8 + payload.len())?;
            self.codec.dict = fresh;
        }
        if !words.is_empty() {
            self.frame_unnumbered(crate::frame::fnv1a32(words), words, lazy)?;
        }
        self.frame_into_stage(payload, lazy)
    }

    /// Journal one exec-lane ingest message (borrowed — no clone). Returns the assigned seq. An ORDER command's
    /// record wakes the write thread first (`Journal::wake_writer`): its fence follows within microseconds.
    pub fn append_command(&mut self, now_ms: i64, msg: &Ingest) -> io::Result<u64> {
        if matches!(
            msg,
            Ingest::Command(Command::Order(_) | Command::OrderOn(_) | Command::Emulated(_))
        ) {
            self.wake_writer();
        }
        // The place a record can need a newer header than the segment carries (`AdmitSymbol`, v19;
        // an `AdmitSymbol` that names a quote currency, v20; `append_snap` has the `Snapshot` twin): the
        // stamp rises here, before the frame, so a journal that never admits a symbol (or never
        // trades a foreign-quoted one) stays readable by the build it replaced.
        self.append(version_needed(msg), false, |sequence| JournalRecordRef::Command {
            sequence,
            now_ms,
            message: msg,
        })
    }

    /// Raise the segment to the order-list format (`crate::format::ORDER_LIST_VERSION`) before the
    /// core acts on a lone `OUO` leg it ACCEPTED: the leg's write-ahead `Submit` parses in every build,
    /// so only the accept can say it holds one (an order list's own frame stamps itself). A no-op once
    /// raised.
    pub fn stamp_order_list_version(&mut self) {
        self.require_version(crate::format::ORDER_LIST_VERSION);
    }

    /// Journal one mounted strategy's order intent at the `drain_broker` boundary (borrowed — no
    /// clone), write-ahead of the `apply_intent` call it records (mirrors `append_command`). Returns
    /// the assigned seq.
    ///
    /// `route_key` is the route key of the engine the mount lowers the intent onto, or `None` on a core
    /// whose engines an order's venue can tell apart (so its frame bytes do not move). See
    /// [`crate::JournalRecord::StrategySubmit`].
    pub fn append_strategy_submit(
        &mut self,
        now_ms: i64,
        mount_id: vike_model::MountId,
        intent: &vike_model::OrderIntent,
        route_key: Option<vike_model::accounts::account_keys::AccountRef>,
    ) -> io::Result<u64> {
        self.wake_writer();
        // an order list's frame needs the header a build that cannot parse it refuses (v22)
        self.append_or_hold(intent_version_needed(intent), |sequence| {
            JournalRecordRef::StrategySubmit { sequence, now_ms, mount_id, intent, route_key }
        })
    }

    /// Journal a server-minted submit's RESOLVED request (borrowed — no clone), from inside
    /// `apply_intent` right AFTER the order client id is minted for an incoming EMPTY-order-client-id submit. This closes
    /// the minted-order-client-id `execution_order` gap: the write-ahead `Command` for this order carried an empty order client id,
    /// so without this record a reader of the journal could never tie the minted order client id to its
    /// `(venue, symbol, qty, …)` for an order that terminalizes without filling. See
    /// [`crate::JournalRecord::MintedSubmit`]. Returns the assigned seq.
    ///
    /// `route_key` is the RESOLVED routing key of the engine this submit was lowered onto, or
    /// `None` when that engine is the request's venue's sole/default account — the shape
    /// `vike_execution::ReconcileReports::route_key` established, so a single-account box's journal
    /// bytes do not move. See [`crate::JournalRecord::MintedSubmit`] for why the record carries it.
    pub fn append_minted_submit(
        &mut self,
        now_ms: i64,
        req: &vike_model::OrderRequest,
        route_key: Option<vike_model::accounts::account_keys::AccountRef>,
    ) -> io::Result<u64> {
        self.append_minted_submit_replacing(now_ms, req, route_key, None)
    }

    /// [`Self::append_minted_submit`] naming the order this mint `replaces` (a cancel-then-new
    /// modify's new order); `None` writes exactly the frame `append_minted_submit` writes.
    pub fn append_minted_submit_replacing(
        &mut self,
        now_ms: i64,
        req: &vike_model::OrderRequest,
        route_key: Option<vike_model::accounts::account_keys::AccountRef>,
        replaces: Option<&vike_model::orders::client_id::OrderIdKey>,
    ) -> io::Result<u64> {
        // the belt for a release that names a price venue (v24): its write-ahead frame stamped it
        self.append_or_hold(release_version_needed(req), |sequence| {
            JournalRecordRef::MintedSubmit { sequence, now_ms, request: req, route_key, replaces }
        })
    }

    /// Journal one periodic compact portfolio observation (borrowed — no clone). See
    /// [`crate::JournalRecord::PortfolioSnapshot`]. Returns the assigned seq.
    pub fn append_portfolio_snap(
        &mut self,
        now_ms: i64,
        sample: &PortfolioSample,
    ) -> io::Result<u64> {
        self.append(crate::format::BASE_VERSION, false, |sequence| {
            JournalRecordRef::PortfolioSnapshot { sequence, now_ms, sample }
        })
    }

    /// Journal one emulated conditional's RESOLVED terms right after its `arm_id` is minted
    /// (borrowed — no clone). See [`crate::JournalRecord::OrderEmulationArmed`]. Returns the assigned seq.
    pub fn append_conditional_armed(
        &mut self,
        now_ms: i64,
        arm_id: OrderIdKey,
        resolved: &OrderEmulationRecord,
    ) -> io::Result<u64> {
        self.append(crate::format::BASE_VERSION, false, |sequence| {
            JournalRecordRef::OrderEmulationArmed { sequence, now_ms, arm_id: &arm_id, resolved }
        })
    }

    /// Journal one emulated conditional's FIRE, write-ahead of the release it causes (borrowed —
    /// no clone). See [`crate::JournalRecord::OrderEmulationFire`]. Returns the assigned seq.
    ///
    /// `route_key` is the route key of the engine the arm fires onto, with
    /// [`Self::append_strategy_submit`]'s absence rule.
    pub fn append_conditional_fire(
        &mut self,
        now_ms: i64,
        arm_id: OrderIdKey,
        trigger_px: f64,
        req: &vike_model::OrderRequest,
        route_key: Option<vike_model::accounts::account_keys::AccountRef>,
    ) -> io::Result<u64> {
        self.wake_writer();
        self.append(crate::format::BASE_VERSION, false, |sequence| {
            JournalRecordRef::OrderEmulationFire {
                sequence,
                now_ms,
                arm_id: &arm_id,
                trigger_price: trigger_px,
                request: req,
                route_key,
            }
        })
    }

    /// Journal one emulated conditional's DISARM, write-ahead of the book mutation it records.
    /// See [`crate::JournalRecord::OrderEmulationDisarmed`]. Returns the assigned seq.
    pub fn append_conditional_disarmed(
        &mut self,
        now_ms: i64,
        arm_id: OrderIdKey,
    ) -> io::Result<u64> {
        self.append(crate::format::BASE_VERSION, false, |sequence| {
            JournalRecordRef::OrderEmulationDisarmed { sequence, now_ms, arm_id: &arm_id }
        })
    }

    /// Journal one auto-liquidation's RELEASED reduce-only MARKET order (borrowed — no clone),
    /// write-ahead of the `apply_intent` release it records.
    ///
    /// `mount_id` is `None` for the ACCOUNT-wide margin-call sweep and `Some(id)` for the per-mount
    /// budget latch's flatten, which ONE mount owns — see [`crate::JournalRecord::MarginCallLiquidate`] for
    /// why that distinction has to survive to disk. Returns the assigned seq.
    ///
    /// `route_key` is the RESOLVED routing key of the BREACHING engine — the one whose book this
    /// liquidation closes — or `None` when that engine is the request's venue's sole/default
    /// account. Same additive shape and same byte-identity argument as
    /// [`Self::append_minted_submit`]'s.
    pub fn append_margin_call_liquidate(
        &mut self,
        now_ms: i64,
        req: &vike_model::OrderRequest,
        mount_id: Option<vike_model::MountId>,
        route_key: Option<vike_model::accounts::account_keys::AccountRef>,
    ) -> io::Result<u64> {
        self.wake_writer();
        self.append(crate::format::BASE_VERSION, false, |sequence| {
            JournalRecordRef::MarginCallLiquidate {
                sequence,
                now_ms,
                request: req,
                mount_id,
                route_key,
            }
        })
    }

    /// Journal one MANAGED GTD/Day expiry DECISION (the order's key), write-ahead of the
    /// `cancel_order` it records. See [`crate::JournalRecord::GtdExpire`] for why this is an audit marker
    /// rather than a replayable command. Returns the assigned seq.
    pub fn append_gtd_expire(
        &mut self,
        now_ms: i64,
        order_client_id: OrderIdKey,
        engine: usize,
    ) -> io::Result<u64> {
        self.append(crate::format::BASE_VERSION, false, |sequence| JournalRecordRef::GtdExpire {
            sequence,
            now_ms,
            order_client_id: &order_client_id,
            engine,
        })
    }

    /// Journal one WALL-CLOCK SCHEDULE FIRE DECISION (borrowed `tag` — no clone). See
    /// [`crate::JournalRecord::ScheduleFire`]: a replay-neutral audit marker. Returns the assigned seq.
    ///
    /// ⚠ No core writes it since the schedule mechanism was deleted (ABI 21, 2026-12-12); it stays, for a test build
    /// only, so a test can write the segment an older build left, which this build still reads.
    #[cfg(any(test, feature = "test-support"))]
    pub fn append_schedule_fire(
        &mut self,
        now_ms: i64,
        mount_id: vike_model::MountId,
        tag: &str,
    ) -> io::Result<u64> {
        self.append(crate::format::BASE_VERSION, false, |sequence| JournalRecordRef::ScheduleFire {
            sequence,
            now_ms,
            mount_id,
            tag,
        })
    }

    /// Journal one SHARED CLOSE whose grace ran out, write-ahead of the strategy step it releases. See
    /// [`crate::JournalRecord::SharedCloseTimeout`]: a replay-neutral decision marker, and the first one
    /// raises the header to `crate::format::SHARED_CLOSE_VERSION`. Returns the assigned seq.
    ///
    /// ⚠ No core writes it since format 36 (a moment's timeout is [`Self::append_moment_timeout`]); it stays, for a
    /// test build only, so a test can write the segment an older build left, which this build still reads.
    #[cfg(any(test, feature = "test-support"))]
    pub fn append_shared_close_timeout(
        &mut self,
        now_ms: i64,
        mount_id: &str,
        close_ms: i64,
        input: &str,
    ) -> io::Result<u64> {
        self.append(crate::format::SHARED_CLOSE_VERSION, false, |sequence| {
            JournalRecordRef::SharedCloseTimeout { sequence, now_ms, mount_id, close_ms, input }
        })
    }

    /// Journal one live MOMENT of venue `venue` closing at `close_ms`, released without the bars of `series` and the
    /// `inputs` (each its mount and its declared name) for `cause`, write-ahead of its fold. See
    /// [`crate::JournalRecord::MomentTimeout`]: a replay-neutral decision marker, and the first one raises the header to
    /// `crate::format::MOMENT_VERSION`. Returns the assigned seq.
    pub fn append_moment_timeout(
        &mut self,
        now_ms: i64,
        venue: vike_model::Venue,
        close_ms: i64,
        series: &[vike_model::SeriesKey],
        inputs: &[(vike_model::MountId, compact_str::CompactString)],
        cause: crate::MomentTimeoutCause,
    ) -> io::Result<u64> {
        self.append(crate::format::MOMENT_VERSION, false, |sequence| {
            JournalRecordRef::MomentTimeout {
                sequence,
                now_ms,
                venue,
                close_ms,
                series,
                inputs,
                cause,
            }
        })
    }

    /// Journal that mount `mount_id` opened on `strategy_file`, once, as the mount opens (never per event).
    /// See [`crate::JournalRecord::StrategyFileMounted`]: replay-neutral, and the first one raises the header
    /// to `crate::format::STORED_WORDS_VERSION`. Returns the assigned seq.
    pub fn append_strategy_file_mounted(
        &mut self,
        now_ms: i64,
        mount_id: vike_model::MountId,
        strategy_file: &crate::JournalStrategyFile,
    ) -> io::Result<u64> {
        self.append(crate::format::STORED_WORDS_VERSION, false, |sequence| {
            JournalRecordRef::StrategyFileMounted { sequence, now_ms, mount_id, strategy_file }
        })
    }

    /// Journal one FORECAST mount `mount_id`'s strategy published at `now_ms` (its decision time) for `symbol` on
    /// `venue`. See [`crate::JournalRecord::Forecast`]: replay-neutral, and the first one raises the header to
    /// `crate::format::FORECAST_VERSION`. Returns the assigned seq.
    pub fn append_forecast(
        &mut self,
        now_ms: i64,
        mount_id: vike_model::MountId,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        forecast: vike_model::Forecast,
    ) -> io::Result<u64> {
        self.append(crate::format::FORECAST_VERSION, false, |sequence| JournalRecordRef::Forecast {
            sequence,
            now_ms,
            mount_id,
            venue,
            symbol,
            forecast,
        })
    }

    /// Journal one EXECUTION REPORT, what the OMS states right after a fold (borrowed — no clone). See
    /// [`crate::JournalRecord::ExecutionReport`]: replay-neutral, and the first one raises the header to
    /// `crate::format::EXECUTION_REPORT_VERSION`. Returns the assigned seq.
    ///
    /// The one LAZY frame: no order waits for a report, so it reaches the file with the next record's hand-off,
    /// or once the write thread has nothing else to do (`crate::handoff`'s module doc).
    pub fn append_execution_report(
        &mut self,
        now_ms: i64,
        report: &vike_model::orders::ExecutionReport,
    ) -> io::Result<u64> {
        self.append(crate::format::EXECUTION_REPORT_VERSION, true, |sequence| {
            JournalRecordRef::ExecutionReport { sequence, now_ms, report }
        })
    }

    /// Journal that the reports owed for `(after_sequence, through_sequence]` of journal `journal_id` could not be
    /// regenerated, and why. See [`crate::JournalRecord::ExecutionReportsUnverified`]; the first one raises the
    /// header to `crate::format::EXECUTION_REPORT_VERSION`. Returns the assigned seq.
    pub fn append_execution_reports_unverified(
        &mut self,
        now_ms: i64,
        journal_id: &str,
        (after_sequence, through_sequence): (u64, u64),
        (from_ms, to_ms): (Option<i64>, Option<i64>),
        order_client_ids: &[vike_model::orders::client_id::OrderIdKey],
        causes: &[vike_errors::ErrorCode],
    ) -> io::Result<u64> {
        self.append(crate::format::EXECUTION_REPORT_VERSION, false, |sequence| {
            JournalRecordRef::ExecutionReportsUnverified {
                sequence,
                now_ms,
                journal_id,
                after_sequence,
                through_sequence,
                from_ms,
                to_ms,
                order_client_ids,
                causes,
            }
        })
    }

    /// Journal every account's open positions as the core holds them, or why it cannot know them. See
    /// [`crate::JournalRecord::PositionSnapshot`]: replay-neutral, once per boot, on the
    /// `crate::format::EXECUTION_REPORT_VERSION` step. Returns the assigned seq.
    pub fn append_position_snapshot(
        &mut self,
        now_ms: i64,
        accounts: &[crate::JournalPositionSnapshotAccount],
    ) -> io::Result<u64> {
        self.append(crate::format::EXECUTION_REPORT_VERSION, false, |sequence| {
            JournalRecordRef::PositionSnapshot { sequence, now_ms, accounts }
        })
    }

    /// Journal a count of repeated denials and the order client id range their ids came from. See
    /// [`crate::JournalRecord::DeniedRepeat`]: replay-neutral, and the first one raises the header to
    /// `crate::format::DENIED_REPEAT_VERSION`. Returns the assigned seq.
    pub fn append_denied_repeat(
        &mut self,
        now_ms: i64,
        repeat: &crate::JournalDeniedRepeat,
    ) -> io::Result<u64> {
        self.append(crate::format::DENIED_REPEAT_VERSION, false, |sequence| {
            JournalRecordRef::DeniedRepeat { sequence, now_ms, repeat }
        })
    }

    /// Journal what a flatten's close took, before any of it moves and before the close is minted. See
    /// [`crate::JournalRecord::OrderTakeClose`]: the first one raises the header to `crate::format::CLOSES_TAKEN_VERSION`.
    /// Returns the assigned seq.
    pub fn append_takes(
        &mut self,
        now_ms: i64,
        take: &crate::JournalOrderTakeClose,
    ) -> io::Result<u64> {
        self.append(crate::format::CLOSES_TAKEN_VERSION, false, |sequence| {
            JournalRecordRef::OrderTakeClose { sequence, now_ms, take }
        })
    }

    /// **Hold the write-ahead records of the ONE strategy submit about to be lowered** ([`Self::append_strategy_submit`]
    /// and [`Self::append_minted_submit_replacing`] keep a copy instead of framing it) until the core knows whether the
    /// pre-trade gate denies it as it denied the same key before, which it then counts in a
    /// [`crate::JournalRecord::DeniedRepeat`] and drops ([`Self::drop_deferred_submits`]). Anything else frames them, in
    /// order and before itself: any other append, a `Snapshot`, [`Self::flush`], the stop, or
    /// [`Self::end_deferred_submits`], which the core calls before the order can leave the process and once it is
    /// lowered. The sequence numbers are taken at the frame, so a dropped pair leaves no gap.
    pub fn defer_submits(&mut self) {
        if self.deferred.is_none() {
            self.deferred = Some(Vec::with_capacity(2));
        }
    }

    /// How many records [`Self::defer_submits`] holds, `None` while it holds none and is not holding.
    pub fn deferred_submits(&self) -> Option<usize> {
        self.deferred.as_ref().map(Vec::len)
    }

    /// Frame what [`Self::defer_submits`] holds, in order, and stop holding. Nothing to do while nothing is held.
    pub fn end_deferred_submits(&mut self) -> io::Result<()> {
        let Some(held) = self.deferred.take() else { return Ok(()) };
        self.settle_snapshot()?;
        for DeferredSubmit { needed, record } in held {
            let sequence = crate::record_sequence(&record);
            // can't-happen guard: every other frame frames what is held first
            if sequence != self.sequence {
                let why =
                    crate::RefusalJournalIo::HeldSubmitOutOfOrder { sequence, at: self.sequence };
                return Err(io::Error::other(why.to_string()));
            }
            let Some(record) = record.submit_ref() else {
                // not-a-refusal: `append_or_hold` holds the two submits alone; another record is a bug of this file
                return Err(io::Error::other("a held record is no strategy submit"));
            };
            self.require_version(needed);
            self.frame_record(&record, false)?;
        }
        Ok(())
    }

    /// [`Self::append`] for a strategy submit's write-ahead record, or, while [`Self::defer_submits`] holds, the
    /// record kept OWNED under the sequence it will take and that sequence returned: encoded once here, so a record
    /// the codec refuses is refused as an append is, then held as its owned twin ([`held_submit`]: a clone of the
    /// record's fields, never a decode of its bytes) and encoded again when the hold ends. Only while a denial streak
    /// holds the key: never the ordinary order's path.
    fn append_or_hold<'r>(
        &mut self,
        needed: u32,
        record: impl FnOnce(u64) -> JournalRecordRef<'r>,
    ) -> io::Result<u64> {
        if self.deferred.is_none() {
            return self.append(needed, false, record);
        }
        let sequence = self.next_sequence();
        let (mut bytes, mut words) = (Vec::new(), SegmentDictionary::default());
        let record = record(sequence);
        // encoded once, so a record the codec refuses is refused here as an append is; kept as its owned twin (the
        // writer holds no read face to decode it back by: decision 0317's amendment of 2026-12-28)
        encode_record(&mut bytes, &record, &mut words, self.codec.sessions.as_deref())
            .map_err(unwritable)?;
        let record = held_submit(&record).ok_or_else(|| unwritable(CodecError::Refused))?;
        if let Some(held) = self.deferred.as_mut() {
            held.push(DeferredSubmit { needed, record });
        }
        Ok(sequence)
    }

    /// Drop, unwritten, what [`Self::defer_submits`] holds and stop holding: the order was denied and the denial is
    /// counted ([`crate::JournalRecord::DeniedRepeat`]). Returns how many records were dropped.
    pub fn drop_deferred_submits(&mut self) -> usize {
        self.deferred.take().map_or(0, |held| held.len())
    }

    /// Journal a full-state snapshot-as-command (borrowed slices — no clone). `arm_sequence` is the
    /// runtime's emulated-conditional arm-id counter, stamped next to `order_client_id_sequence`; `conditionals`
    /// is the resting conditional books, in fire order; `contingencies` is the resting OTO/OCO
    /// book (held exits carry their request); `mount_attribution` is the per-mount attribution ledgers;
    /// `gateway_cursors` is each gateway ring's resume point, one `(route key, cursor)` per account —
    /// the four ride together as [`JournalSnapshotParts`]; see the [`crate::JournalRecord::Snapshot`] field docs for
    /// why each rides the Snapshot. `engines` in their canonical form, the trade-id lists sorted
    /// (`Engine::snapshot_state`, `Engine::journal_snapshot`), as `hash` read them. Returns the seq.
    pub fn append_snap(
        &mut self,
        now_ms: i64,
        engines: &[vike_execution::EngineSnapshot],
        order_client_id_session: &str,
        order_client_id_sequence: u64,
        arm_sequence_value: u64,
        books: JournalSnapshotParts<'_>,
        hash: u64,
    ) -> io::Result<u64> {
        // A `Snapshot` holding a foreign-quoted symbol's rate table needs the header a build that reads
        // it as base units cannot pass (v20), and one whose contingency book holds an OUO leg the
        // header a build that reads it as OCO cannot pass (v22), and one holding a release that names a
        // price venue the header a build that cannot parse it refuses (v24): normally already raised by
        // the record that made it, and carried through every roll; this is one `any` over each per `Snapshot`.
        let needed = snap_version_needed(
            (engines, books.awaiting_engines),
            books.contingencies,
            (books.held_releases, books.modifies),
            (books.emulated, books.rebalances, books.takes),
        );
        self.append(needed, false, |sequence| {
            snapshot_record(
                sequence,
                now_ms,
                engines,
                order_client_id_session,
                order_client_id_sequence,
                arm_sequence_value,
                books,
                hash,
            )
        })
    }

    /// **The cadence `Snapshot` of a live core, ENCODED ON THE WRITE THREAD** (decision 0279, amended 2026-11-19):
    /// [`Self::append_snap`] for parts the core hands over by value, with the canonical order of each engine's trade-id
    /// lists (`vike_execution::EngineSnapshot::sort_trade_ids`: the core hands them over in no order,
    /// `Engine::journal_snapshot_unsorted`), the hash (`vike_execution::state_hash` of `engines`), the typed payload
    /// (its own word table) and the frame check computed off the core thread.
    /// The core thread only moves the parts into a job here (and later copies the encoded frame into its stage).
    ///
    /// The `Snapshot` takes the sequence the next record would have taken and the place it would have taken: until
    /// it is framed nothing else is, because every append, [`Self::flush`] and `Drop` settle it first: frame it once
    /// the write thread has encoded it, wait while it is encoding it (CPU, never I/O), or encode it right there when
    /// the write thread has not taken it up yet. The core's idle point ([`Self::settle_pending_snapshot`]) frames it
    /// once it is encoded and never waits for the encode; past its bound it encodes one the write thread has not taken
    /// up ([`Self::settle_snapshot_unless_encoding`]). So the file holds the bytes [`Self::append_snap`] would have written for the same parts, at the
    /// same position, and a restore reads them as it always did. What is NOT the same: until it is settled the
    /// `Snapshot` is in no page cache, which is decision 0279's accepted window for a non-order record; and an
    /// order's [`crate::WriteFence`] never waits for it (it is no record of the order). The checkpoint sync is
    /// asked for when it is framed. Returns its sequence.
    pub fn append_snap_deferred(
        &mut self,
        now_ms: i64,
        mut engines: Vec<EngineSnapshot>,
        order_client_id_session: String,
        (order_client_id_sequence, arm_sequence_value): (u64, u64),
        books: JournalSnapshotBooks,
    ) -> io::Result<u64> {
        self.settle_snapshot()?;
        self.end_deferred_submits()?;
        self.require_version(snap_version_needed(
            (&engines, &books.awaiting_engines),
            &books.contingencies,
            (&books.held_releases, &books.modifies),
            (&books.emulated, &books.rebalances, &books.takes),
        ));
        let sequence = self.sequence;
        #[cfg(any(test, feature = "test-support"))]
        let named = self.codec.named;
        let sessions = self.codec.sessions.clone();
        // the hash is the snapshot's serde, a key's text through the core's table
        self.hand_snapshot(Box::new(move || {
            in_table(sessions.as_ref(), || {
                // the core hands the trade-id lists over in no order: their canonical order, by text, is taken here,
                // off the core thread, before the hash and the bytes read them
                for e in &mut engines {
                    e.sort_trade_ids();
                }
                let hash = vike_execution::state_hash(&engines);
                let record = snapshot_record(
                    sequence,
                    now_ms,
                    &engines,
                    &order_client_id_session,
                    order_client_id_sequence,
                    arm_sequence_value,
                    books.parts(),
                    hash,
                );
                // a test's named journal (`Journal::open_named`)
                #[cfg(any(test, feature = "test-support"))]
                if named {
                    let mut payload = Vec::new();
                    crate::frame::encode_into(&mut payload, &record);
                    return Some(payload);
                }
                snapshot_payload(&record, sessions.as_deref())
            })
        }));
        Ok(sequence)
    }
}
