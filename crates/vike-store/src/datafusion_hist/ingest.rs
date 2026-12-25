//! The WRITE path of [`HistoryStoreDataFusion`]: split a batch by UTC day, seal one part per date, publish
//! the manifest once, idempotent by commit key — plus the `SeriesCodec`-generic append shape every
//! `HistoryStore::append_*` verb is a one-line call onto.
//!
//! Split out of `datafusion_hist.rs` by concern, bodies verbatim. This file holds the seal → WAL →
//! publish sequence (`commit_rows` / `commit_rows_inner`), the grouped verbs (`append_*_grouped`),
//! the superseding verbs (`append_*_superseding`), the key-only `spend_keys_without_rows` and the
//! external-Parquet loader `append_bars_from_parquet`. What stays in the parent is what every writer
//! shares: the supersede decision (`SupersedeStep`), the path helpers and the `HistoryStore` impl,
//! whose verbs reach this file through `append_series`. The bulk profile's own commit path is
//! `super::bulk`'s, not this file's.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use datafusion::arrow::array::ArrayRef;
use datafusion::arrow::datatypes::Schema;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::prelude::{ParquetReadOptions, SessionContext, col};

use vike_marketdata::interval::MarketDay;
use vike_marketdata::{
    Bar, L2BookUpdate, TickQuote, TickTrade, consolidate_quotes_in, consolidate_trades,
};

use crate::hist_maint::{Durability, WriteOpts, WriteProfile};
use vike_data::store::hist::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_data::store::series::SeriesId;
use vike_model::time::UtcDay;
use vike_model::{EquitySample, StoreKindId};

use super::codec::{
    BarCodec, BookCodec, EquityCodec, QuoteCodec, SeriesCodec, TradeCodec, book_rows, f64_col,
    i64_col,
};
use super::delta::DeltaFrame;
use super::manifest::{SeriesLock, publish, seal_into_manifest};
use super::merge::part_dir;
use super::wal::{wal_append, wal_rewrite_keeping_unapplied};
use super::{
    HistoryStoreDataFusion, PriceWrite, SupersedeStep, WrittenPrices, file_url, interval_ms, q,
    unlink_superseded,
};

impl HistoryStoreDataFusion {
    // ---- ingest: split a batch by UTC day, seal one part per date, publish once (idempotent) --

    /// Append `ts.len()` rows to `series_dir`, split into one sealed part per UTC `date=`, then
    /// publish the manifest ONCE (atomic). `build_cols(idxs)` builds the Arrow columns for a row
    /// subset — the caller indexes its own slice, so this stays schema-agnostic. Idempotent by
    /// `commit_key` (batch-level, never per-row value). Returns rows written (0 if the key was
    /// already committed or the batch is empty).
    fn commit_rows<F>(
        &self,
        series_dir: &Path,
        commit_key: Option<&str>,
        ts: &[i64],
        schema: Arc<Schema>,
        build_cols: F,
        profile: WriteProfile,
    ) -> Result<usize, HistoryStoreError>
    where
        F: Fn(&[usize]) -> Vec<ArrayRef>,
    {
        self.commit_rows_inner(series_dir, commit_key, None, ts, schema, build_cols, profile)
    }

    /// [`Self::commit_rows`], with an extra `supersede_key`: if `Some`, remove — in the SAME locked
    /// manifest publish that seals `rows` — every file whose ENTIRE commit-key set is exactly
    /// `[supersede_key]`. A no-op removal (no such file, or `supersede_key` is `None`) costs one extra
    /// pass over the manifest already held in memory. Physical files are unlinked only AFTER the
    /// publish durably succeeds — manifest-first, exactly like [`Self::apply_retention_at`].
    ///
    /// ⚠ **Does not short-circuit on an empty `ts`.** A settled window that genuinely has nothing new
    /// to add must still be able to clean up a stale provisional entry from an earlier, incomplete
    /// fetch of the same window — an early return here would strand that entry forever. The seal step
    /// alone is skipped when `ts` is empty (matching [`Self::commit_rows`]'s existing contract: an
    /// empty batch spends no key and writes nothing); the supersede check always runs.
    ///
    /// ⚠ **A superseding commit must be KEYED, and a keyless one is refused before anything is
    /// locked or read.** [`seal_into_manifest`] builds a part's key list as the commit key chained
    /// with the stamp, so a keyless seal would carry `[supersede_key]` ALONE — the very key set of
    /// the provisional part it had just removed. The next supersede of that key would then delete
    /// it wholesale, keyless rows included, and a repeat of the call would replace it again rather
    /// than being idempotent. No production caller does this; the refusal keeps a future one from
    /// starting. `commit_key: None` with no `supersede_key` stays the plain keyless append. The WAL
    /// replay never meets the check: a WAL record is always keyed.
    fn commit_rows_inner<F>(
        &self,
        series_dir: &Path,
        commit_key: Option<&str>,
        supersede_key: Option<&str>,
        ts: &[i64],
        schema: Arc<Schema>,
        build_cols: F,
        profile: WriteProfile,
    ) -> Result<usize, HistoryStoreError>
    where
        F: Fn(&[usize]) -> Vec<ArrayRef>,
    {
        // Every append lands here: the one place a market handle's write door is decided.
        self.refuse_a_market_of_no_provider(series_dir)?;
        if let (None, Some(sk)) = (commit_key, supersede_key) {
            // NOT the supersede refusal (`HistoryStoreError::is_supersede_refusal`): a backfill
            // steps over a refused KEY, and this is a caller's mistake it must not step over.
            return Err(HistoryStoreError::Query(format!(
                "a superseding commit must be keyed: supersede_key {sk:?} came with no commit_key, \
                 and a keyless seal would carry [{sk:?}] alone — the key set of the part it \
                 removes. Nothing was locked, read or written"
            )));
        }
        let guard = SeriesLock::acquire(series_dir)?;
        // The manifest this series' last commit kept, while no other writer has moved its files; a
        // path below that returns early with `m` edited and unpublished drops it (see
        // `manifest_to_write`).
        let mut m = self.manifest_to_write(&guard, series_dir)?;
        // idempotency: a batch key already committed is a no-op (NEVER dedup by row value).
        // `has_commit` asks the manifest's commit index, then the parts that hold the key's rows —
        // see `Manifest::has_commit`.
        if let Some(k) = commit_key
            && m.has_commit(k)
        {
            self.keep_manifest(&guard, series_dir, m);
            return Ok(0);
        }
        // Decide what a supersede must do BEFORE sealing anything — see `plan_supersede`'s doc for
        // why this ordering is load-bearing (checking after sealing lets the freshly-sealed part,
        // once stamped, answer its own "already folded away" question). `Err` means "already folded
        // into a multi-key part" and this whole call is refused before anything is sealed or
        // published. The WAL replay decides through the SAME step — see `SupersedeStep`.
        let step = SupersedeStep::decide(&m, supersede_key)?;

        let mut written = 0usize;
        let mut frame = DeltaFrame { version: m.version, ..Default::default() };
        if !ts.is_empty() {
            // (1) WAL the accepted append + fsync it BEFORE sealing, so a crash before the manifest
            // publish (2) is recovered on next open. Keyed appends only — keyless has no key to guard
            // a replay against (see the WAL section), so it keeps today's manifest-boundary
            // durability.
            let whole = match commit_key {
                Some(k) => {
                    let all: Vec<usize> = (0..ts.len()).collect();
                    let batch =
                        RecordBatch::try_new(schema.clone(), build_cols(&all)).map_err(q)?;
                    // `supersede_key` rides in the SAME WAL record as the rows it is paired with —
                    // see `wal`'s module doc for why: without it, a crash in the exact window
                    // `skip_publish_for_test` simulates below would recover the seal on reopen with
                    // no memory that a supersede was ever requested. The RAW `supersede_key` goes to
                    // the WAL (recovery re-derives its own step from the recovered manifest state),
                    // not `step.stamp`.
                    wal_append(series_dir, k, supersede_key, &batch)?;
                    Some(batch)
                }
                None => None,
            };
            // The columns are built ONCE: a part holding every row (one UTC day, so its indices are
            // `0..n` in order) is the WAL record's batch itself. Only the parts of a batch that
            // straddles a midnight are built from the rows again.
            let cols = |idxs: &[usize]| match &whole {
                Some(batch) if idxs.len() == ts.len() => {
                    debug_assert!(idxs.iter().copied().eq(0..ts.len()));
                    batch.columns().to_vec()
                }
                _ => build_cols(idxs),
            };
            // (2a) seal one parquet part per UTC day into the manifest struct (still in memory).
            let (sealed_written, sealed_frame) = seal_into_manifest(
                series_dir,
                &mut m,
                commit_key,
                step.stamp.as_slice(),
                ts,
                &schema,
                cols,
                WriteOpts { profile, durability: Durability::Fsync },
            )?;
            if self.skip_publish_for_test.load(Ordering::SeqCst) {
                // TEST-ONLY: parts sealed + WAL fsynced, but the manifest is NOT published — exactly
                // the (1)→(2) crash window `commit_rows` has always reproduced (see
                // `skip_publish_for_test`'s own doc comment). ⚠ This is EXACTLY the window a
                // supersede would be LOST in if the WAL record above did not also carry
                // `supersede_key`: a crash here means `commit_key`'s rows never became durable, so a
                // retry — or a fresh `open`'s recovery sweep — must redo the WHOLE commit, supersede
                // included, from the WAL record alone (a retry through this function cannot help: it
                // would hit `has_commit(commit_key)` above and return `Ok(0)` before the supersede
                // logic below ever ran again). `wal::recover_series` is what actually finishes this
                // window on next open, replaying both the seal AND this same exact-match removal from
                // that one WAL record, through the same `SupersedeStep`.
                return Ok(sealed_written);
            }
            written = sealed_written;
            frame = sealed_frame;
        }
        // (2b) supersede: fold the removal decided above into the SAME frame the seal (if any)
        // already populated, so one publish carries both the add and the remove atomically — by
        // (name, date) IDENTITY, never by re-matching a key set, because the part just sealed may
        // itself carry `supersede_key` now (`step.stamp`). (2c) publish by APPENDING a framed delta
        // record and fsyncing it — the durability boundary. It was a whole-manifest rewrite until
        // v3; on the live box's largest series that was 104 MB per commit, and `manifest.rs`'s
        // module doc carries the measurement. The atomicity the rewrite bought comes from the
        // framing instead (`delta.rs`), and the fsync this waits on is a few hundred bytes rather
        // than the whole file. Skipped when there is nothing to publish (an empty settled batch with
        // no stale key to supersede either) — the same no-op `commit_rows` has always had for an
        // empty `ts`.
        let published = step.publish(series_dir, &mut m, frame, self.fold_bytes())?;
        // (3) the commit_key is now durable in the manifest → GC the applied WAL record(s)
        if published.published && commit_key.is_some() {
            wal_rewrite_keeping_unapplied(series_dir, &m)?;
        }
        self.keep_manifest(&guard, series_dir, m);
        if self.stop_after_supersede_publish_for_test.load(Ordering::SeqCst) {
            // TEST-ONLY: the publish above has, by this point, already succeeded (the new manifest is
            // durable and no longer lists any superseded file), but nothing below has unlinked the
            // superseded file(s) from disk yet. This is the exact crash window "manifest-first,
            // unlink-after" exists to make harmless — see `stop_after_supersede_publish_for_test`.
            return Ok(written);
        }
        unlink_superseded(published.to_unlink);
        Ok(written)
    }

    // ---- append_series: the SeriesCodec-generic shape behind every HistoryStore append_* method ---
    // (dedup site: these were 5 nearly-identical append bodies, differing only in which `codec::`
    // schema/columns trio ran). `commit_rows` above already took its `schema`/`build_cols` as
    // parameters — `append_series` just supplies them FROM the codec, so behavior (schema Arc,
    // column builders, WAL/manifest path) is unchanged; see [`codec::SeriesCodec`] for the
    // byte-identity argument. Its read twin, `scan_series`, stays in the parent beside the other
    // scan helpers.

    /// Append MANY symbols' rows to ONE grouped series in a SINGLE commit — the write shape
    /// storage-study item #5 exists for.
    ///
    /// **This, not the `group=` path, is where the win lives.** Pointing the existing per-symbol
    /// verbs at a shared directory would be strictly WORSE than today: 562 `append_quotes` calls
    /// against one series dir contend on ONE `SeriesLock` and still pay 562 commits, where today's
    /// 562 independent series at least lock independently. The 201x measured in PR #938 came from
    /// one call carrying all the rows — which is exactly what this verb is.
    ///
    /// Every row carries its own symbol (the additive `symbol_col` column), so one part holds the
    /// whole group and reads tell rows apart by that column instead of by the path.
    ///
    /// **Rejects rows with an empty symbol.** On a per-symbol path an empty symbol is legal and
    /// means "tag me from the path" — here there is no such path, so an empty symbol would make a
    /// row permanently unattributable and silently invisible to every `scan_*(venue, symbol)`.
    /// Enforced writer-side rather than papered over on read.
    /// Quotes for many symbols → one grouped series, one commit.
    pub fn append_quotes_grouped(
        &self,
        venue: &str,
        group: &str,
        ticks: &[TickQuote],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.append_grouped::<QuoteCodec>(
            StoreKindId::Quote,
            venue,
            group,
            ticks,
            commit_key,
            |r| &r.symbol,
        )
    }

    /// `HistoryStore::append_equity` by its venue WORD: the live recorder's equity lane writes the
    /// `"portfolio"` namespace, which is no `SeriesOrigin` (that verb's ⚠), so it cannot go through the trait.
    pub(crate) fn append_equity_words(
        &self,
        venue: &str,
        symbol: &str,
        rows: &[EquitySample],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.append_series::<EquityCodec>(
            &self.ticks_dir(StoreKindId::Equity, venue, symbol),
            commit_key,
            rows,
            WriteProfile::Hot,
        )
    }

    /// Quotes into the SOURCE LANE `source` of `(venue, symbol)`:
    /// `kind=quote/venue=…/source=…/symbol=…`, a leaf with its own manifest, commit log and lock.
    ///
    /// It exists for two cases. A live tape whose venue also has an archive under the sourceless leaf
    /// (decision 0193's Dukascopy slice): this store dedups by commit key and never by row, so a tape
    /// beside an archive in ONE leaf stores a tick twice, doubles the `volume` of every bar resampled
    /// over it, and lets compaction fold a provisional part into a multi-key part whose settled
    /// commit is then refused for good. `crates/vike-backfill/src/venues/dukascopy_lane_tests.rs`
    /// measures all three. And the marks of a tape's holes
    /// (`vike_data::store::store_kind::QUOTE_HOLES_LANE`), which are no quotes.
    ///
    /// ⚠ **Only a read that names the lane reads these rows.** `scan_quotes` and its siblings walk the
    /// sourceless leaf and the sourceless `group=` leaves only (`scan_symbol_across_layouts`), so a
    /// backtest and a chart never see them; `scan_quotes_sourced_capped` is the explicit read. A way for
    /// those consumers to name a lane is the rest of the design's stage 8
    /// (`docs/superpowers/specs/2026-09-07-store-source-dimension-design.md`), and it is not built.
    pub fn append_quotes_sourced(
        &self,
        venue: &str,
        source: &str,
        symbol: &str,
        ticks: &[TickQuote],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Self::refuse_a_hostile_symbol(symbol)?;
        Self::refuse_an_undeclared_source(source)?;
        let origin = Self::typed_origin(StoreKindId::Quote, venue)?;
        let written = self.append_series::<QuoteCodec>(
            &self.series_dir(StoreKindId::Quote, venue, symbol, None, Some(source)),
            commit_key,
            ticks,
            WriteProfile::Hot,
        );
        let prices = WrittenPrices::Quotes(ticks);
        self.shown(written, &PriceWrite { venue: origin, source: Some(source), symbol, prices })
    }

    /// Bars for `(venue, symbol, interval)` into ONE `source=` lane
    /// (`kind=bar/venue=…/source=…/symbol=…/interval=…`), never the sourceless series.
    ///
    /// For bars that are not the venue's own. `kind=bar` under a venue holds its candles, and a read
    /// of one bar series answers one bar per time, the NEWEST write's (`newest_per_key`), so a second
    /// version written into the candles' leaf would replace the candle wherever it landed later. It
    /// needs a leaf of its own: today, bars built from Binance's aggregated trades
    /// (`crates/vike-backfill/src/venues/binance_archive.rs`'s module doc says why they differ).
    ///
    /// ⚠ **Only a read that names the lane reads these rows.** `load_bars` and its siblings build their
    /// path with no source, so a chart and a backtest asking for the series keep the candles;
    /// `load_bars_sourced_capped` is the explicit read.
    pub fn append_bars_sourced(
        &self,
        venue: &str,
        source: &str,
        symbol: &str,
        interval: &str,
        bars: &[Bar],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Self::refuse_a_hostile_symbol(symbol)?;
        Self::refuse_an_undeclared_source(source)?;
        let origin = Self::typed_origin(StoreKindId::Bar, venue)?;
        let bar = Self::typed_interval(interval)?;
        let written = self.append_series::<BarCodec>(
            &self.series_dir(StoreKindId::Bar, venue, symbol, Some(interval), Some(source)),
            commit_key,
            bars,
            WriteProfile::Hot,
        );
        let prices = WrittenPrices::Bars { interval: bar, bars };
        self.shown(written, &PriceWrite { venue: origin, source: Some(source), symbol, prices })
    }

    /// `resample_trades_to_bars` into ONE `source=` lane: the sourceless trades of `range`, read
    /// ts-ascending and folded by the same `consolidate_trades`, written by [`Self::append_bars_sourced`].
    pub fn resample_trades_to_bars_sourced(
        &self,
        venue: &str,
        source: &str,
        symbol: &str,
        interval: &str,
        range: TimestampRange,
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        let step = interval_ms(Self::typed_interval(interval)?)?;
        let trades =
            self.scan_trades(Self::typed_origin(StoreKindId::Trade, venue)?, symbol, range)?;
        let bars = consolidate_trades(&trades, step);
        self.append_bars_sourced(venue, source, symbol, interval, &bars, commit_key)
    }

    /// Trades for many symbols → one grouped series, one commit.
    pub fn append_trades_grouped(
        &self,
        venue: &str,
        group: &str,
        ticks: &[TickTrade],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.append_grouped::<TradeCodec>(
            StoreKindId::Trade,
            venue,
            group,
            ticks,
            commit_key,
            |r| &r.symbol,
        )
    }

    /// Book updates for many symbols → one grouped series, one commit.
    ///
    /// **The one that matters by volume.** A Polymarket token's market is ~352,935 book rows against
    /// ~17,364 quotes and ~1,087 trades, so grouping quotes and trades alone would leave ~95% of the
    /// data still committing per symbol.
    ///
    /// Explodes to per-level rows exactly like the per-symbol path — each row now carries its own
    /// symbol, so the regroup on read reconstructs every event under the right one.
    pub fn append_book_updates_grouped(
        &self,
        venue: &str,
        group: &str,
        updates: &[L2BookUpdate],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        if let Some(bad) = updates.iter().position(|u| u.symbol.is_empty()) {
            return Err(HistoryStoreError::Query(format!(
                "append_book_updates_grouped({venue}/{group}): update {bad} has an empty symbol — a \
                 grouped series tells rows apart by their symbol column, so an empty one is \
                 unattributable and would be invisible to every scan"
            )));
        }
        let rows = book_rows(updates);
        self.append_grouped::<BookCodec>(StoreKindId::Book, venue, group, &rows, commit_key, |r| {
            &r.symbol
        })
    }

    /// The generic behind [`Self::append_quotes_grouped`] / [`Self::append_trades_grouped`].
    /// Private because `SeriesCodec` is an internal seam — callers get the concrete verbs above.
    fn append_grouped<C: SeriesCodec>(
        &self,
        kind: StoreKindId,
        venue: &str,
        group: &str,
        rows: &[C::Row],
        commit_key: Option<&str>,
        symbol_of: impl Fn(&C::Row) -> &str,
    ) -> Result<usize, HistoryStoreError>
    where
        C::Row: Clone,
    {
        // ⚠ The GROUP is a directory component, exactly as `symbol` is on the per-symbol verbs, and
        // it was left uncovered when those gained this refusal — declared in that change rather
        // than forgotten, because this verb takes a `group` and the helper's message says "symbol".
        //
        // ⚠ **This is the LAST line, not the first.** A refusal here does not fail loudly in the
        // live recorder: `crates/vike-store/src/live_rec.rs`'s `flush_buffer_with` retries once,
        // increments `discarded`, logs one `warn!` and carries on — so a hostile group would be a
        // permanent per-flush silent-loss loop behind a healthy-looking daemon. The place that
        // actually protects the recorder is the group NAME being rendered path-safe at the source
        // (`vike_recorder::resolve::group_name_for`). This catches any caller that passes a group
        // name of its own rather than one that resolver rendered.
        Self::refuse_a_hostile_group(group)?;
        if let Some(bad) = rows.iter().position(|r| symbol_of(r).is_empty()) {
            return Err(HistoryStoreError::Query(format!(
                "append_grouped({kind}/{venue}/{group}): row {bad} has an empty symbol — a grouped \
                 series tells rows apart by their symbol column, so an empty one is unattributable \
                 and would be invisible to every scan"
            )));
        }
        // SORT SYMBOL-MAJOR. This is the single most load-bearing line in the grouped write path,
        // and it is not tidiness: a one-symbol read prunes row groups by the `symbol_col`
        // statistics, and in a ts-ordered part with symbols interleaved EVERY row group spans every
        // symbol — each min/max covers everything and nothing prunes. Measured without it: 562
        // per-symbol scans took 20,945 ms against a grouped series vs 2,731 ms per-symbol (7.7x
        // slower), which ate almost all of the 140x write win and left a NET of 1.15x.
        //
        // `(symbol, ts)` rather than `(ts, …)` costs nothing downstream: the manifest's ts_min/max
        // come from the ts VALUES, not from row order, and every scan re-sorts its own output by
        // `C::sort_key` before returning. The archive files are `token_id`-sorted for the same
        // reason — it is what gets a 1-of-562 read down to 8.3% of compressed bytes.
        let mut ordered: Vec<usize> = (0..rows.len()).collect();
        ordered.sort_by(|&a, &b| {
            symbol_of(&rows[a])
                .cmp(symbol_of(&rows[b]))
                .then_with(|| C::sort_key(&rows[a]).cmp(&C::sort_key(&rows[b])))
        });
        let sorted: Vec<C::Row> = ordered.into_iter().map(|i| rows[i].clone()).collect();
        self.append_series::<C>(
            &self.group_dir(kind, venue, group, None),
            commit_key,
            &sorted,
            WriteProfile::Grouped,
        )
    }

    /// Append `rows` to `series_dir`, `C`-encoded. The `ts` vector `commit_rows` needs for
    /// date-splitting comes from `C::sort_key(row).0` — the same `ts` every codec's original
    /// `append_*` body computed by hand (`rows.iter().map(|r| r.ts).collect()` / `.0` for properties).
    pub(super) fn append_series<C: SeriesCodec>(
        &self,
        series_dir: &Path,
        commit_key: Option<&str>,
        rows: &[C::Row],
        profile: WriteProfile,
    ) -> Result<usize, HistoryStoreError> {
        let ts: Vec<i64> = rows.iter().map(|r| C::sort_key(r).0).collect();
        self.commit_rows(
            series_dir,
            commit_key,
            &ts,
            C::schema(),
            |idxs| C::columns(rows, idxs),
            profile,
        )
    }

    /// [`Self::append_series`], with a `supersede_key` — see [`Self::commit_rows_inner`].
    fn append_series_superseding<C: SeriesCodec>(
        &self,
        series_dir: &Path,
        commit_key: Option<&str>,
        supersede_key: Option<&str>,
        rows: &[C::Row],
        profile: WriteProfile,
    ) -> Result<usize, HistoryStoreError> {
        let ts: Vec<i64> = rows.iter().map(|r| C::sort_key(r).0).collect();
        self.commit_rows_inner(
            series_dir,
            commit_key,
            supersede_key,
            &ts,
            C::schema(),
            |idxs| C::columns(rows, idxs),
            profile,
        )
    }

    /// Seal `ticks` under `commit_key` — exactly like [`Self::append_quotes`] — and, in the SAME
    /// locked manifest publish, remove `supersede_key`'s prior commit from the store.
    /// Byte-identical to `append_quotes(venue, symbol, ticks, commit_key)` when `supersede_key` is
    /// `None`.
    ///
    /// **What "remove a prior commit" means.** It removes EVERY file whose commit-key set is
    /// EXACTLY `[supersede_key]` — not just one: a commit whose rows straddle a UTC-day boundary
    /// seals one part per date, all stamped with the same key, and this removes all of them in the
    /// one publish.
    ///
    /// **Refuses rather than guesses.** If `supersede_key` is found folded into some OTHER part's
    /// key set — e.g. background compaction merged the provisional part into a multi-key part
    /// alongside an unrelated commit — this returns `Err` and writes NOTHING: no rows are sealed,
    /// no key is spent, and no removal happens. Partially removing would mean either dropping rows
    /// the other key still owns, or leaving the provisional rows in place and risking a
    /// double-counted read; this call does neither.
    ///
    /// **The new part is stamped with both keys — whether or not anything was superseded.** Every
    /// part this call seals carries `supersede_key` IN ADDITION TO `commit_key`, so
    /// `has_commit(supersede_key)` is `true` afterward: the key is spent forever, never freed for
    /// reuse, and a commit under it that arrives LATER writes nothing. That is the PRE-SPEND: a
    /// canonical commit spends its provisional twin even when the twin was never written, so a
    /// provisional write that loses a race to it — or the twin's own WAL record, replayed after it
    /// — cannot seal early rows beside the settled ones. A settled window with no provisional entry
    /// therefore stores the same ROWS as before provisional commits, and one more key. The stamp is
    /// also what lets `rebuild_manifest`'s orphan-recognition rule see a crash-orphaned copy of a
    /// superseded file as contained in the new part, rather than as an unexplained stranger (see
    /// `crates/vike-store/src/datafusion_hist/manifest.rs`'s `rebuild_manifest` doc). Only a sealed
    /// part carries it: an empty batch stamps nothing.
    ///
    /// **Idempotency is unchanged.** An already-spent `commit_key` returns `Ok(0)` before the
    /// supersede is even attempted — a repeat of an already-applied commit does not re-run the
    /// removal.
    ///
    /// **An empty batch still performs the supersede.** An empty `ticks` skips the SEAL step
    /// (nothing to write), but the supersede check and removal still run — a settled fetch that
    /// genuinely found nothing new must still be able to clean up a stale provisional entry from an
    /// earlier fetch of the same window, or that entry would be stranded forever. It spends neither
    /// key, so the next settled pass retries the window.
    ///
    /// **`commit_key` must be `Some` whenever `supersede_key` is.** A keyless superseding call is
    /// REFUSED before anything is locked or read — `commit_rows_inner`'s doc says what its seal
    /// would otherwise do. The refusal is a plain `HistoryStoreError::Query`, and deliberately NOT the
    /// supersede refusal `HistoryStoreError::is_supersede_refusal` recognizes: that one is a property of a
    /// key a caller may step over; this one is the caller's mistake.
    ///
    /// ⚠ **Constraint: every writer on a series that uses this must be KEYED.** A keyless append
    /// (`commit_key: None`) seals a part with an EMPTY commit-key set. Compaction's key union
    /// (`compact_dir_inner`) takes the union of its inputs' commit-key sets, so merging a keyless
    /// part together with a `[supersede_key]`-only part produces a merged part whose commit-key set
    /// is STILL exactly `[supersede_key]` — indistinguishable, to the exact-match check above, from
    /// a pure provisional part. A later supersede would then delete that merged part WHOLESALE,
    /// silently destroying the keyless writer's rows along with the provisional ones. This
    /// primitive does not detect that case; it is a real constraint on any series that mixes a
    /// superseding writer with a keyless one, not merely a theoretical one.
    pub fn append_quotes_superseding(
        &self,
        venue: &str,
        symbol: &str,
        ticks: &[TickQuote],
        commit_key: Option<&str>,
        supersede_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Self::refuse_a_hostile_symbol(symbol)?;
        let origin = Self::typed_origin(StoreKindId::Quote, venue)?;
        let written = self.append_series_superseding::<QuoteCodec>(
            &self.ticks_dir(StoreKindId::Quote, venue, symbol),
            commit_key,
            supersede_key,
            ticks,
            WriteProfile::Hot,
        );
        let prices = WrittenPrices::Quotes(ticks);
        self.shown(written, &PriceWrite { venue: origin, source: None, symbol, prices })
    }

    /// [`Self::append_bars`], with a `supersede_key` — see [`Self::append_quotes_superseding`] for
    /// the full contract (removal semantics, the refusal case, idempotency, and the keyed-writers
    /// constraint), all of which apply here unchanged.
    pub fn append_bars_superseding(
        &self,
        venue: &str,
        symbol: &str,
        interval: &str,
        bars: &[Bar],
        commit_key: Option<&str>,
        supersede_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Self::refuse_a_hostile_symbol(symbol)?;
        let origin = Self::typed_origin(StoreKindId::Bar, venue)?;
        let bar = Self::typed_interval(interval)?;
        let written = self.append_series_superseding::<BarCodec>(
            &self.bars_dir(venue, symbol, interval),
            commit_key,
            supersede_key,
            bars,
            WriteProfile::Hot,
        );
        let prices = WrittenPrices::Bars { interval: bar, bars };
        self.shown(written, &PriceWrite { venue: origin, source: None, symbol, prices })
    }

    /// [`Self::resample_quotes_to_bars`], with a `supersede_key` — see
    /// [`Self::append_quotes_superseding`] for the full contract (removal semantics, the refusal
    /// case, idempotency, and the keyed-writers constraint), all of which apply here unchanged — and each
    /// bar cut by `market`'s trading day (`vike_marketdata::consolidate_quotes_in`, decision 0329: an FX
    /// pair's `1d` and `4h` from 17:00 New York; a market whose days start at 00:00 UTC folds as
    /// `consolidate_quotes` does, bit for bit). The caller's `range` holds that market's whole bars.
    pub fn resample_quotes_to_bars_superseding(
        &self,
        venue: &str,
        symbol: &str,
        interval: &str,
        range: TimestampRange,
        commit_key: Option<&str>,
        supersede_key: Option<&str>,
        market: &dyn MarketDay,
    ) -> Result<usize, HistoryStoreError> {
        let step = interval_ms(Self::typed_interval(interval)?)?;
        let quotes =
            self.scan_quotes(Self::typed_origin(StoreKindId::Quote, venue)?, symbol, range)?;
        let bars = consolidate_quotes_in(&quotes, step, market);
        self.append_bars_superseding(venue, symbol, interval, &bars, commit_key, supersede_key)
    }

    /// Spend `keys` in `id`'s commit log WITHOUT writing a row or a part — the key-only marker a
    /// day-chunked ingest records for a day it was told holds nothing
    /// (`docs/superpowers/specs/2026-10-02-oanda-empty-days-design.md` §3). Returns how many keys
    /// were newly spent.
    ///
    /// # What it writes
    ///
    /// Under [`SeriesLock`] it re-reads the manifest, drops every key that is already spent (on a
    /// part or as an orphan) and every repeat within `keys`, and publishes the rest as ONE delta
    /// frame carrying them as `keys_add` — the manifest v3 hatch `docs/decisions/0060-…` reserved
    /// for its Q2 and that nothing wrote until this. Replay folds such a frame into
    /// `Manifest::orphan_commits`, and a fold serializes that list into the base, so a key spent
    /// here answers [`Self::series_has_commit`] across a fold and a reopen exactly like a key that
    /// rides on a part. With nothing left to spend it publishes NOTHING: no frame, no version bump.
    ///
    /// # What it deliberately does not do
    ///
    /// - **No WAL record.** The publish is the durability boundary and there is no row to replay: a
    ///   crash before it loses only the keys, and a lost marker costs one request on the next run.
    /// - **No part, so nothing that reads parts sees it**: coverage, gaps, reads, compaction and
    ///   retention are unchanged. A rebuild ([`Self::rebuild_series_manifest`]) derives keys from
    ///   part footers and so DROPS every key spent here; [`Self::plan_series_manifest_rebuild`]
    ///   counts the empty markers among them as a note rather than a loss.
    /// - **Not a [`HistoryStore`] verb.** It writes no row of any kind, and both its callers, vike-backfill's
    ///   chunked kline ingest (`mark_pending`) and its Dukascopy tick backfill (`mark_empty_days`), already
    ///   hold a `&HistoryStoreDataFusion`.
    ///
    /// ⚠ **A key spent here is as permanent as any other spent key** — nothing in this workspace
    /// retires a single key, and `vike-trader data history rm` of the whole series is the only remedy. The
    /// CALLER owns the proof that the key is true; for an empty marker that proof is ORDER (a later
    /// window of the same request held data), never a time margin. This method checks nothing about
    /// the keys' meaning.
    pub fn spend_keys_without_rows(
        &self,
        id: &SeriesId,
        keys: &[&str],
    ) -> Result<usize, HistoryStoreError> {
        match &id.group {
            Some(g) => Self::refuse_a_hostile_group(g)?,
            None => Self::refuse_a_hostile_symbol(&id.symbol)?,
        }
        if keys.is_empty() {
            return Ok(0);
        }
        let dir = self.series_dir_of(id);
        let guard = SeriesLock::acquire(&dir)?;
        let mut m = self.manifest_to_write(&guard, &dir)?;
        let mut fresh: Vec<String> = Vec::new();
        for k in keys {
            if !m.has_commit(k) && !fresh.iter().any(|f| f == k) {
                fresh.push((*k).to_string());
            }
        }
        if fresh.is_empty() {
            self.keep_manifest(&guard, &dir, m);
            return Ok(0);
        }
        // `publish` wants the change ALREADY applied to `m` (a base-pending series writes `m`
        // whole), and the frame describing it — the same contract `seal_into_manifest` keeps.
        m.add_orphans(fresh.clone());
        m.version += 1;
        let frame =
            DeltaFrame { version: m.version, keys_add: fresh.clone(), ..Default::default() };
        publish(&dir, &mut m, frame, Durability::Fsync, self.fold_bytes())?;
        self.keep_manifest(&guard, &dir, m);
        Ok(fresh.len())
    }

    /// Replace ONE UTC day of a bar series: every part `(venue, symbol, interval)` holds under
    /// `date=` `date` (`YYYY-MM-DD`) is removed and `bars` are sealed in its place under
    /// `commit_key`, in ONE locked manifest publish. The archive import's replacement of a day the
    /// live path left with holes (decision 0268, point 4). Returns the bars written: `0` when
    /// `commit_key` is already spent, in which case nothing is removed either.
    ///
    /// - **That date and nothing else.** A part lives under one `date=` (`seal_into_manifest`
    ///   splits by UTC day and compaction merges within a date), so the date's parts are exactly the
    ///   day's rows, whichever keys wrote them. A bar of another date, or no bar at all, is refused
    ///   before anything is locked.
    /// - **Every removed key stays spent.** The new part carries `commit_key` AND every key the
    ///   removed parts carried, so a repeat of the writer that stored the old rows is still a no-op,
    ///   and a crash-orphaned copy of a removed part is a SUBSET of the new part's keys, which
    ///   `rebuild_manifest`'s containment rule drops rather than resurrects.
    /// - **No WAL record.** A crash before the publish leaves the old day whole and `commit_key`
    ///   unspent, so the caller's source file redoes the replacement on the next run; the part it
    ///   sealed is listed nowhere and the next seal of that date reuses its name
    ///   (`next_part_name`).
    /// - Manifest first, unlink after, as a supersede.
    pub fn replace_bars_day(
        &self,
        venue: &str,
        symbol: &str,
        interval: &str,
        date: UtcDay,
        bars: &[Bar],
        commit_key: &str,
    ) -> Result<usize, HistoryStoreError> {
        Self::refuse_a_hostile_symbol(symbol)?;
        let what = format!("replace_bars_day {venue} {symbol} {interval} {date}");
        self.replace_series_day::<BarCodec>(
            &self.bars_dir(venue, symbol, interval),
            &what,
            date,
            bars,
            commit_key,
        )
    }

    /// [`Self::replace_bars_day`] for the sourceless QUOTE series of `(venue, symbol)`: every part it
    /// holds under `date=` `date` removed and `ticks` sealed in its place under `commit_key`, in ONE
    /// locked manifest publish, every removed key still spent. The archive import's replacement of a
    /// tick day another lane holds only part of (decision 0268, point 4). The same rules, the same
    /// refusals.
    pub fn replace_quotes_day(
        &self,
        venue: &str,
        symbol: &str,
        date: UtcDay,
        ticks: &[TickQuote],
        commit_key: &str,
    ) -> Result<usize, HistoryStoreError> {
        Self::refuse_a_hostile_symbol(symbol)?;
        let what = format!("replace_quotes_day {venue} {symbol} {date}");
        self.replace_series_day::<QuoteCodec>(
            &self.ticks_dir(StoreKindId::Quote, venue, symbol),
            &what,
            date,
            ticks,
            commit_key,
        )
    }

    /// The body of [`Self::replace_bars_day`] and [`Self::replace_quotes_day`], over the series at
    /// `dir`; `what` opens a refusal.
    fn replace_series_day<C: SeriesCodec>(
        &self,
        dir: &Path,
        what: &str,
        date: UtcDay,
        rows: &[C::Row],
        commit_key: &str,
    ) -> Result<usize, HistoryStoreError> {
        if rows.is_empty() {
            return Err(HistoryStoreError::Query(format!(
                "{what}: no row to replace the day with. Nothing was locked, read or written"
            )));
        }
        let ts: Vec<i64> = rows.iter().map(|r| C::sort_key(r).0).collect();
        if let Some(stray) = ts.iter().find(|t| UtcDay::from_ms(**t) != date) {
            return Err(HistoryStoreError::Query(format!(
                "{what}: a row at {stray} is not on that date. Nothing was locked, read or written"
            )));
        }
        self.refuse_a_market_of_no_provider(dir)?;
        let guard = SeriesLock::acquire(dir)?;
        let mut m = self.manifest_to_write(&guard, dir)?;
        if m.has_commit(commit_key) {
            self.keep_manifest(&guard, dir, m);
            return Ok(0);
        }
        let removed: Vec<(String, UtcDay)> =
            m.files().iter().filter(|f| f.date == date).map(|f| (f.name.clone(), f.date)).collect();
        let retired: BTreeSet<String> = m
            .files()
            .iter()
            .filter(|f| f.date == date)
            .flat_map(|f| f.commit_keys.iter().cloned())
            .collect();
        let extra: Vec<&str> = retired.iter().map(String::as_str).collect();
        let (written, mut frame) = seal_into_manifest(
            dir,
            &mut m,
            Some(commit_key),
            &extra,
            &ts,
            &C::schema(),
            |idxs| C::columns(rows, idxs),
            WriteOpts { profile: WriteProfile::Hot, durability: Durability::Fsync },
        )?;
        // By `(name, date)` identity: the parts just sealed share the date, never a name.
        m.remove_files(|f| removed.iter().any(|(n, d)| f.name == *n && f.date == *d));
        let to_unlink = removed.iter().map(|(n, d)| part_dir(dir, *d).join(n)).collect();
        frame.files_rm = removed;
        publish(dir, &mut m, frame, Durability::Fsync, self.fold_bytes())?;
        self.keep_manifest(&guard, dir, m);
        unlink_superseded(to_unlink);
        Ok(written)
    }

    /// Ingest an EXTERNAL Parquet file (a venue export or the Python bar-cache) as bars for
    /// `(venue, symbol, interval)`. Reads `[ts, open, high, low, close, volume]`,
    /// then appends via [`HistoryStore::append_bars`] — so it date-partitions and is idempotent by
    /// `commit_key` like any other append. `ts` is expected as Int64 epoch-ms. This keeps DataFusion
    /// contained in vike-store: consumers hand it a path, not a parquet reader.
    pub fn append_bars_from_parquet(
        &self,
        path: &Path,
        venue: &str,
        symbol: &str,
        interval: &str,
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        let (origin, bar) =
            (Self::typed_origin(StoreKindId::Bar, venue)?, Self::typed_interval(interval)?);
        let url = file_url(path);
        let batches = self.rt.block_on(async move {
            let ctx = SessionContext::new();
            let df = ctx
                .read_parquet(vec![url], ParquetReadOptions::default())
                .await
                .map_err(q)?
                .select_columns(&["ts", "open", "high", "low", "close", "volume"])
                .map_err(q)?
                .sort_by(vec![col("ts")])
                .map_err(q)?;
            df.collect().await.map_err(q)
        })?;
        let mut bars = Vec::new();
        for b in &batches {
            let (ts, open, high, low, close, volume) = (
                i64_col(b, "ts")?,
                f64_col(b, "open")?,
                f64_col(b, "high")?,
                f64_col(b, "low")?,
                f64_col(b, "close")?,
                f64_col(b, "volume")?,
            );
            for i in 0..b.num_rows() {
                bars.push(Bar {
                    timestamp: ts.value(i),
                    open: open.value(i),
                    high: high.value(i),
                    low: low.value(i),
                    close: close.value(i),
                    volume: volume.value(i),
                    symbol: None,
                });
            }
        }
        self.append_bars(origin, symbol, bar, &bars, commit_key)
    }
}
