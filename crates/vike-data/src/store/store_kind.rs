//! The `HistoryStore` LAYOUT authority: one row per stored `kind=`, and a gate that iterates it.
//!
//! # The problem this exists for
//!
//! The on-disk layout is a contract between MANY producers — the live recorder (`vike-store`'s
//! `live_rec`) and `crate::rec::properties_rec`/`crate::rec::chain_rec`, vike-backfill's venue / pmxt /
//! databento+tardis / eod / events-api / vike-archive collectors, `vike_datahub::execution_stream`, and
//! a bridge or two writing a derived series (`crates/bridges/deribit/src/feed/dvol.rs`) — and THREE
//! consumer families (vike-backtest's tick replay, vike-datahub's served reads, and the
//! Data-Manager / Studio inventory views). ⚠ That producer list is ILLUSTRATIVE, not a census:
//! a producer is anything holding a `HistoryStore`, so no list here can be complete, and the
//! per-row [`StoreKind::commit_keys`] carries the same disclaimer for the same reason. Until this
//! file existed, **no site named that contract** — each end learned it by reading another end, and
//! every one of the following is a producer and a consumer disagreeing about the shape:
//!
//! * [`crate::store::coverage::TICK_KINDS`] was missing `depth`, so an entire kind was invisible to the
//!   cross-kind coverage view while its rows sat on disk.
//! * Five Data-Manager verbs built their path from `SeriesId::symbol`, which is EMPTY for a
//!   grouped series, so each silently operated on a series that does not exist — delete was a
//!   no-op that returned `Ok(())` (see `HistoryStoreDataFusion`'s `series_dir_of`,
//!   whose doc carries the full list).
//! * binance `kind=depth` rows shipped as placeholders, because the venue lane that fills them was
//!   pointed at a dead URL and nothing compared what was written against what the kind promises.
//! * A part-name collision inside one `date=` partition overwrote live parts and lost rows
//!   (`crates/vike-store/src/datafusion_hist/manifest.rs`'s `next_part_name` is the repair).
//!
//! # What a row declares, and what it does NOT
//!
//! One [`StoreKind`] row per `kind=` names what a producer and a consumer must agree on: the
//! domain row type, the Arrow COLUMNS today's writer emits (with the macro flavor that decides
//! nullability and old-part tolerance), the Parquet schema-metadata key when the kind carries one,
//! how the series is PARTITIONED, whether it has a GROUPED form, what `venue`/`symbol` actually
//! MEAN for it, and the commit-key shapes its known producers use.
//!
//! ⚠ **It does NOT declare a RATE, and that is a measured refusal rather than an omission.** How
//! often a series is supposed to produce a row is a property of the (kind, VENUE) pair — `trade`
//! spans binance BTCUSDT.P at 20-63 items/s and one polymarket token at ~0.25/s, a 250x spread
//! under one row — and for a SAMPLED lane it is a property of the instrument's liquidity on top of
//! that. A column here would be wrong by two orders of magnitude for one of its own cells. The
//! cadence declaration is `crates/vike-data/src/store/series_cadence.rs`'s `SERIES_CADENCE`, keyed on
//! (kind, venue) with a default row per kind, and its module doc carries the measurements.
//!
//! Parts are `date=`-partitioned identically for EVERY kind — `<series leaf>/date=YYYY-MM-DD/` — so
//! that fact is stated here once and is deliberately not repeated per row. What the partition
//! guarantees is that **a part never spans a UTC day**:
//! `crates/vike-store/src/datafusion_hist/manifest.rs`'s `seal_into_manifest` groups a batch's rows
//! by day and seals one part per group.
//!
//! ⚠ It does NOT mean one part per day. **A `date=` partition holds MANY parts** — a writer seals
//! one per commit, so the live recorder, which commits per buffer flush, produces one every few
//! seconds, and compaction merges them into `part-c…` outputs alongside. Measured read-only on
//! the CI box's live tape: `kind=book/venue=polymarket/group=btc-updown-5m/date=2026-08-08` held 103
//! parquet files, `date=2026-08-07` 130. `crates/vike-store/src/datafusion_hist/manifest.rs`'s
//! `next_part_name` is the authority — a per-DATE index, one above the highest still live, which is
//! a counter precisely because there are many.
//! `crates/vike-ops/tests/venues/store_kind_gate/shape.rs`'s `a_date_partition_holds_many_parts`
//! pins both halves against the code, because a consumer who builds a reader for one-file-per-day
//! mishandles the real 130-file case.
//!
//! ⚠ This is **not** schema VERSIONING, which `docs/decisions/0010-schema-versioning-deferred.md`
//! defers and which must stay deferred. A row records the schema metadata key a kind already
//! writes; it introduces no version negotiation, no migration and no new on-disk byte.
//!
//! # DECLARE TODAY'S REALITY — contradictions are PINNED, never quietly fixed
//!
//! This is step 1 of the repo's two-step playbook for a per-thing capability table (`crates/vike-venues/CLAUDE.md`'s
//! "Per-venue capability maps (the playbook)" section states it;
//! `crates/vike-model/src/venues/mod.rs` is the exemplar). Step 1 merges BYTE-IDENTICAL in behaviour
//! and writes down what the code does today, including where two sites disagree — each such
//! disagreement is named in a row's [`StoreKind::notes`] with both sides cited, and
//! `crates/vike-ops/tests/venues/store_kind_gate.rs` asserts the disagreement still exists, so whoever
//! resolves it is told to update this table. Step 2 changes behaviour, one row at a time, in its
//! own PR.
//!
//! Three cross-cutting facts a reader trips over once, so they live here rather than in a row:
//!
//! * **`SeriesId::symbol` is EMPTY for a grouped series** and `SeriesId::group` carries the name
//!   instead; `SeriesId::label` is the one accessor that answers for both.
//! * **Both `depth` defaults on the seam REFUSE**: `crate::HistoryStore`'s `append_depth` and
//!   `scan_depth` each return an `Err` in a store that does not implement the verb. The read half
//!   used to default to EMPTY, on the argument that telling a reader "no depth here" is the truth;
//!   it is not, when the store never looked — a store with no depth LANE and a store with no depth
//!   ROWS then read identically to every caller, and the fabricated one is the confident-sounding
//!   answer. Every other kind's default is stated on the trait method itself.
//! * **A kind's columns are what TODAY's writer emits.** The `_add` flavors read through an
//!   absent-tolerant column reader, so a part sealed before that column existed still decodes; a
//!   consumer must never assume an `_add` column is present in an old part.

// The kind type, its `TICK_LANES` and its refusal are `vike_model::StoreKindId`'s (B1.27); this file
// keys the layout by it.
use vike_model::StoreKindId;

// A producer lane named for its import format spells that format's id, never a copy of it.
use crate::archive_day::{
    BINANCE_KLINES_FORMAT, BINANCE_OPTION_SUMMARY_FORMAT, BINANCE_TRADES_FORMAT,
    BINANCE_VOLATILITY_INDEX_FORMAT, CSV_BARS_FORMAT, SEC_COMPANY_FACTS_FORMAT, SEC_FILINGS_FORMAT,
    SEC_FORM_13F_FORMAT,
};

impl StoreKind {
    /// `kind`'s [`STORE_KINDS`] row. Total:
    /// `crates/vike-data/src/store/store_kind_tests.rs`'s `every_variant_has_exactly_one_row` holds
    /// that every variant has one.
    pub fn of(kind: StoreKindId) -> &'static StoreKind {
        STORE_KINDS
            .iter()
            .find(|k| k.kind == kind)
            .unwrap_or_else(|| panic!("STORE_KINDS has no `{kind}` row"))
    }
}

/// How a kind's series leaf is partitioned, BELOW the shared `kind=…/venue=…` prefix and ABOVE the
/// shared `date=…` part directory.
///
/// Only [`StoreKindPartition::SymbolInterval`] exists besides the plain symbol form, and only `bar` uses it:
/// bars sub-partition by their step so a `1m` and a `1d` series of one instrument never interleave.
///
/// ⚠ **This enum describes the PER-SYMBOL layout only.** A kind with [`StoreKind::grouped`] set has
/// a second leaf spelling that no variant here names: `kind=…/venue=…/group=…`, written by
/// `HistoryStoreDataFusion`'s `group_dir`, where one part holds many symbols told
/// apart by the row-level `symbol_col` column. The two are siblings under one `kind=/venue=` parent
/// and a store can hold both at once, so a reader that builds or parses a path must branch on
/// `group` FIRST — `series_dir_of` is the one function that does it correctly, and the five verbs
/// that did not are incident #1015 in this module's doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreKindPartition {
    /// `kind=…/venue=…/symbol=…` — every tick and journal kind. On a `grouped` kind this is the
    /// PER-SYMBOL form; that series' grouped twin is `kind=…/venue=…/group=…` instead (see the
    /// enum's own doc — no variant covers it, deliberately, because grouping is a property of the
    /// series and not of the kind).
    Symbol,
    /// `kind=…/venue=…/symbol=…/interval=…` — bars only.
    SymbolInterval,
}

/// One Arrow column of a kind's part schema: the column NAME and the `series_codec!` FLAVOR that
/// picks its Arrow type, its nullability and how a decoder reads it.
///
/// The flavor vocabulary is `crates/vike-store/src/datafusion_hist/codec.rs`'s `series_codec` macro,
/// whose own doc table is the authority. The two distinctions that bite a consumer: a `_null`
/// column is always PRESENT and may hold SQL NULL, while an `_add` column may be ABSENT ENTIRELY
/// from a part sealed before it was added.
pub type StoreKindColumn = (&'static str, &'static str);

/// One producer's commit-key shape for a kind: the file that BUILDS it and the format template
/// VERBATIM as that file spells it.
///
/// Idempotency in this store is batch-level and keyed on this string — never per-row value dedup —
/// so two producers colliding on one template silently no-op each other's appends, and a producer
/// that changes its template re-admits history it already wrote. Both are invisible without the
/// shapes written down side by side.
///
/// ⚠ `producer` is where the key is BUILT, which is not always where the append is CALLED — the
/// vikedata cohort-panel key is built in `crates/vike-backfill/src/vikedata/panel.rs` and spent in
/// `crates/vike-backfill/src/vikedata_backfill_cli.rs`. Keying the row on the builder is what makes
/// the template checkable verbatim; the write verb is gated separately, against the `HistoryStore`
/// trait itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreKindCommitKey {
    /// Repo-relative path of the file whose `format!` builds the key.
    pub producer: &'static str,
    /// The template verbatim, as it appears inside that file's `format!`.
    pub template: &'static str,
    /// The producer LANE this key's rows came down — NOT the vendor and NOT the venue.
    ///
    /// It is the vocabulary of the `source=` path segment
    /// (`docs/superpowers/specs/2026-09-07-store-source-dimension-design.md` §4.1), whose whole
    /// purpose is that an archive copy and this box's own recorded tape of ONE series can coexist
    /// instead of sharing a leaf, a `_manifest.json`, a commit log and a lock. ⚠ **Four lanes exist on
    /// disk: [`RECORDER_LANE`] and [`QUOTE_HOLES_LANE`]** (`vike-store`'s `append_quotes_sourced`, decision
    /// 0193; the recorder's closed live bars through its `append_bars_sourced`) **and [`AGGTRADES_LANE`]'s
    /// and [`TARDIS_LANE`]'s bars** (its `append_bars_sourced`; those
    /// lanes' trades land in the sourceless series). Scoping the other producers is stage 8, which is not accepted, so for them
    /// this field is read by the classifier and by nothing that touches disk.
    ///
    /// ⚠ **DECLARED, not derived from [`StoreKindCommitKey::template`]'s prefix, and that is measured
    /// rather than preferred.** Three declared templates have NO prefix at all
    /// ([`PREFIXLESS_TEMPLATES`]), so derivation would hand all three the same empty answer — and
    /// `key_matches_prefix` is `starts_with`, so an empty source id would claim every key in the
    /// store. The declaration's own drift protection is that it sits on the row
    /// `crates/vike-ops/tests/venues/store_kind_gate/shape.rs`'s
    /// `every_declared_commit_key_template_exists_in_its_producer` already holds VERBATIM against
    /// the file that builds it, beside the reverse gate that forces every verb-calling file into
    /// this table at all.
    ///
    /// ⚠ **A source id may equal a venue slug — `dukascopy` does.** It is both a
    /// `vike_model::VENUES` row and names a real data LANE; the pairing is declared in
    /// `crates/vike-ops/tests/venues/store_kind_gate/source_vocabulary.rs`'s `SOURCE_IDS_THAT_ARE_VENUE_SLUGS`, gated both
    /// directions so a second cannot appear unnoticed. It is not an ambiguity on disk — `venue=` and
    /// `source=` are adjacent, labelled segments — but it IS the confusion
    /// `docs/decisions/0030-data-vike-io-is-a-vendor-not-a-venue.md` names, wearing a second hat.
    /// (`ibkr` was the other one until docs/decisions/0094 deleted its collector, measured unused.)
    pub source: &'static str,
    /// Repo-relative path of the file that SPENDS this key on the kind's `write_verb`, when that is
    /// a DIFFERENT file from the one that builds it. `None` — the ordinary case — means the builder
    /// spends it too.
    ///
    /// ⚠ This field exists because the two roles are genuinely different. Two rows are split cases: the
    /// vikedata cohort panel (the key is built in `crates/vike-backfill/src/vikedata/panel.rs` and spent
    /// in `vikedata_backfill.rs`) and the Dukascopy archive day key (built in `venues/dukascopy.rs`,
    /// spent by `DukascopyLane` in `venues/dukascopy/archive.rs`). (IBKR was another split case until
    /// docs/decisions/0094 deleted `ibkr_backfill`, measured unused.) Keying the
    /// row on the BUILDER is what makes [`StoreKindCommitKey::template`] checkable verbatim; naming the
    /// spender here is what lets
    /// `crates/vike-ops/tests/venues/store_kind_gate/reverse_direction.rs`'s `every_caller_of_a_write_verb_is_a_declared_producer`
    /// walk the other direction — from a call site back to a declared row — without treating an
    /// ordinary two-file collector as an undeclared writer.
    pub spender: Option<&'static str>,
}

/// One stored `kind=` — the layout contract its producers and consumers must agree on.
#[derive(Debug, Clone, Copy)]
pub struct StoreKind {
    /// The `kind=` path segment ([`StoreKindId::word`] spells it), and the key every runtime
    /// dispatch matches on.
    pub kind: StoreKindId,
    /// The domain type one decoded row becomes.
    pub row: &'static str,
    /// The `series_codec!`-generated codec tag that owns this kind's schema. `book` and `depth`
    /// deliberately SHARE one.
    pub codec: &'static str,
    /// The `HistoryStore` write verb. Exactly one row claims each `append_*` on the trait.
    pub write_verb: &'static str,
    /// The `HistoryStore` primary read verb (a kind may have further defaulted reads — e.g.
    /// `properties_as_of`, `chain_as_of` — layered over this one).
    pub read_verb: &'static str,
    /// Every Arrow column today's writer emits, IN SCHEMA ORDER, with its `series_codec!` flavor.
    pub columns: &'static [StoreKindColumn],
    /// The Parquet key-value metadata key this kind stamps on its parts, when it stamps one.
    pub schema_meta: Option<&'static str>,
    /// How the series leaf is partitioned.
    pub partition: StoreKindPartition,
    /// `true` iff a GROUPED (`group=…`) form exists — many symbols in one part, told apart by the
    /// row-level `symbol_col` column.
    pub grouped: bool,
    /// `true` iff [`crate::store::coverage::TICK_KINDS`] lines this kind up in the cross-kind report.
    pub tick_lane: bool,
    /// What `venue` and `symbol` MEAN for this kind — the field most often assumed and wrong.
    pub identity: &'static str,
    /// Known producers' commit-key shapes. ⚠ **OBSERVED, not exhaustive, and the gate cannot make
    /// it exhaustive**: a commit key is an ordinary `&str` argument, so proving the list complete
    /// means following every `Some(&key)` in the workspace. A new producer adds a row here BY HAND,
    /// and an absent one is invisible. What IS gated, per listed entry: the file exists and spells
    /// the template verbatim (`crates/vike-ops/tests/venues/store_kind_gate/shape.rs`'s
    /// `every_declared_commit_key_template_exists_in_its_producer`) — NOT that it calls the write
    /// verb, which for `crates/vike-backfill/src/vikedata/panel.rs` it deliberately does not (see
    /// [`StoreKindCommitKey`]'s own doc).
    pub commit_keys: &'static [StoreKindCommitKey],
    /// Contradictions and traps for THIS kind, each naming both sides. Pinned, not fixed.
    pub notes: &'static str,
}

/// A [`StoreKindCommitKey`] whose builder also SPENDS it — `spender: None`, the ordinary case — as one call
/// instead of a six-line literal. Arguments in FIELD ORDER: `producer`, `template`, `source`.
///
/// Every key in [`STORE_KINDS`] is spelled this way except the split cases (a key built in one
/// file and spent in another), which stay full `StoreKindCommitKey` literals where they stand, so the
/// `spender` they exist to carry is never hidden behind a positional argument.
const fn ck(
    producer: &'static str,
    template: &'static str,
    source: &'static str,
) -> StoreKindCommitKey {
    StoreKindCommitKey { producer, template, source, spender: None }
}

/// The `source=` lane holding the HOLES of a quote series: `kind=quote/venue=…/source=holes/symbol=…`, one
/// row for each stamp a hole's opening and closing gave, in the quote codec and read by naming the lane like
/// any other. A row is not a quote: `ts` is when the hole opened, `local_ts` when it closed (`0`: no close
/// reached the store, so the hole ran to the tape's next row, or is still open) and both prices are `0.0`.
///
/// A lane and not a marker row in the series, because `TickQuote` has no kind to tell one apart: a marker
/// beside the quotes would reach every backtest, chart and replay of the symbol as a price of zero. No read
/// that does not name a lane walks one, so a default read cannot change.
pub const QUOTE_HOLES_LANE: &str = "holes";

/// The `source=` lane of this box's own LIVE recording where the sourceless leaf belongs to another producer:
/// Dukascopy's quote tape beside its archive (decision 0193), and, behind the `flags.record_bars` row, every
/// venue's CLOSED live bars, `kind=bar/venue=…/source=recorder/symbol=…/interval=…`, beside the candles the REST
/// backfill and the archive import file (`vike-store`'s `live_rec.rs` module doc). Read by naming the lane, so a
/// study can hold what a live strategy was handed against the archive's candles of the same minutes.
pub const RECORDER_LANE: &str = "recorder";

/// The `source=` lane of bars built from a venue's aggregated trades:
/// `kind=bar/venue=binance/source=aggtrades/symbol=…/interval=…`. They sit beside the venue's own candles
/// and never mix with them: an aggregated trade carries its first fill's time, so these bars differ
/// from the candles at bucket boundaries (`crates/vike-backfill/src/venues/binance_archive.rs`'s module
/// doc holds the measurement), and this store dedups by commit key and never by row. A lane and not
/// the sourceless series, so a chart and a backtest asking for the candles keep getting them.
pub const AGGTRADES_LANE: &str = "aggtrades";

/// The `source=` lane of bars a tardis backfill builds from Tardis' trades (the datahub's tardis row at a bar step):
/// `kind=bar/venue=tardis/market=…/source=tardis/symbol=…/interval=…`, beside the venue's own candles and never mixed
/// with them, for [`AGGTRADES_LANE`]'s reasons (decision 0255) and one more: a bar summed from trade
/// prints counts their unit, so on deribit's inverse contracts it counts dollars where the candle counts
/// the coin. The lane's name is Tardis' own producer label, the one its trade, quote and book keys carry.
pub const TARDIS_LANE: &str = "tardis";

/// The prefix of a USER lane, `user-<label>`: bars from a file a user brought (the `csv-bars` import,
/// decision 0268), whose provenance vike cannot know, so they are a lane and never the venue's series.
/// A lane whose data is no venue's (a sentiment index, a rate from an exchange vike does not trade) is
/// stored under `vike_model::Venue::User`'s word, `kind=bar/venue=user/source=user-<label>/…` (decision
/// 0272): the `csv-bars` import's default, a venue with no bridge, so it names no commission, no instrument
/// grid and no venue connection. A user's file of a real venue's candles may still name that venue.
/// [`user_lane`] builds one and holds the label's grammar. A dash and not a colon: the lane is a
/// `source=` directory name, and Windows refuses a `:` in one, so a store written on Linux could not be
/// opened or copied there (`vike_paths::store_path::refuse_a_path_hostile_symbol`'s rule for symbols).
pub const USER_LANE_PREFIX: &str = "user-";

/// The longest label [`user_lane`] takes: a short name a profile and a command line carry.
pub const USER_LANE_LABEL_MAX: usize = 32;

/// The `source` a `crate::HistoryStoreCsv` series carries: bars read straight from a file, never imported.
/// No lane the store declares ([`refuse_an_unknown_lane`] refuses it), so it names no `source=`
/// directory, and a file's bars can be neither written as a series of the store nor read as the venue's.
pub const FILE_SOURCE: &str = "file";

/// The user lane for `label`, `user-<label>`. The label is 1 to [`USER_LANE_LABEL_MAX`] of `a`-`z`,
/// `0`-`9`, `-` and `_`, opening with a letter or a digit: it becomes part of a `source=` directory name,
/// so it carries no separator, no upper case (`My` and `my` are one directory on some filesystems and two
/// on others) and nothing a flag parser reads.
///
/// # Errors
/// The sentence naming the label and the rule it breaks.
pub fn user_lane(label: &str) -> Result<String, String> {
    let named = label.len() <= USER_LANE_LABEL_MAX
        && label.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !named {
        return Err(format!(
            "the user lane label {label:?} is not a short lowercase name: 1 to \
             {USER_LANE_LABEL_MAX} of a-z, 0-9, `-` and `_`, opening with a letter or a digit"
        ));
    }
    Ok(format!("{USER_LANE_PREFIX}{label}"))
}

/// Refuse a `source=` value that names no lane. A lane is one the table declares ([`source_ids`]) or a
/// user's (`user-<label>`, [`user_lane`]'s grammar): it becomes a directory name, and a lane nothing
/// declares would be a leaf nobody can name. Nothing it accepts holds a `:` (no declared lane does, and
/// the label grammar admits none), so `user:<label>`, the spelling decision 0268 first wrote, is refused.
/// The one check of a lane name, for the store's sourced verbs and a backtest profile's `data.source`
/// alike.
///
/// # Errors
/// The sentence naming the value, why it is no lane, and what is accepted.
pub fn refuse_an_unknown_lane(source: &str) -> Result<(), String> {
    let declared = source_ids();
    if declared.contains(&source) {
        return Ok(());
    }
    let why = match source.strip_prefix(USER_LANE_PREFIX).map(user_lane) {
        Some(Ok(_)) => return Ok(()),
        Some(Err(e)) => e,
        None => format!("a user's lane is spelled `{USER_LANE_PREFIX}<label>`"),
    };
    Err(format!(
        "source {source:?} is not a lane the store declares, so it cannot become a `source=` \
         directory: {why}. Declared: [{}], and `{USER_LANE_PREFIX}<label>`",
        declared.join(", ")
    ))
}

/// Every kind the store writes — THE authority on "what shapes live under a store root".
///
/// Adding a kind means adding a row here; `crates/vike-ops/tests/venues/store_kind_gate.rs` derives the
/// live set from the code (the series-directory literals, the compaction dispatch, and the
/// `HistoryStore` append verbs) and fails until the row exists, exactly as
/// `crates/vike-model/src/venues/mod.rs`'s roster fails every capability table until a new venue is
/// classified.
pub const STORE_KINDS: &[StoreKind] = &[
    StoreKind {
        kind: StoreKindId::Bar,
        row: "vike_marketdata::Bar",
        codec: "BarCodec",
        write_verb: "append_bars",
        read_verb: "load_bars",
        columns: &[
            ("ts", "i64"),
            ("open", "f64"),
            ("high", "f64"),
            ("low", "f64"),
            ("close", "f64"),
            ("volume", "f64"),
        ],
        schema_meta: None,
        partition: StoreKindPartition::SymbolInterval,
        grouped: false,
        tick_lane: false,
        identity: "venue = the bridge venue id; symbol = the instrument; interval = the bar step, \
                   a REAL sub-partition and not a column",
        commit_keys: &[
            ck(
                "crates/vike-backfill/src/klines.rs",
                "{venue}:{symbol}:{interval}:{start_ms}-{end_ms}",
                "venue",
            ),
            // The day chunk's EMPTY MARKER — spent with NO part by
            // `HistoryStoreDataFusion::spend_keys_without_rows`, never through `append_bars`.
            ck(
                "crates/vike-backfill/src/klines.rs",
                "{venue}:{symbol}:{interval}:{start_ms}-{end_ms}:empty",
                "venue",
            ),
            ck(
                "crates/vike-backfill/src/venues/dukascopy.rs",
                "dukascopy-resample:{symbol}:{interval}:{}-{}",
                "dukascopy",
            ),
            ck(
                "crates/vike-backfill/src/venues/dukascopy.rs",
                "dukascopy-resample-provisional:{symbol}:{interval}:{}-{}",
                "dukascopy",
            ),
            // A series' bars REBUILT by its market's day from its finer bars (`vike-datahub store market-days`,
            // decision 0329): one append per run.
            ck(
                "crates/vike-backfill/src/venues/dukascopy.rs",
                "dukascopy-market-day:{symbol}:{interval}:{first}-{last}",
                "dukascopy",
            ),
            // A series' coarser bars BUILT FROM its stored `1m` bars where no tick is behind them (`vike-datahub store
            // bars-from-finer` and the daily renew, the owner's «do» of 2026-12-16): one append per interval and piece,
            // each span's `dukascopy-resample:` key spent first so the ticks' bars are never written beside them.
            ck(
                "crates/vike-backfill/src/bars_from_finer.rs",
                "dukascopy-from-1m:{symbol}:{interval}:{first}-{last}",
                "dukascopy",
            ),
            // OANDA's coarser bars BUILT FROM its stored `5s` bars, the one step its fetch stores (the same build, the
            // owner's «do» of 2026-12-18): one append per interval and piece, the day-chunk key a fetch of the
            // interval would spend for each UTC day a span touches spent first, so no fetch writes beside them.
            ck(
                "crates/vike-backfill/src/bars_from_finer.rs",
                "oanda-from-5s:{symbol}:{interval}:{first}-{last}",
                "venue",
            ),
            // ⚠ A row keyed `funding_rate:{venue}:{symbol}:{start_ms}-{end_ms}` stood HERE: the market funding
            // rate as fake bars under `interval=funding`. Its producer writes `kind=perp_metrics` rows since
            // decision 0328 (that row declares the same template), so no code mints it for a bar; the old bars
            // were converted into `perp_metrics` and deleted, and any left are found by
            // `--produced-by crates/vike-backfill/src/funding_rate.rs` through that row's template.
            // ⚠ A row keyed `binance-aggtrades-bars:{symbol}:{interval}:{day}` stood HERE: the bars the
            // aggTrades import derived into the `source=aggtrades` lane. It went with its producer on
            // 2026-12-02 (every new Binance trade import reads single fills, whose bars are Binance's own
            // candles, `binance-klines`); the lane's stored bars keep their keys and stay readable by name.
            // Binance's klines zips, the venue's OWN candles, checked against their `.CHECKSUM` and
            // read by the datahub's archive import into the SOURCELESS series beside the REST
            // backfill's (decision 0268): one owner per UTC day, and a holed day another lane holds
            // replaced whole only on the import's explicit option
            // (`crates/vike-backfill/src/venues/binance_archive/klines.rs`'s module doc).
            ck(
                "crates/vike-backfill/src/venues/binance_archive/klines.rs",
                "binance-klines:{symbol}:{interval}:{day}",
                BINANCE_KLINES_FORMAT,
            ),
            // A user's CSV of bars, the `csv-bars` import, in the user's lane (`{lane}` is
            // `user-<label>`, `user_lane`'s) and never the sourceless series: one owner per UTC day
            // inside the lane (`crates/vike-backfill/src/user_bars.rs`'s module doc).
            ck(
                "crates/vike-backfill/src/user_bars.rs",
                "csv-bars:{lane}:{symbol}:{interval}:{day}",
                CSV_BARS_FORMAT,
            ),
            // The bars a tardis backfill derives from the trades it ingested, in their own lane too.
            ck(
                "crates/vike-backfill/src/tardis/ingest.rs",
                "tardis-resample:{exchange}:{symbol}:{interval}:{}-{}",
                TARDIS_LANE,
            ),
            // This box's CLOSED live bars, behind `flags.record_bars`: the datahub's strategy lane hands each
            // close to a `RecorderSink`, which batches them by the tick kinds' flush rules into the recorder's
            // lane (one key per FLUSH, the tick tapes' template with the kind tag `bar`; `{symbol}` is the
            // buffer's `symbol/interval`) and never the sourceless series, where a close would replace a REST
            // or archive candle of the same minute, or be hidden by one (decision 0255's amendment of 2026-11-17).
            ck(
                "crates/vike-store/src/live_rec/writer.rs",
                "live-{venue}-{symbol}-{}-{first_timestamp}-{last_timestamp}-{seq}",
                RECORDER_LANE,
            ),
            // (An `eod_backfill.rs` row stood here and went with its bin, 2026-11-28: yahoo's daily bars are the
            // datahub's vendor row now, through the kline ingest's window key, `klines.rs`'s row above.)
            ck(
                "crates/vike-backfill/src/databento/ingest.rs",
                "databento:{dataset}:{}:{symbol}:{window}",
                "databento",
            ),
            // ⚠ **A `crates/vike-backtest/src/fetch.rs` row stood HERE, writing a `fetch:` commit
            // key, and it is DELETED with its producer (2026-09-19).** It was the engine's own
            // `backtest data fetch` — the one venue call in the backtest plane, and the producer a
            // new user's first write went through, because `vike-trader data fetch` spawned it. That
            // verb now asks a DATAHUB instead, so a first write arrives through
            // `vike_backfill::klines::ingest_klines` and carries that path's commit key.
            //
            // ⚠ **Existing stores keep working and nothing migrates.** A `fetch:`-prefixed key is
            // still on disk wherever that verb ran, `--produced-by` still accepts the literal
            // prefix, and `append_*`'s idempotency compares the key it is GIVEN against the commit
            // log rather than against this table. What this row's removal changes is only that no
            // code MINTS a new one. A re-fetch of the same window through the datahub writes under
            // the collector's key and is therefore not deduplicated against the old rows — which is
            // the ordinary cross-producer case `SourceRankPolicy` exists for, not a new hazard.
            // The SYNTHETIC test tape (`vike_data::demo`, behind `test-support`). No shipped verb
            // writes it since the owner's ruling of 2026-11-13 (no demo or fake data in the
            // product), but a store seeded before that still holds `demo-tape:` rows, and this row
            // is what lets `--produced-by crates/vike-data/src/demo.rs` find and delete them.
            ck("crates/vike-data/src/demo.rs", "demo-tape:v{DEMO_TAPE_VERSION}:{}:{}", "demo"),
        ],
        notes: "⚠ THE MARKET FUNDING RATE IS NOT A BAR ANY MORE (decision 0328). It was stored \
                here as fake bars under the reserved label `interval=funding` (spelled once, as \
                `crates/vike-marketdata/src/interval.rs`'s `BarInterval::Funding`): the rate on \
                `Bar::funding`, the mark on `close` (`0.0` for none), OHLC and volume 0.0. Its home \
                is now the `perp_metrics` row below; the old bars were converted into it and deleted, \
                the label is a funding backfill request's word only, and \
                `crates/vike-ops/tests/venues/store_kind_gate/reverse_direction.rs`'s \
                `no_source_file_writes_a_bar_under_the_funding_label` fails a source file that writes \
                bars under the label. The `funding` COLUMN is written no more since sdk-15 removed \
                `Bar::funding`; an older part that holds it still reads, the column ignored. \
                The ACCOUNT's realized payments are a different series entirely, `exec_funding` \
                since decision 0080. \
                ⚠ No `symbol_col` column exists here, so a bar series can never be grouped. ⚠ A \
                spent key need not carry a part: the `…:empty` marker \
                `crates/vike-backfill/src/klines.rs`'s `empty_marker_key` builds is spent with no \
                row, lives in the manifest's orphan list, and says only that its day held no \
                bar.",
    },
    StoreKind {
        kind: StoreKindId::Quote,
        row: "vike_marketdata::TickQuote",
        codec: "QuoteCodec",
        write_verb: "append_quotes",
        read_verb: "scan_quotes",
        columns: &[
            ("ts", "i64"),
            ("bid", "f64"),
            ("ask", "f64"),
            ("bid_size", "f64"),
            ("ask_size", "f64"),
            ("local_ts", "i64_add"),
            ("symbol_col", "sym_add"),
        ],
        schema_meta: None,
        partition: StoreKindPartition::Symbol,
        grouped: true,
        tick_lane: true,
        identity: "venue = the bridge venue id; symbol = the instrument, or EMPTY on a row that \
                   the per-symbol path tags on read — which is exactly why a GROUPED append \
                   rejects an empty symbol",
        commit_keys: &[
            ck(
                "crates/vike-store/src/live_rec/writer.rs",
                "live-{venue}-{symbol}-{}-{first_timestamp}-{last_timestamp}-{seq}",
                "recorder",
            ),
            ck(
                "crates/vike-store/src/live_rec/writer.rs",
                "quote-hole-{venue}-{symbol}-{from_ms}-{to_ms}",
                QUOTE_HOLES_LANE,
            ),
            ck("crates/vike-backfill/src/pmxt/ingest.rs", "pmxt:quote:{asset}:{hour}", "pmxt"),
            ck(
                "crates/vike-backfill/src/events_api.rs",
                "eventsapi:quote:{symbol}:{day}",
                "eventsapi",
            ),
            ck(
                "crates/vike-backfill/src/venues/dukascopy.rs",
                "dukascopy:{symbol}:{start_ms}-{end_ms}",
                "dukascopy",
            ),
            ck(
                "crates/vike-backfill/src/venues/dukascopy.rs",
                "dukascopy-provisional:{symbol}:{start_ms}-{end_ms}",
                "dukascopy",
            ),
            // The ARCHIVE import's day key (docs/decisions/0100): Dukascopy's daily `.bi5` files,
            // read from the datahub's own imports directory, one key per UTC day. A LANE of its own,
            // so a `source` of its own — the vendor and the venue are the HTTP rows' above, the lane
            // is not — and `source_for_key` keeps archive days apart from fetched ones. It shares the
            // series with those rows, under one rule: every UTC day has ONE owner, so neither lane
            // stores a day the other holds (`crates/vike-backfill/src/archive_import.rs`'s
            // `DayOwners` and its day-owner lock). ⚠ `--produced-by dukascopy:` (with the colon) does
            // not match these keys, so it refuses a series both lanes wrote; the bare `dukascopy`
            // matches all of them.
            StoreKindCommitKey {
                producer: "crates/vike-backfill/src/venues/dukascopy.rs",
                template: "dukascopy-archive:{symbol}:{start_ms}-{end_ms}",
                source: "dukascopy-archive",
                spender: Some("crates/vike-backfill/src/venues/dukascopy/archive.rs"),
            },
            // ⚠ **TWO `clickhouse:` rows stood HERE and BOTH are DELETED with their producers.**
            // A `clickhouse_spot` row keyed `clickhouse:spot:{symbol}:{day}` (2026-09-19) and a
            // `clickhouse_poly` row keyed `clickhouse:quote:{token}:{day}` (2026-09-20). The first
            // shelled `clickhouse-client` against a local `data_history` database — which is not an
            // API and not a venue, and only worked on the one box whose
            // `~/.clickhouse-client/config.xml` was already authenticated; the second did the same
            // against the recorder's `polymarket` database. The owner ruled that data is fetched by
            // API or from the venue directly, never by reaching ClickHouse. `clickhouse_poly`'s
            // three lanes are served by `crates/vike-backfill/src/vike_archive.rs` over HTTP (the
            // `vikearchive:` row just below), which is why its deletion cost no LANE — what it did
            // cost is named at `crates/vike-store/src/backtest_store.rs`'s module doc.
            //
            // MEASURED before the first removal, because "unused" is the claim that rots: the
            // deployed store holds `venue=binance` and `venue=polymarket` and no spot series at all,
            // and the file `strategies/prediction_markets/cheap_catch_updown_fair_value.rs`'s `CheapNp`
            // — the stated consumer — takes its spot reference series as a SYMBOL handed to the
            // engine rather than reading one from a fixed venue partition.
            //
            // ⚠ Existing `clickhouse:` keys on any disk keep working, for BOTH prefixes:
            // `--produced-by` accepts the literal prefix and idempotency compares the key it is
            // GIVEN against the commit log, never against this table. `vike_store::hist_maint`'s
            // `SourceRankPolicy` can still rank a part carrying one. What ends is that anything
            // MINTS a new one.
            ck(
                "crates/vike-backfill/src/vike_archive.rs",
                "vikearchive:{}:{date}:rg{rg_index}",
                "vikearchive",
            ),
            ck(
                "crates/vike-backfill/src/tardis/ingest.rs",
                "tardis:{exchange}:{}:{symbol}:{day}",
                "tardis",
            ),
            ck(
                "crates/vike-backfill/src/databento/ingest.rs",
                "databento:{dataset}:{}:{symbol}:{window}",
                "databento",
            ),
        ],
        notes: "⚠ NO clickhouse producer writes this kind any more — both are deleted (spot \
                2026-09-19, poly 2026-09-20: data is fetched by API or from the venue, never by \
                reaching ClickHouse) — and the RULE they left behind is what this note is for: a \
                `clickhouse:` producer had to pick a second segment no sibling used, because the \
                namespace is shared and only that segment told two apart. One keyed a Polymarket \
                TOKEN (`clickhouse:quote:{token}:{day}`), the other a SYMBOL \
                (`clickhouse:spot:{symbol}:{day}`), and nothing but that segment separated them. \
                Rows written under either key are still readable and `--produced-by` still accepts \
                the prefix; nothing mints a new one. The hazard is dormant rather than gone: a \
                second producer re-creates it. \
                The recorder's commit key interpolates the kind tag POSITIONALLY (`{}` fed from \
                `crates/vike-store/src/live_rec.rs`'s `RecKind`), so quote/trade/book/depth/equity \
                (and the recorder lane's bars) share one template and differ only in that slot. `local_ts` is the LOCAL receive \
                time and is 0 in any part sealed before the column existed.",
    },
    StoreKind {
        kind: StoreKindId::Trade,
        row: "vike_marketdata::TickTrade",
        codec: "TradeCodec",
        write_verb: "append_trades",
        read_verb: "scan_trades",
        columns: &[
            ("ts", "i64"),
            ("price", "f64"),
            ("size", "f64"),
            ("is_buyer_maker", "bool"),
            ("local_ts", "i64_add"),
            ("symbol_col", "sym_add"),
        ],
        schema_meta: None,
        partition: StoreKindPartition::Symbol,
        grouped: true,
        tick_lane: true,
        identity: "venue = the bridge venue id; symbol = the instrument. This is the MARKET print \
                   tape — an account's OWN executions are `kind=exec_fill`, a different series \
                   that never collides with it even when (venue, symbol) match",
        commit_keys: &[
            ck(
                "crates/vike-store/src/live_rec/writer.rs",
                "live-{venue}-{symbol}-{}-{first_timestamp}-{last_timestamp}-{seq}",
                "recorder",
            ),
            ck("crates/vike-backfill/src/pmxt/ingest.rs", "pmxt:trade:{asset}:{hour}", "pmxt"),
            // Binance's daily single-fill trades zips, read by the datahub's archive import. It shares
            // this series with the recorder, under one rule: every UTC day has ONE owner, so a day the
            // recorder touched is refused (`crates/vike-backfill/src/venues/binance_archive.rs`'s
            // module doc).
            ck(
                "crates/vike-backfill/src/venues/binance_archive.rs",
                "binance-trades:{symbol}:{day}",
                BINANCE_TRADES_FORMAT,
            ),
            // Binance's daily aggTrades zips, the import before 2026-12-02: no new day is written, and
            // the single-fill import above reads these keys as the owner of their days, never storing
            // one again.
            ck(
                "crates/vike-backfill/src/venues/binance_archive.rs",
                "binance-aggtrades:{symbol}:{day}",
                AGGTRADES_LANE,
            ),
            // ⚠ A `clickhouse_poly` row keyed `clickhouse:trade:{token}:{day}` stood HERE and is
            // DELETED with its producer (2026-09-20) — the `quote` kind above carries the argument
            // and the read-compatibility note for all three of this collector's lanes.
            ck(
                "crates/vike-backfill/src/tardis/ingest.rs",
                "tardis:{exchange}:{}:{symbol}:{day}",
                "tardis",
            ),
            ck(
                "crates/vike-backfill/src/databento/ingest.rs",
                "databento:{dataset}:{}:{symbol}:{window}",
                "databento",
            ),
            ck(
                "crates/vike-backfill/src/events_api.rs",
                "eventsapi:trade:{symbol}:{day}",
                "eventsapi",
            ),
            ck(
                "crates/vike-backfill/src/vike_archive.rs",
                "vikearchive:{}:{date}:rg{rg_index}",
                "vikearchive",
            ),
            ck("crates/bridges/deribit/src/feed/dvol.rs", "dvol:{}:{symbol}:{bucket}", "dvol"),
            // Binance's volatility index, read by the datahub's archive import: DVOL's shape.
            ck(
                "crates/vike-backfill/src/venues/binance_archive/options/volatility_index.rs",
                "binance-bvolindex:{symbol}:{day}",
                BINANCE_VOLATILITY_INDEX_FORMAT,
            ),
        ],
        notes: "⚠ Not every `kind=trade` series is a print tape. \
                `crates/bridges/deribit/src/feed/dvol.rs` writes Deribit's DVOL INDEX through \
                `append_trades`, one synthetic tick per bucket, because this kind is the store's \
                only (ts, price) lane — a consumer that assumes every trade row was a matched \
                execution is wrong for that venue. Binance's volatility index takes the same shape, \
                one synthetic tick per published value \
                (`crates/vike-backfill/src/venues/binance_archive/options/volatility_index.rs`). \
                Bars are DERIVED from this kind (`resample_trades_to_bars`), which is why \
                `crate::store::coverage::TICK_KINDS` excludes `bar`: a missing bar day beside a present \
                trade day is an un-run resample, not a hole in the tape.",
    },
    StoreKind {
        kind: StoreKindId::Book,
        row: "BookRow (exploded from vike_marketdata::L2BookUpdate — ONE ROW PER LEVEL)",
        codec: "BookCodec",
        write_verb: "append_book_updates",
        read_verb: "scan_book_updates",
        columns: &[
            ("ts", "i64"),
            ("local_ts", "i64"),
            ("seq", "i64"),
            ("kind", "i8"),
            ("is_bid", "bool"),
            ("price", "f64"),
            ("size", "f64"),
            ("tick_size", "f64"),
            ("symbol_col", "sym_add"),
        ],
        schema_meta: Some("vike.schema.book"),
        partition: StoreKindPartition::Symbol,
        grouped: true,
        tick_lane: true,
        identity: "venue = the bridge venue id; symbol = the instrument. The LOSSLESS L2 lane: \
                   every delta present, `seq` contiguous, gaps detectable. ⚠ CONTRADICTED by the \
                   pmxt Polymarket archive, and PINNED here rather than quietly fixed: \
                   `crates/vike-backtesthub/src/research/cheap_np_book.rs` records that the pmxt \
                   mapper assigns `seq` per asset per HOURLY FILE, so it restarts at 0 every hour. This row describes \
                   the LIVE recorder's output; the archive ingested from pmxt does not satisfy it. \
                   That file folds through the backtest's recorded-chain rule: a restart that \
                   arrives as a fresh snapshot is no hole, one that arrives as a delta is a hole \
                   until the next snapshot (its tests `an_hourly_restart_that_arrives_as_a_snapshot_is_no_hole` \
                   and `an_hourly_restart_that_arrives_as_a_delta_is_a_hole_until_the_next_snapshot`)",
        commit_keys: &[
            ck(
                "crates/vike-store/src/live_rec/writer.rs",
                "live-{venue}-{symbol}-{}-{first_timestamp}-{last_timestamp}-{seq}",
                "recorder",
            ),
            ck("crates/vike-backfill/src/pmxt/ingest.rs", "pmxt:book:{asset}:{hour}", "pmxt"),
            // ⚠ A `clickhouse_poly` row keyed `clickhouse:book:{token}:{day}` stood HERE and is
            // DELETED with its producer (2026-09-20). The `vikearchive:` row directly below is the
            // lane-for-lane replacement — the same `book_events`, over HTTP instead of a
            // `clickhouse-client` shell.
            ck(
                "crates/vike-backfill/src/vike_archive.rs",
                "vikearchive:{}:{date}:rg{rg_index}",
                "vikearchive",
            ),
            ck(
                "crates/vike-backfill/src/events_api.rs",
                "eventsapi:book:{symbol}:{day}",
                "eventsapi",
            ),
            ck(
                "crates/vike-backfill/src/tardis/ingest.rs",
                "tardis:{exchange}:{}:{symbol}:{day}",
                "tardis",
            ),
            ck(
                "crates/vike-backfill/src/databento/ingest.rs",
                "databento:{dataset}:{}:{symbol}:{window}",
                "databento",
            ),
        ],
        notes: "⚠ The APPEND and the SCAN count different things: `append_book_updates` returns \
                EVENTS while the part holds one row per LEVEL, and a zero-level event (a status \
                marker, or a degenerate empty snapshot) is stored as ONE placeholder row with \
                `is_bid=true, price=0.0, size=0.0` that decodes back to empty level vectors. \
                A consumer counting rows is not counting events. The `kind` column is an Int8 \
                CODE, not the series kind — `crates/vike-store/src/datafusion_hist/codec/book.rs`'s \
                `book_kind_code` is the mapping, and the §B stream-health markers \
                (`GapStart`/`Stale`/`LiveResume`) ride this lane as those codes.",
    },
    StoreKind {
        kind: StoreKindId::Depth,
        row: "BookRow (exploded from vike_marketdata::L2BookUpdate — ONE ROW PER LEVEL)",
        codec: "BookCodec",
        write_verb: "append_depth",
        read_verb: "scan_depth",
        columns: &[
            ("ts", "i64"),
            ("local_ts", "i64"),
            ("seq", "i64"),
            ("kind", "i8"),
            ("is_bid", "bool"),
            ("price", "f64"),
            ("size", "f64"),
            ("tick_size", "f64"),
            ("symbol_col", "sym_add"),
        ],
        schema_meta: Some("vike.schema.book"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: true,
        identity: "venue = the bridge venue id; symbol = the instrument. The CONFLATING L2 lane — \
                   a periodic full snapshot with every intermediate book state discarded. Same \
                   rows and same codec as `book`, a DIFFERENT series on purpose: the path IS the \
                   disclosure, so a consumer asking for `book` never receives conflated data",
        commit_keys: &[ck(
            "crates/vike-store/src/live_rec/writer.rs",
            "live-{venue}-{symbol}-{}-{first_timestamp}-{last_timestamp}-{seq}",
            "recorder",
        )],
        notes: "No grouped form: there is no `append_depth_grouped`, and \
                `crates/vike-store/src/live_rec.rs`'s `DEPTH` carries `append_grouped: None`. \
                ⚠ Both halves of this kind's seam REFUSE by default: \
                `append_depth` always has, and `scan_depth` joined it once its empty `Ok` was \
                read as the fabricated \"no data\" it was. ⚠ And no backfill source serves \
                this kind at all — `crates/vike-backfill/src/capabilities.rs`'s `PLANNABLE_KINDS` \
                deliberately omits it, so a depth gap can only ever be re-recorded live. \
                ⚠ The §B stream-health markers (`GapStart`/`Stale`/`LiveResume`) ride THIS lane \
                too since 2026-09-10, as the same zero-level `seq: 0` placeholder rows the `book` \
                row describes. They did not until then, and their absence is why a forty-day \
                binance perp reconnect loop left a series that reads 40/40 days complete — this \
                lane needs them MORE than `book` does, not less: `book` is a lossless chain a \
                reader can audit for itself, while a hole in a conflating snapshot lane is \
                invisible by construction.",
    },
    StoreKind {
        kind: StoreKindId::Properties,
        row: "(i64, vike_model::SymbolProperties)",
        codec: "PropertiesCodec",
        write_verb: "append_symbol_properties",
        read_verb: "scan_symbol_properties",
        columns: &[
            ("ts", "i64"),
            ("tick_size", "f64"),
            ("step_size", "f64"),
            ("min_qty", "f64"),
            ("max_qty", "f64"),
            ("min_notional", "f64"),
            ("contract_size", "f64_add"),
            ("taker_hold_ms", "i64_add_null"),
            ("tick_scheme", "str_add_null"),
            ("asset_class", "str_add_null"),
        ],
        schema_meta: Some("vike.schema.properties"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the bridge venue id; symbol = the instrument. Point-in-time, ~one row \
                   per symbol per UTC day — the observed instrument GRID over time, not a tape",
        commit_keys: &[
            ck("crates/vike-data/src/rec/properties_rec.rs", "{venue}:{symbol}:{date}", "recorder"),
            // A recorded polymarket token's facts (PM-2): its first row of the UTC day, then a row at each
            // tick change the recorder saw.
            ck(
                "crates/vike-datahub/src/recording/token_facts.rs",
                "token-facts:{VENUE}:{token}:{date}",
                "recorder",
            ),
            ck(
                "crates/vike-datahub/src/recording/token_facts.rs",
                "token-facts:{VENUE}:{token}:tick:{ts}",
                "recorder",
            ),
        ],
        notes: "⚠ A `SymbolProperties` field with no column here is SILENTLY DROPPED on every \
                store round-trip — no error, just loss. `contract_size`, `taker_hold_ms`, \
                `tick_scheme` and `asset_class` are each an additive column added to close exactly \
                that hole, so adding a field to the model without adding its column here is the \
                trap, not the exception. ⚠ `asset_class` is the one column here whose cell is a \
                WORD off a closed vocabulary (`vike_model::AssetClass::sql_word`) rather than a \
                number or a JSON blob: an unrecognised word makes the row REFUSE to decode rather \
                than degrading to unclassified, so renaming a variant is a tape-compatibility \
                decision, not a rename. ⚠ Its producer's commit key carries NO namespace prefix \
                (`{venue}:{symbol}:{date}`), so it matches the `bar` row's klines window key \
                (`{venue}:{symbol}:{interval}:{start_ms}-{end_ms}`) segment-for-segment up to the \
                third — harmless only because the two never write the same series. This note used \
                to say those were the only TWO such templates in this table; they are not, and \
                [`PREFIXLESS_TEMPLATES`] is the gated roster that found the others. No count is \
                written here on purpose.",
    },
    StoreKind {
        kind: StoreKindId::Equity,
        row: "vike_model::EquitySample",
        codec: "EquityCodec",
        write_verb: "append_equity",
        read_verb: "scan_equity",
        columns: &[
            ("ts", "i64"),
            ("equity", "f64"),
            ("realized", "f64"),
            ("unrealized", "f64"),
            ("missing_prices", "i64"),
        ],
        schema_meta: Some("vike.schema.equity"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "⚠ NEITHER field means what it says. `venue` is the fixed namespace string \
                   `portfolio`, and `symbol` carries the series' word (`vike_model::EquitySeries`): \
                   an account's (`binance`, a labelled one `binance#PERP`), the cross-venue \
                   `TOTAL` rollup or a currency group's `TOTAL_<CCY>` — the scan's `symbol` \
                   argument is what the decoder re-injects as `EquitySample::venue`, and a word \
                   that names no series refuses the read",
        commit_keys: &[ck(
            "crates/vike-store/src/live_rec/writer.rs",
            "live-{venue}-{symbol}-{}-{first_timestamp}-{last_timestamp}-{seq}",
            "recorder",
        )],
        notes: "A consumer that iterates `list_series()` and treats `SeriesId::venue` as a venue \
                sees a venue called `portfolio` holding instruments called `binance`, `okx` and \
                `TOTAL`. That is the layout, not a bug — but it is why an inventory view must key \
                display off the kind before the venue.",
    },
    StoreKind {
        kind: StoreKindId::ExecFill,
        row: "crate::exec_log::ExecFillRow",
        codec: "ExecFillCodec",
        write_verb: "append_exec_fills",
        read_verb: "scan_exec_fills",
        columns: &[
            ("ts", "i64"),
            ("trade_id", "str"),
            ("client_order_id", "str"),
            ("venue", "str"),
            ("symbol", "str"),
            ("side", "i64"),
            ("qty", "f64"),
            ("px", "f64"),
            ("commission", "f64"),
            ("mark_price", "f64_add"),
            ("liquidity_side", "str_add"),
            ("commission_asset", "str_add"),
            ("venue_order_id", "str_add_null"),
            ("account", "str_add_null"),
            ("position_side", "str_add_null"),
            ("corrects_trade_id", "str_add_null"),
            ("correction_seq", "i64_add_null"),
            ("mount_id", "str_add_null"),
            ("received_ms", "i64_add_null"),
            ("ownership", "str_add_null"),
            ("journal_sequence", "i64_add_null"),
            ("journal_generation", "i64_add_null"),
            ("quote_currency", "str_add_null"),
            ("account_per_quote", "f64_add"),
        ],
        schema_meta: None,
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue/symbol are the account's execution venue and instrument — and are ALSO \
                   stored as row COLUMNS, because one decode context string cannot re-inject two \
                   values. Nothing checks the path and the columns agree",
        commit_keys: &[
            ck(
                "crates/vike-datahub/src/execution_stream/sink.rs",
                "stream-fill-{journal_id}-{venue}-{symbol}-{after}-{through}",
                "journal",
            ),
            ck(
                "crates/vike-backfill/src/execution_import/mod.rs",
                "import-{venue}-{symbol}-{first}-{last}",
                "import",
            ),
        ],
        notes: "The ACCOUNT fill log, NOT market prints — a distinct kind from `trade` precisely \
                so the two never collide on one (venue, symbol). `scan_exec_fills` takes no \
                `TimestampRange`: it and `scan_exec_orders` are the only two members of the \
                `scan_*`/`load_*` SERIES-READ family that do not (every other one takes a range — \
                `crates/vike-ops/tests/venues/store_kind_gate/reverse_direction.rs`'s `only_the_execution_reads_take_no_range` \
                is the gate), so a caller wanting a window reads the bounded `_head` twins \
                (`scan_exec_fills_head`, `scan_exec_orders_head`), which DO take one. \
                `venue_order_id` and `account` are additive `str_add_null` columns: a part written \
                before them reads `None`, which is also what a writer that did not know the value \
                writes. `position_side`, `corrects_trade_id` and `correction_seq` are additive the \
                same way: a hedge fill's leg, and a commission correction row's two \
                (`crate::exec_log::ExecFillRow`'s `commission_correction_row`, whose `trade_id` is EMPTY so \
                an older reader skips it), and a reader of fills goes through \
                `crate::exec_log::ExecFillRow`'s `fill_events`. `mount_id` is additive the same \
                way: the mount that minted the fill's order (a correction row carries its fill's), \
                so two strategies on one account and symbol are told apart; `None` for an \
                operator's order and for one whose opening record the writer never read. \
                `received_ms` is additive the same way (`i64_add_null`): when a correction row's \
                event was RECEIVED, since its `ts` is its fill's; `None` on a fill and on a \
                correction written before the column, which a point-in-time read takes as not yet \
                known. `ownership` is additive the same way: `ours` or `foreign` as the tradehub's \
                execution stream stated it, `None` on every row written before the stream, and so \
                are `journal_sequence` and `journal_generation` (`exec_order`'s twins): where the \
                fill falls in its journal against a position snapshot. `quote_currency` \
                (`str_add_null`) and `account_per_quote` (`f64_add`) are additive the same way: the \
                quote currency and the rate the engine booked a foreign-quoted fill at (decision \
                0243 item 6), `None` on every other fill and on every row written before them, and \
                read together through `crate::exec_log::ExecFillRow`'s `fill_quote_rates`. \
                ⚠ That is a \
                claim about the series-read family and NOT about the seam: the point-in-time and \
                inventory verbs `properties_as_of`, `chain_as_of`, `list_series`, `inventory` and \
                `series_gaps` take no range either, and for `chain_as_of` that is the unbounded-read \
                trap the `chain` row warns about.",
    },
    StoreKind {
        kind: StoreKindId::ExecForecast,
        row: "crate::forecast_log::ExecForecastRow",
        codec: "ForecastCodec",
        write_verb: "append_forecasts",
        read_verb: "scan_forecasts",
        columns: &[
            ("ts", "i64"),
            ("mount_id", "str"),
            ("value", "f64"),
            ("horizon_ms", "i64"),
            ("confidence", "f64_null"),
        ],
        schema_meta: None,
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the live mount's own venue; symbol = the symbol the forecast is about (the \
                   mount's own when the strategy named none); `mount_id` is a COLUMN, so two mounts' \
                   forecasts for one symbol stay apart",
        commit_keys: &[ck(
            "crates/vike-datahub/src/execution_stream/sink.rs",
            "stream-forecast-{journal_id}-{venue}-{symbol}-{after}-{through}",
            "journal",
        )],
        notes: "What a LIVE strategy PUBLISHED beside its orders (book W35, \
                `vike_model::OrderBroker::publish_forecast`): its core journals each one \
                (`vike_journal::JournalRecord::Forecast`), its tradehub streams them and the datahub writes them, \
                so a drift check can hold a model's live predictions against what followed. A \
                backtest's forecasts never land here: they stay in its run (`forecasts.json`). \
                `confidence` is `f64_null`: always present, NULL where the strategy said none. Both \
                trait defaults REFUSE, as `exec_funding`'s do. No served read on the datahub wire yet: \
                the series is read in-process by the store's own handle.",
    },
    StoreKind {
        kind: StoreKindId::ExecOrder,
        row: "crate::exec_log::ExecOrderRow",
        codec: "ExecOrderCodec",
        write_verb: "append_exec_orders",
        read_verb: "scan_exec_orders",
        columns: &[
            ("ts", "i64"),
            ("client_order_id", "str"),
            ("venue", "str"),
            ("symbol", "str"),
            ("side", "i64"),
            ("qty", "f64"),
            ("order_type", "str"),
            ("status", "str"),
            ("price", "f64_null"),
            ("trigger_price", "f64_null"),
            ("venue_order_id", "str_null"),
            ("filled_qty", "f64"),
            ("avg_fill_px", "f64"),
            ("account", "str_add_null"),
            ("mount_id", "str_add_null"),
            ("ownership", "str_add_null"),
            ("journal_sequence", "i64_add_null"),
            ("journal_generation", "i64_add_null"),
            ("reason", "str_add_null"),
            ("cancel_cause", "i64_add_null"),
            ("error", "str_add_null"),
        ],
        schema_meta: None,
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue/symbol as for `exec_fill`, duplicated into row columns the same way. \
                   Rows are order LIFECYCLE SNAPSHOTS, so one `order_client_id` appears many \
                   times with different `status`",
        commit_keys: &[ck(
            "crates/vike-datahub/src/execution_stream/sink.rs",
            "stream-order-{journal_id}-{venue}-{symbol}-{after}-{through}",
            "journal",
        )],
        notes: "`price`/`trigger_price`/`venue_order_id` are `_null`, not `_add`: the columns are \
                always PRESENT and a NULL means the order genuinely had no such value (a market \
                order has no price). Reading them as absent-tolerant would conflate \
                'the venue never told us' with 'an older part'. `account` is the opposite case and \
                is `_add`: appended after the columns above, so a part written before it reads \
                `None` — the same answer a writer that did not know the account writes. \
                `mount_id` (the mount that minted the order, `exec_fill`'s column) is `_add` the \
                same way, and so are `ownership` (`exec_fill`'s) and `journal_sequence`: the \
                stream report's journal sequence, and `journal_generation`, which of the datahub's \
                journals that sequence counts in: one order's stream rows are ordered by the two. \
                `reason` is `_add` the same way: why the order ended so, in the words of whoever \
                ended it, an older row's only (a new row writes none: SPEC_NO_TEXT §5). \
                `cancel_cause` (a cancel's `CancelCause` code) and `error` (the refusal's `ErrorCode` \
                as JSON, decision 0319) are `_add` the same way.",
    },
    StoreKind {
        kind: StoreKindId::ExecFunding,
        row: "crate::funding_log::ExecutionHistoryFundingRow",
        codec: "FundingCodec",
        write_verb: "append_funding",
        read_verb: "scan_funding",
        columns: &[
            ("ts", "i64"),
            ("account", "str"),
            ("usdc", "f64"),
            ("szi", "f64"),
            ("funding_rate", "f64"),
            ("hash", "str"),
        ],
        schema_meta: None,
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the perp venue; symbol = the venue COIN (`BTC`, not `BTCUSDT`), which \
                   is why this series never collides with that symbol's public prints",
        // Emptied by docs/decisions/0094; see crates/vike-data/src/store/store_kind_tests.rs's
        // KINDS_WITHOUT_A_PRODUCER.
        commit_keys: &[],
        notes: "The ACCOUNT's REALIZED funding — what this account actually paid or received. \
                ⚠ The NAME COLLISION this row used to carry is RESOLVED by \
                decision 0080: the bare word `funding` sat on this, the SPECIALISED \
                case, while the MARKET funding-RATE history then lived in the `bar` row above \
                under `interval=funding`. The account plane's prefix now does the work, so \
                `exec_fill`/`exec_order`/`exec_funding` share one and a reader can see which \
                side a kind is on. The market rate is no bar any more: its home is the \
                `perp_metrics` row since decision 0328, the old funding bars converted into it \
                and deleted. \
                ⚠ The partition key is (venue, coin) and the account is NOT in it; the ACCOUNT \
                COLUMN is what makes two accounts' payments for one coin separable, because \
                `hash` is the venue TRANSACTION hash and names no account — before that column \
                a main account's -1200 and a test account's -30 read back as -1230, \
                unsubtractable. Whether to ALSO partition per account is left open by 0079 and \
                is now a convenience question. ⚠ `hist rm` REFUSES this kind by name, as it does \
                every account kind, because it deletes by SERIES and one series holds both \
                accounts. ⚠ The trait default no longer lies: `append_funding`/`scan_funding` \
                return `HistoryStoreError::Unsupported` rather than `Ok(0)`/`Ok(vec![])`, so a store \
                that cannot hold this kind says so instead of reporting a successful write of \
                nothing. \
                ⚠ NO PRODUCER since 2026-09-28: its only writer, `hyperliquid_funding_backfill`, \
                was deleted, measured unused. An account-history import \
                returns with the `vike-trader account` plane.",
    },
    StoreKind {
        kind: StoreKindId::Chain,
        row: "crate::chain_log::ChainRow",
        codec: "ChainCodec",
        write_verb: "append_chain_snapshot",
        read_verb: "scan_chain",
        columns: &[
            ("ts", "i64"),
            ("underlying", "str"),
            ("instrument", "str"),
            ("expiry_ms", "i64"),
            ("strike", "f64"),
            ("is_call", "bool"),
            ("bid", "f64_null"),
            ("ask", "f64_null"),
            ("mark", "f64_null"),
            ("iv", "f64_null"),
            ("open_interest", "f64_null"),
            ("volume", "f64_null"),
            ("delta", "f64_null"),
            ("gamma", "f64_null"),
            ("theta", "f64_null"),
            ("vega", "f64_null"),
        ],
        schema_meta: Some("vike.schema.chain"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the options venue; symbol = the UNDERLYING (and `underlying` is ALSO a \
                   row column). All rows of one snapshot share `ts`, so this kind is the only one \
                   where a single timestamp legitimately covers hundreds of rows",
        commit_keys: &[
            ck(
                "crates/vike-data/src/rec/chain_rec.rs",
                "chain:{venue}:{underlying}:{expiry}:{bucket}",
                "recorder",
            ),
            // Binance's hourly option summaries, read by the datahub's archive import: one key per
            // UTC day, each row stamped at the last millisecond of the hour it summarises
            // (`crates/vike-backfill/src/venues/binance_archive/options/summary.rs`'s module doc).
            ck(
                "crates/vike-backfill/src/venues/binance_archive/options/summary.rs",
                "binance-eohsummary:{underlying}:{day}",
                BINANCE_OPTION_SUMMARY_FORMAT,
            ),
            // The hourly rows DERIVED from an options venue's stored trade log (the `option_trade`
            // row below): one key per UTC day of the requested currency and per underlying that day
            // touched, each row stamped at the last millisecond of its
            // hour (`crate::option_trade_log`'s module doc).
            ck(
                "crates/vike-backfill/src/option_trades.rs",
                "option_trade_chain:{venue}:{currency}:{underlying}:{day}",
                "venue",
            ),
        ],
        notes: "⚠ Volume warning, not a contradiction: at the recorder's default cadence one \
                underlying is hundreds of rows per minute, so the unbounded point-in-time read \
                `crate::HistoryStore`'s `chain_as_of` decodes every row ever recorded on each call. \
                `chain_as_of_within` is the bounded twin and is what a backtest should use. \
                ⚠ The trait default no longer lies: `append_chain_snapshot`/`scan_chain` return \
                `HistoryStoreError::Unsupported` rather than `Ok(0)`/`Ok(vec![])`, so a store that cannot \
                hold this kind says so instead of reporting a successful write of nothing — the \
                `exec_funding` row's verdict-6 change, carried onto this pair. `chain_as_of` and \
                `chain_as_of_within` are derived over the read half and propagate it.",
    },
    StoreKind {
        kind: StoreKindId::OptionTrade,
        row: "crate::option_trade_log::OptionTradeRow",
        codec: "OptionTradeCodec",
        write_verb: "append_option_trades",
        read_verb: "scan_option_trades",
        columns: &[
            ("ts", "i64"),
            ("underlying", "str"),
            ("instrument", "str"),
            ("expiry_ms", "i64"),
            ("strike", "f64"),
            ("is_call", "bool"),
            ("trade_id", "str"),
            ("price", "f64"),
            ("amount", "f64"),
            ("is_buyer_maker", "bool"),
            ("iv", "f64_null"),
            ("mark_price", "f64_null"),
            ("index_price", "f64"),
            ("premium_in_coin", "bool"),
        ],
        schema_meta: Some("vike.schema.option_trade"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the options venue; symbol = the venue's CURRENCY the trade log was read \
                   for (`BTC`, `ETH`, `USDC`), NOT the underlying: one currency's log holds several \
                   underlyings (`USDC` holds SOL's, XRP's, …), and each row carries its own \
                   `underlying` and `instrument` columns. Many trades legitimately share one `ts`",
        commit_keys: &[ck(
            "crates/vike-backfill/src/option_trades.rs",
            "option_trade:{venue}:{currency}:{day}",
            "venue",
        )],
        notes: "⚠ A DISTINCT kind from `trade`, on purpose: an option trade's implied volatility, mark \
                price and index price have no column on `vike_marketdata::TickTrade`, which is the \
                published leaf crate's type. `crate::option_trade_log`'s module doc carries the units \
                (`price`/`mark_price` in the premium unit, `iv` decimal). \
                ⚠ ONE producer, the datahub's option-trades backfill lane \
                (`crates/vike-backfill/src/option_trades.rs`), which keys a whole settled UTC day and \
                ALSO derives that day's hourly `chain` rows under the `option_trade_chain` key of the \
                `chain` row above. \
                ⚠ The trait default REFUSES (`HistoryStoreError::Unsupported`), the `chain` row's \
                verdict-6 shape: a store that cannot hold this kind says so.",
    },
    StoreKind {
        kind: StoreKindId::Cohort,
        row: "crate::cohort_log::CohortRow",
        codec: "CohortCodec",
        write_verb: "append_cohort",
        read_verb: "scan_cohort",
        columns: &[
            ("ts", "i64"),
            ("asset", "str"),
            ("axis", "str"),
            ("cohort", "str"),
            ("grading", "str"),
            ("label_basis", "str"),
            ("long_usd", "f64"),
            ("total_usd", "f64"),
        ],
        schema_meta: Some("vike.schema.cohort"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the EXCHANGE whose positions were graded (`hyperliquid`), never the \
                   metrics service that served the grading; symbol = the instrument's STORE name \
                   (`BTCUSDC.P`, decision 0290), while the vendor's coin (`BTC`) is the `asset` row \
                   column and the commit key's `{asset}`. Every other dimension — axis, label, grading, \
                   label basis — is a COLUMN and not a path segment, because one decode context \
                   string cannot re-inject five",
        commit_keys: &[ck(
            "crates/vike-data/src/rec/cohort_rec.rs",
            "cohort:{venue}:{asset}:{axis}:{grading}:{label_basis}:{start_ms}-{end_ms}",
            "vikedata-cohort",
        )],
        notes: "⚠ A LONG ROW on purpose — the label taxonomy is DATA, not schema. \
                `crates/vike-backfill/src/vikedata/parse.rs`'s `SIZE_COHORTS` (12), `PNL_COHORTS` \
                (12), `PNL_UNRANKABLE` (2) and `TIER_COHORTS` (10) admit 36 labels between them, \
                each carrying the two wire numbers this row stores: 73 columns at one grading, and \
                129 once the pnl ladder is graded three ways (`Grading`'s variants; the size and \
                tier axes are ungraded), against a store whose widest kind — `chain` — has 16. \
                `crates/vike-ops/tests/venues/store_kind_gate.rs`'s \
                `every_row_matches_its_codec_field_list` compares [`StoreKind::columns`] VERBATIM \
                against the codec's field list, so a column-per-label schema would make every \
                taxonomy revision — one new rung, one retired bucket — a SCHEMA MIGRATION. The \
                long row keeps the label in the `cohort` column, so a taxonomy change writes rows \
                rather than columns. \
                ⚠ NOT grouped, and grouping is not the escape it looks like: \
                `crates/vike-data/src/store/series.rs`'s `SeriesId` makes `symbol` and `group` \
                ALTERNATIVES (exactly one is meaningful, and `symbol` is EMPTY when grouped), so a \
                grouped form RELOCATES the symbol dimension rather than adding one. Spending it on \
                the cohort label would leave the ASSET homeless — one read of `group=Whale` would \
                merge every asset's rows under that label. \
                ⚠ `grading` and `label_basis` are per-FETCH facts, and they are columns for the \
                reason the other five dimensions are: the three gradings produce SHAPE-IDENTICAL \
                rows over the same (venue, asset) series at the same `ts`, so without them a \
                re-graded fetch silently ALIASES a realized one — the same batch of hours, \
                overwriting nothing and distinguishable by nothing. The commit key carries both \
                for the same reason; `crates/vike-data/src/rec/cohort_rec.rs`'s `commit_key` is where \
                that argument is made against the code that builds it. \
                ⚠ NOT the same subject as `perp_metrics` below, despite both being called open \
                interest in conversation: this kind is a GRADED POSITIONING panel from a metrics \
                service (who is long, by cohort), while that one is the venue's own per-interval \
                context for a perp. \
                ⚠ ONE producer: `CohortRecorder` is the write-side entry point this series has, in \
                the shape `ChainRecorder` and `PropertiesRecorder` already use, and \
                `crates/vike-backfill/src/vikedata/ingest.rs`'s `backfill_cohort` is what feeds it \
                — the `data.vike.io` cohort-metrics collector, behind vike-backfill's `vikedata` \
                feature. ⚠ Its idempotency is therefore BATCH-level on the WINDOW, like every other \
                collector here: re-running one command is a no-op, two OVERLAPPING windows are two \
                keys and their shared hours land twice. \
                ⚠ THIS ROW AND `perp_metrics` ARE THE LAST TWO whose trait defaults still answer \
                `Ok(0)`/`Ok(vec![])` from a store that cannot hold the kind — the collision the \
                `exec_funding` row's verdict 6 closed, and the `chain` row's pair after it. A \
                DECLARED residual, not an oversight: \
                `crates/vike-data/src/store/hist.rs`'s `scan_cohort` carries the argument for why the \
                flip is its own decision, and \
                `crates/vike-data/src/test_support/stubs_tests.rs`'s \
                `the_last_two_kinds_still_answer_empty_rather_than_refusing` pins it.",
    },
    StoreKind {
        kind: StoreKindId::PerpMetrics,
        row: "vike_marketdata::PerpMetric",
        codec: "PerpMetricsCodec",
        write_verb: "append_perp_metrics",
        read_verb: "scan_perp_metrics",
        columns: &[
            ("ts", "i64"),
            ("premium", "f64_null"),
            ("open_interest", "f64_add"),
            ("funding_rate", "f64_add"),
            ("mark", "f64_add"),
        ],
        schema_meta: Some("vike.schema.perp_metrics"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the perp venue; symbol = the perp's store symbol, the one its price bars \
                   are kept under (`BTCUSDT.P`, `BTC`), so a rate and a price align by `ts` without \
                   a translation step — `crates/vike-backfill/src/funding_rate.rs`'s \
                   `backfill_funding_rate` passes its `symbol` argument through",
        commit_keys: &[
            // The funding collector (history) and the datahub's live funding recorder (through the same
            // ingest): `funding_rate`, `mark` and `premium`. The same template its funding BARS were
            // written under before decision 0328 (the `bar` row's note); commit keys are per series, so
            // the two never meet. Its premium-only rows of before carry `perp_metrics:…` keys, which no
            // code mints now.
            ck(
                "crates/vike-backfill/src/funding_rate.rs",
                "funding_rate:{venue}:{symbol}:{start_ms}-{end_ms}",
                "venue",
            ),
            // ⚠ A row keyed `funding-bars-convert:{venue}:{symbol}:{first_ms}-{last_ms}` stood HERE: the one
            // conversion of the old funding bars into these rows (decision 0328). It went with its producer once
            // the bars were converted and deleted and `Bar` lost its `funding` field (sdk-15): the rows it wrote
            // keep their keys, which no code mints now.
            // ⚠ THE SECOND PRODUCER, undeclared for months. `data.vike.io`'s hourly HL asset panel
            // is what filled the `open_interest` column this row's notes describe, and its key was
            // in no table anywhere — so the store held rows whose writer the layout authority did
            // not know about. `crates/vike-ops/tests/venues/store_kind_gate/reverse_direction.rs`'s
            // `every_caller_of_a_write_verb_is_a_declared_producer` is the check that now walks
            // from the call site back to here; this row is the first thing it found.
            StoreKindCommitKey {
                producer: "crates/vike-backfill/src/vikedata/panel.rs",
                template: "perp_panel:{exchange}:{asset}:{start_secs}-{end_secs}",
                source: "vikedata-panel",
                spender: Some("crates/vike-backfill/src/vikedata_backfill_cli.rs"),
            },
        ],
        notes: "⚠ THE HOME OF A PERP'S MARKET FACTS (decision 0328): the funding RATE, the price \
                it is valued at (`mark`), the funding premium and open interest, every column but \
                `ts` nullable. This note used to argue the opposite — the rate rode \
                `vike_marketdata::Bar::funding` under the `bar` row's `interval=funding` label, so a \
                copy here would be a second home — and the owner reversed it on 2026-12-15: `Bar` \
                carries prices only, so the rate's one home is here, beside the premium the same \
                venue response carries. The old funding bars were converted into these rows and \
                deleted. \
                ⚠ ONE PRODUCER PER FIELD, so a timestamp may hold one row PER PRODUCER: the funding \
                collector and the live recorder write `funding_rate`, `mark` and `premium`; the panel \
                writes `open_interest` alone (it wrote `premium` too until decision 0328). \
                ⚠ ONE `open_interest` PER HOUR: the panel writes none of the hours that hold open \
                interest already (`crates/vike-backfill/src/vikedata/panel.rs`'s `panel_rows_unheld`). A reader \
                takes each field from the row where it is set \
                (`crates/vike-data/src/perp_metrics_log.rs`'s `merged_by_ts`, `funding_rows`), and \
                rows are KEPT ALL — not one per key, as a bar's are — because two producers' rows at \
                one `ts` are two halves of one observation, not two copies. \
                ⚠ `funding_rate` and `mark` are ADDITIVE (`f64_add`, appended last), and `premium` \
                turned NULLABLE (`f64_null`): every part written before still decodes, its rate \
                and mark absent. \
                ⚠ `open_interest` has the panel for its history: `data.vike.io`'s \
                `/v1/hyperliquid/assets/hourly` serves hourly OI from its own HL node. The paragraph \
                below KEEPS its facts because they still hold for the VENUE'S OWN surface. \
                Hyperliquid publishes open interest only as a CURRENT snapshot — the \
                `POST /info {\"type\":\"metaAndAssetCtxs\"}` body and the `activeAssetCtx` \
                websocket channel — and its `/info` surface has no historical open-interest verb, \
                so no backfill can reconstruct a past value at any granularity. BINANCE is the \
                opposite case and the note exists so nobody re-derives it: its keyless REST \
                `GET /futures/data/openInterestHist` holds only ~30 rolling days (a `startTime` 31 \
                days back is refused with `code -1130`, measured), but its public archive at \
                `data.binance.vision` publishes a `metrics` dataset carrying \
                `sum_open_interest`/`sum_open_interest_value` at FIVE-MINUTE cadence back to \
                2020-09-01 for BTCUSDT — free, keyless, and read by nothing in this workspace \
                today. That is a different VENUE's open interest, so it is not a drop-in for a \
                Hyperliquid study; it is a live option rather than a dead end. \
                ⚠ Identity is the PATH only — no column repeats `venue` or `symbol`, unlike \
                `cohort` and `chain`, because this row carries no further dimension that has to be \
                stored anyway (the `funding` row's shape, not theirs). \
                ⚠ It is the SECOND of the last two kinds whose trait defaults still answer \
                `Ok(0)`/`Ok(vec![])` from a store that cannot hold them; the `cohort` row above \
                carries that declared residual and the argument for leaving it, and this sentence \
                exists so the rule is not written in only one of the pair.",
    },
    StoreKind {
        kind: StoreKindId::Text,
        row: "crate::text_log::TextRow",
        codec: "TextCodec",
        write_verb: "append_texts",
        read_verb: "scan_texts",
        columns: &[
            ("ts", "i64"),
            ("published_ms", "i64"),
            ("kind", "str"),
            ("source", "str"),
            ("source_id", "str"),
            ("subject", "str"),
            ("period", "str"),
            ("title", "str"),
            ("summary", "str"),
            ("body", "str"),
            ("url", "str"),
            ("market", "str"),
            ("tags", "str"),
            ("currency", "str"),
            ("impact", "str"),
            ("forecast", "str"),
            ("previous", "str"),
            ("actual", "str"),
            ("amends", "str"),
        ],
        schema_meta: Some("vike.schema.text"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the TEXT KIND (`news`, `economic_calendar`, `sec_10k`), which is ALSO \
                   the `kind` row column; symbol = the COLLECTOR that fetched the rows (`rss`, \
                   `forexfactory`), never the provider a row names, which is the `source` column — \
                   except an SEC filing, which EDGAR is read for per company, so its symbol is the \
                   company's ten-digit CIK (`crates/vike-backfill/src/sec_edgar/store.rs`'s \
                   `append_filing_day`). The `ts` column is the RECEIVED time, so a point-in-time \
                   read is a `ts` range (`crates/vike-data/src/text_log.rs`'s `TextRow` carries the \
                   two clocks)",
        commit_keys: &[
            ck(
                "crates/vike-datahub/src/tool_feeds/record.rs",
                "text:{kind}:{collector}:{received_ms}",
                "tool-feeds",
            ),
            ck(
                "crates/vike-backfill/src/sec_edgar/store.rs",
                "sec-filings:{kind}:{cik}:{day}",
                SEC_FILINGS_FORMAT,
            ),
            // A recorded polymarket token's market rules (`polymarket_rules`/`recorder`), one batch per
            // recorder tick with something new.
            ck(
                "crates/vike-datahub/src/recording/token_rules.rs",
                "market-rules-recorded:{now_ms}",
                "recorder",
            ),
            // The closed markets' archive (`polymarket_rules`/`archive`), one commit per settled UTC day of
            // market ends.
            ck(
                "crates/vike-backfill/src/market_rules.rs",
                "market-rules:{venue}:{day}",
                "market-rules",
            ),
            // One recurring series' closed markets (`polymarket_rules`/`btc-updown-5m`), one commit per settled UTC
            // day of window starts.
            ck(
                "crates/vike-backfill/src/market_rules.rs",
                "market-rules-series:{venue}:{series}:{day}",
                "market-rules",
            ),
        ],
        notes: "⚠ `ts` IS `received_ms`, never the source's publication time: a study that read a row \
                by `published_ms` would see an item before this box could have, and a source can \
                back-date. ⚠ FOUR producers. The datahub's text recorder, armed by the \
                `flags.record_texts` row and only on a process that compacts its store (one part per \
                new snapshot of a feed, a few hundred a day): `crates/vike-datahub/src/tool_feeds/record.rs`'s \
                `ToolFeedTextRecorder`. Its key names the snapshot's received time, so a snapshot \
                written twice is one batch, and its dedup (`TextRow::text_id`, `TextRow::revision`) \
                is the recorder's, never the store's: this store dedups by commit key and never by \
                row. The SEC filing import (`vike-trader data history import sec-filings <CIK>`), one \
                commit per company, kind and UTC day of EDGAR acceptance, whose received time IS the \
                acceptance time: EDGAR stamps it itself and no filing is public before it, so an \
                archived filing is received when it was accepted, unlike a feed item fetched late. \
                The polymarket recorder's market-rules writer, armed by the \
                `flags.record_market_rules` row \
                (`crates/vike-datahub/src/recording/token_rules.rs`'s `TokenRules`: the \
                `polymarket_rules`/`recorder` series, one batch per tick with a new or changed \
                market, its dedup its own as above). And the market-rules backfill \
                (`crates/vike-backfill/src/market_rules.rs`'s `backfill_market_rules_at`: the \
                `polymarket_rules`/`archive` series, one commit per settled UTC day of market ENDS; \
                or ONE recurring series' markets under its slug stem, `polymarket_rules`/`btc-updown-5m`, \
                one commit per settled UTC day of window STARTS), whose rules row per market is received \
                at the market's close. ⚠ Every string column is non-null and EMPTY where a kind has no such field (a \
                news item's `currency`); `tags` is one string, the tags joined by \
                `TEXT_TAG_SEPARATOR`. ⚠ The kind vocabulary is OPEN: `source_id`, `subject`, \
                `period`, `body` and `amends` are the columns a later kind fills (an SEC filing's \
                accession number, ticker, fiscal period, sections and the filing it amends), so a \
                new kind is a new `venue` word, never a schema change; a derived series (an NLP \
                score of a text) joins on `TextRow::text_id`, whose spelling is frozen.",
    },
    StoreKind {
        kind: StoreKindId::FinancialFact,
        row: "crate::sec_log::FinancialFactRow",
        codec: "FinancialFactCodec",
        write_verb: "append_financial_facts",
        read_verb: "scan_financial_facts",
        columns: &[
            ("ts", "i64"),
            ("cik", "str"),
            ("entity", "str"),
            ("taxonomy", "str"),
            ("concept", "str"),
            ("unit", "str"),
            ("period_start", "str"),
            ("period_end", "str"),
            ("value", "f64"),
            ("accession", "str"),
            ("fiscal_year", "str"),
            ("fiscal_period", "str"),
            ("form", "str"),
            ("frame", "str"),
        ],
        schema_meta: Some("vike.schema.financial_fact"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = `sec`; symbol = the reporting company's ten-digit CIK, which is ALSO the \
                   `cik` row column. The `ts` column is the instant the value became KNOWABLE, 22:00 \
                   New York time on its filing's date (`crates/vike-data/src/sec_log.rs`'s \
                   `FinancialFactRow`), so a point-in-time read is a `ts` range",
        commit_keys: &[ck(
            "crates/vike-backfill/src/sec_edgar/store.rs",
            "sec-companyfacts:{cik}:{day}",
            SEC_COMPANY_FACTS_FORMAT,
        )],
        notes: "⚠ ONE producer, the SEC `companyfacts` import (`vike-trader data history import \
                sec-companyfacts <CIK>`), one commit per company and UTC day of knowability. ⚠ `ts` \
                is NEVER the period the value describes (`period_end`), and never earlier than the \
                end of its filing's EDGAR day: the source states the filing DATE only. A value a \
                later filing restates is a LATER row with the same concept and period, so the last \
                row known at a time is the value known then. ⚠ Every string column is non-null and \
                EMPTY where the source gives nothing (an instant's `period_start`).",
    },
    StoreKind {
        kind: StoreKindId::InstitutionalHolding,
        row: "crate::sec_log::InstitutionalHoldingRow",
        codec: "InstitutionalHoldingCodec",
        write_verb: "append_institutional_holdings",
        read_verb: "scan_institutional_holdings",
        columns: &[
            ("ts", "i64"),
            ("accession", "str"),
            ("filer_cik", "str"),
            ("filer_name", "str"),
            ("period", "str"),
            ("submission_type", "str"),
            ("amendment_type", "str"),
            ("issuer", "str"),
            ("class_title", "str"),
            ("cusip", "str"),
            ("value_usd", "i64"),
            ("shares", "i64"),
            ("shares_type", "str"),
            ("put_call", "str"),
        ],
        schema_meta: Some("vike.schema.institutional_holding"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = `sec`; symbol = the FILING MANAGER's ten-digit CIK, which is ALSO the \
                   `filer_cik` row column: a 13F report is one manager's, so its holdings as of a \
                   time are one series read. The `ts` column is the instant the line became \
                   KNOWABLE, 22:00 New York time on its filing's date \
                   (`crates/vike-data/src/sec_log.rs`'s `InstitutionalHoldingRow`)",
        commit_keys: &[ck(
            "crates/vike-backfill/src/sec_edgar/store.rs",
            "sec-form13f:{filer}:{day}",
            SEC_FORM_13F_FORMAT,
        )],
        notes: "⚠ ONE producer, the SEC 13F data-set import (`vike-trader data history import sec-form13f \
                <data set>`), one commit per manager and UTC day of knowability. ⚠ Who holds ONE \
                security is a read of every manager's series: the series are per manager, by \
                design, because a single series of every manager's lines would make each read scan \
                millions of rows. ⚠ An amendment is rows of its own (`amendment_type` \
                `RESTATEMENT` replaces the period's report, `NEW HOLDINGS` adds to it); the reader \
                folds them. ⚠ `value_usd` is whole dollars for every row: reports filed before \
                2023-01-03 stated thousands and are multiplied out by the import.",
    },
    StoreKind {
        kind: StoreKindId::TextScore,
        row: "crate::text_score_log::TextScoreRow",
        codec: "TextScoreCodec",
        write_verb: "append_text_scores",
        read_verb: "scan_text_scores",
        columns: &[
            ("ts", "i64"),
            ("text_id", "str"),
            ("chunk", "i64"),
            ("scored_ms", "i64"),
            ("model", "str"),
            ("values", "str"),
        ],
        schema_meta: Some("vike.schema.text_score"),
        partition: StoreKindPartition::Symbol,
        grouped: false,
        tick_lane: false,
        identity: "venue = the TEXT KIND of the scored texts (`news`), the `kind=text` series' venue; \
                   symbol = the pinned MODEL NAME (`finbert`, `all-minilm-l6-v2`), with the exact \
                   `name@revision` in the `model` column. A row names its text by `text_id` \
                   (`TextRow::text_id`) and the text's chunk by `chunk` (its position in \
                   `vike_rag::chunk::chunk_texts`), and its `ts` is that text's RECEIVED time \
                   (`crates/vike-data/src/text_score_log.rs`'s `TextScoreRow`)",
        // The `text-scores` import of the files `vike-nlp score` writes, one key per UTC day.
        commit_keys: &[ck(
            "crates/vike-backfill/src/text_scores.rs",
            "text-scores:{text_kind}:{model}:{day}",
            "text-scores",
        )],
        notes: "⚠ `ts` IS the scored text's `received_ms`, never `scored_ms`: a pinned model reads \
                only the text, so its numbers were knowable the moment the text was held, and a \
                study joins them to `kind=text` on `(ts, text_id)` with one point-in-time \
                window for both. ⚠ `values` is one string of `f64`s in their shortest round-trip \
                form joined by `TEXT_SCORE_SEPARATOR`; what a position means is the MODEL's \
                (`finbert`: positive, negative, neutral). The numbers are computed host-side by \
                `vike-nlp` (a study cannot load a model) and written into day files; the ONE \
                writer is the datahub's `text-scores` import of those files \
                (`crates/vike-backfill/src/text_scores.rs`'s `ArchiveLaneTextScores`), which \
                parses and links no model.",
    },
];

// ---- provenance: reading a commit key back to the producer that built it -----------------------

/// **THE matcher.** Does `key` belong to the producer `prefix` names?
///
/// `starts_with`, and this is the ONE spelling of it in the store — the rule
/// `vike-store`'s `datafusion_hist::sources` `StoreSourcePolicy` already used for `rank_of`/`unranked`,
/// hoisted here so a source-precedence decision and a deletion cannot come to disagree about which
/// keys belong to a writer. That module is in the engine crate `vike-store`; this one is
/// dependency-free, so the shared answer lives at the layer both ends can reach.
///
/// ⚠ An EMPTY prefix matches every key, which is why [`commit_key_prefix`] refuses to produce one
/// and why [`PREFIXLESS_TEMPLATES`] exists. This function does not second-guess its caller: a
/// caller that has an empty prefix in hand has already made a mistake somewhere above.
pub fn key_matches_prefix(key: &str, prefix: &str) -> bool {
    key.starts_with(prefix)
}

/// The LITERAL text a `format!` template emits before its first interpolation — the namespace a
/// producer stamps on every key it writes. `None` when the template opens with a `{`, i.e. when the
/// producer stamps no namespace at all.
///
/// Pure text over [`StoreKindCommitKey::template`], which
/// `crates/vike-ops/tests/venues/store_kind_gate/shape.rs`'s `every_declared_commit_key_template_exists_in_its_producer`
/// already holds VERBATIM against the file that builds it. So the prefix is DERIVED from a checked
/// claim rather than typed a second time — which is the whole reason `--produced-by` accepts a
/// declared producer's path as well as a literal.
///
/// `None` rather than `Some("")` is load-bearing: an empty prefix matches EVERY key
/// ([`key_matches_prefix`]), so a classifier handed one would report every producer as the author
/// of every series. Returning the absence forces the caller to say what it wants to do about it.
pub fn commit_key_prefix(template: &str) -> Option<&str> {
    let head = match template.find('{') {
        Some(i) => &template[..i],
        None => template,
    };
    (!head.is_empty()).then_some(head)
}

/// The namespace every PROVISIONAL producer stamps (`dukascopy-provisional:`, `dukascopy-resample-provisional:`): a
/// window written before its data settled, which a later canonical commit supersedes.
const PROVISIONAL_PREFIX_TAIL: &str = "-provisional:";

/// Whether `key` was written by a PROVISIONAL producer: one of [`STORE_KINDS`]' declared templates whose
/// [`commit_key_prefix`] ends in `-provisional:`. Derived from the checked table, never typed a second time.
pub fn is_provisional_key(key: &str) -> bool {
    STORE_KINDS.iter().flat_map(|kind| kind.commit_keys).any(|ck| {
        commit_key_prefix(ck.template).is_some_and(|prefix| {
            prefix.ends_with(PROVISIONAL_PREFIX_TAIL) && key_matches_prefix(key, prefix)
        })
    })
}

/// The declared producers whose template opens with an interpolation and therefore has NO namespace
/// prefix — the classifier's blind spot, NAMED so another cannot appear silently.
///
/// Keys from these cannot be told from each other's, or from any other producer's, by prefix;
/// [`producers_for_key`] therefore reports them for no key at all, and a series holding only their
/// keys classifies as UNKNOWN. ⚠ **One exception since 2026-10-01: the venue-window template.** Its keys
/// have a shape no other producer's has, so [`venue_window_key_prefix`] recognises them field for field
/// and `producers_for_key` names the klines producer for them — and, since 2026-10-02, the same
/// holds for that window's EMPTY MARKER template (the window key plus [`EMPTY_MARKER_SUFFIX`]); the
/// other two stay blind. That is information rather than a refusal — the caller says so — but
/// it is a WEAKER answer than every other row gets, and the fix is to give those producers a
/// namespace (a change to the PRODUCERS, not to this table).
///
/// ⚠ **The `properties` row's `notes` has claimed since the table was written that there are TWO of
/// these; there were FOUR.** `the_prefixless_templates_are_exactly_the_declared_ones` is what found
/// the other two on the day it was written — a prose count in a table whose whole purpose is to stop
/// prose counts. ⚠ **One of the four LEFT on 2026-09-28**: `hyperliquid.rs`'s row (the
/// `funding_commit_key` template) went with `backfill_hyperliquid_funding`, its only caller,
/// deleted by docs/decisions/0094 — and the empty-day marker joined on 2026-10-02. So this constant
/// names them and NOTHING states how many;
/// both directions are checked, so another prefix-less template reddens rather than silently joining
/// the blind spot, and a template that GAINS a prefix reddens too rather than leaving a stale
/// exemption behind. (A third, the `eod_backfill` bin's `{}:{symbol}:{}y:{today}`, LEFT with its bin on
/// 2026-11-28.)
pub const PREFIXLESS_TEMPLATES: &[StoreKindCommitKey] = &[
    StoreKindCommitKey {
        producer: "crates/vike-backfill/src/klines.rs",
        template: "{venue}:{symbol}:{interval}:{start_ms}-{end_ms}",
        source: "venue",
        spender: None,
    },
    // ...and that window's empty marker, the same shape plus `:empty` — recognised by
    // `venue_window_key_prefix` exactly as its window is.
    StoreKindCommitKey {
        producer: "crates/vike-backfill/src/klines.rs",
        template: "{venue}:{symbol}:{interval}:{start_ms}-{end_ms}:empty",
        source: "venue",
        spender: None,
    },
    StoreKindCommitKey {
        producer: "crates/vike-data/src/rec/properties_rec.rs",
        template: "{venue}:{symbol}:{date}",
        source: "recorder",
        spender: None,
    },
];

/// The head of the declared venue-window template, as the row spells it — what
/// [`producers_for_key`] looks for to hand a recognised venue window key its producer, so no second
/// copy of the producer's path lives in this file.
const VENUE_WINDOW_TEMPLATE_HEAD: &str = "{venue}:{symbol}:{interval}:";

/// The suffix that makes a commit key a key-only EMPTY MARKER: `{window key}:empty` records that the
/// window was asked for and held no rows. It is spent with NO part and no row, by
/// `crates/vike-store/src/datafusion_hist/ingest.rs`'s `spend_keys_without_rows`, so it lives in the
/// manifest's orphan list rather than on a part.
///
/// ⚠ **A SUFFIX, never a prefix, and a separate key, never the window's own.** A prefix
/// (`empty:{…}`) would fail every `--produced-by` assertion over the series it sits in, because that
/// assertion is `starts_with` over EVERY key ([`key_matches_prefix`]). And spending the window's own
/// key would turn a wrong marker into a lock: the store answers `Ok(0)` to any append whose key is
/// spent, so rows the venue served later would be refused for good. A marker only stops a FETCH.
/// `docs/superpowers/specs/2026-10-02-oanda-empty-days-design.md` §3 carries both arguments.
///
/// One spelling, so the two readers that must agree on what a marker is can both reach it:
/// the repair plan (which reports a dropped marker as a NOTE, where a dropped v2 orphan is a LOSS)
/// and the key classifier.
pub const EMPTY_MARKER_SUFFIX: &str = ":empty";

/// The group prefix of a **venue window key** — `{venue}:{symbol}:{interval}:{start_ms}-{end_ms}`, the
/// shape `crates/vike-backfill/src/klines.rs`'s `commit_key` builds for every kline venue and the
/// chunked ingest builds once per UTC day — or `None` for every other key.
///
/// ⚠ **This exists because that template is one of the [`PREFIXLESS_TEMPLATES`], and the blind spot
/// it names has a measured cost.** A series written day by day (21 years of OANDA 5-second bars is
/// about 7,800 keys) listed EVERY key on its own line in `data history rm`'s plan, each tagged "no
/// declared producer builds a key with this prefix — this may be a producer that has been REMOVED",
/// which was false: the producer is declared. The template cannot name a prefix, but a KEY can be
/// recognised by shape — a field-for-field match, not a prefix: exactly four `:`-separated fields,
/// the first a [`vike_model::VENUES`] slug, the fourth two unsigned integers joined by `-`.
///
/// What it deliberately does NOT match, each pinned by a test: a three-field key (the
/// `{venue}:{symbol}:{date}` properties key), a key whose first field is no roster venue
/// (`funding_rate:…`, `panel_bars:…`, `eod`'s keys), a date-shaped last field (`2026-09-30` has two
/// `-`), and a symbol or interval that is empty. The shape is a CLASSIFIER and not an authority: a
/// foreign key that happens to look like this classifies as the klines producer's, which is the
/// same "evidence, not proof" an observed table already gives (see [`StoreKind::commit_keys`]).
///
/// The returned prefix is the key up to and including the third `:` — `oanda:EUR_USD:5s:` — and is
/// what folds a series' per-window keys into ONE counted group.
///
/// ⚠ **A window's EMPTY MARKER is the same shape plus one field** — `{window key}`
/// [`EMPTY_MARKER_SUFFIX`], i.e. a fifth field that is exactly `empty` — and returns the SAME prefix,
/// so a series' markers fold into its one group rather than each rendering as an undeclared
/// producer. Any other fifth field is still refused.
pub fn venue_window_key_prefix(key: &str) -> Option<&str> {
    let window_key = key.strip_suffix(EMPTY_MARKER_SUFFIX).unwrap_or(key);
    let mut fields = window_key.split(':');
    let (venue, symbol, interval, window) =
        (fields.next()?, fields.next()?, fields.next()?, fields.next()?);
    if fields.next().is_some() || symbol.is_empty() || interval.is_empty() {
        return None;
    }
    if !vike_model::VENUES.contains(&venue) {
        return None;
    }
    let (start, end) = window.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(start) || !digits(end) {
        return None;
    }
    Some(&key[..venue.len() + 1 + symbol.len() + 1 + interval.len() + 1])
}

/// Which DECLARED producers could have written `key`, as `(kind, producer)` pairs in table order.
///
/// EMPTY is the ordinary answer for a key whose producer has been REMOVED from the tree — the case
/// the 2026-09-07 the CI box cleanup was (`panel_bars:` / `panel_funding:` no longer exist anywhere), and
/// the reason `--produced-by` is not a membership check against this table. An empty result means
/// "no declared producer builds a key with this prefix", never "this key is illegitimate".
///
/// ⚠ [`StoreKind::commit_keys`] is OBSERVED and not exhaustive (its own doc says so), so a NON-empty
/// answer is evidence and an empty one is only the absence of it. And of the
/// [`PREFIXLESS_TEMPLATES`], only the venue-window template and its empty-marker twin can appear in
/// an answer, and only for a key [`venue_window_key_prefix`] recognises by shape — the marker
/// template for a key ending in [`EMPTY_MARKER_SUFFIX`], the window template for any other; the
/// other two never can, by construction.
pub fn producers_for_key(key: &str) -> Vec<(StoreKindId, &'static StoreKindCommitKey)> {
    let mut out = Vec::new();
    for k in STORE_KINDS {
        for ck in k.commit_keys {
            if let Some(prefix) = commit_key_prefix(ck.template)
                && key_matches_prefix(key, prefix)
            {
                out.push((k.kind, ck));
            }
        }
    }
    // The venue window key has no prefix a template can state; it is recognised by SHAPE. Two
    // declared templates share that head — the window's own key and its empty marker — and a key
    // names the ONE whose suffix it carries, so a marker is never reported as a day of rows.
    if venue_window_key_prefix(key).is_some() {
        let is_marker = key.ends_with(EMPTY_MARKER_SUFFIX);
        for k in STORE_KINDS {
            for ck in k.commit_keys {
                if ck.template.starts_with(VENUE_WINDOW_TEMPLATE_HEAD)
                    && ck.template.ends_with(EMPTY_MARKER_SUFFIX) == is_marker
                {
                    out.push((k.kind, ck));
                }
            }
        }
    }
    out
}

/// Every `source=` value this kind's DECLARED producers could write, in table order, deduped.
///
/// The set is the whole point rather than a convenience: a kind whose set has **one** member can
/// never hold two sources in a leaf, and a kind whose set has **two or more** is one whose history
/// has to be split before its producers can be scoped (the design's §14 stage 8, which is not
/// accepted — nothing here creates a `source=` leaf; `vike-store`'s `append_quotes_sourced` is the
/// one verb that does).
///
/// ⚠ It is derived from [`StoreKind::commit_keys`], which that field's own doc declares OBSERVED
/// rather than exhaustive. So a set of one is "no SECOND producer is declared", never "no second
/// producer exists" — and the check that narrows that gap is the reverse gate
/// (`crates/vike-ops/tests/venues/store_kind_gate/reverse_direction.rs`'s
/// `every_caller_of_a_write_verb_is_a_declared_producer`), which walks from call site to row.
pub fn sources_for_kind(kind: StoreKindId) -> Vec<&'static str> {
    let k = StoreKind::of(kind);
    let mut out: Vec<&'static str> = Vec::new();
    for ck in k.commit_keys {
        if !out.contains(&ck.source) {
            out.push(ck.source);
        }
    }
    out
}

/// The whole `source=` VOCABULARY, derived from every declared row and sorted.
///
/// Written down NOWHERE — not in this file's prose, not in the design's §8.3, which listed two
/// ClickHouse lanes that were deleted on 2026-09-20 under the owner's rule that data is fetched by
/// API or from the venue and never by reaching into ClickHouse. A roster restated beside its table
/// is the rot this crate's gates exist to end, so the answer is this call.
pub fn source_ids() -> Vec<&'static str> {
    let mut out: Vec<&'static str> =
        STORE_KINDS.iter().flat_map(|k| k.commit_keys.iter().map(|c| c.source)).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Which declared LANE wrote `key` — [`commit_key_prefix`] against every row, **LONGEST prefix
/// wins**.
///
/// Longest-wins is load-bearing, not tidiness. `pmxt:quote:` and `pmxt:trade:` are both `pmxt`, so
/// a shortest-wins or first-wins rule would agree with this one today and diverge the moment two
/// lanes ever share a namespace — which has happened in this table before: the design's own §8.2
/// argues the case from `clickhouse:quote:` vs `clickhouse:spot:`, two DIFFERENT sources under one
/// namespace, where only the second segment told them apart. Those two rows are gone; the rule they
/// argued for is kept, because the next shared namespace costs nothing to survive and a silent
/// mis-attribution costs a wrong split.
///
/// `None` has THREE causes and they are not interchangeable, which is why this returns an option
/// rather than a fallback string: the key belongs to a producer that has been REMOVED from the tree
/// (the ordinary case — `panel_bars:` is nobody's), or to a producer that was never declared, or to
/// one of the [`PREFIXLESS_TEMPLATES`] whose keys carry no namespace to match. A caller that needs
/// to tell them apart asks [`producers_for_key`] as well.
pub fn source_for_key(key: &str) -> Option<&'static str> {
    let mut best: Option<(&'static str, usize)> = None;
    for k in STORE_KINDS {
        for ck in k.commit_keys {
            let Some(prefix) = commit_key_prefix(ck.template) else { continue };
            if !key_matches_prefix(key, prefix) {
                continue;
            }
            if best.is_none_or(|(_, len)| prefix.len() > len) {
                best = Some((ck.source, prefix.len()));
            }
        }
    }
    best.map(|(s, _)| s)
}

/// The prefix a `--produced-by` SPELLING resolves to: either a declared producer's repo-relative
/// PATH (whose prefix is derived from its templates) or a literal prefix, taken verbatim.
///
/// Two spellings and no third, and the literal one is the case the feature exists for — a producer
/// that has been DELETED from the tree has no row here to name, and a check that required one would
/// refuse exactly the cleanup this is built to serve.
///
/// A path that names a declared producer whose templates ALL lack a prefix resolves to `Err`: there
/// is no prefix to derive, and deriving `""` would assert nothing while looking like an assertion.
/// A path-shaped string naming no declared producer is also `Err` — it is a typo, and reading it as
/// a literal prefix would silently match nothing and delete nothing while reporting success.
///
/// ⚠ **A BLANK spelling is `Err` too, and it is the dangerous one.** The prefix-less-producer arm
/// below has always refused the DERIVED empty prefix ("an empty prefix matches every key"); the
/// LITERAL branch bypassed that argument entirely and returned `Ok("")`, because `""` contains no
/// `/`. What an empty prefix then does downstream is not "match nothing" but the opposite:
/// [`key_matches_prefix`] is `starts_with`, so every commit key satisfies it,
/// `crates/vike-data/src/store/removal.rs`'s `RemovalPlan::verdict` finds no foreign key in any series,
/// and the whole provenance assertion passes VACUOUSLY. Worse, it is `Some` rather than `None`, so
/// `crates/vike-datahub/src/datahub_cli/store_cmd.rs`'s `run_rm_series` sweep gate — the one
/// that REQUIRES provenance before a wildcard delete — sees a value and stands down. Two guards
/// fall to one blank token, on an IRREVERSIBLE verb.
///
/// It is reachable from a script, not only from a typo: `--produced-by="$PREFIX"` with `PREFIX`
/// unset collapses to `--produced-by=`, and `--produced-by "$PREFIX"` to `--produced-by ""`. The
/// spaced form has always reached here; the inline one became reachable when
/// `vike_utility::argv::arg` learned the `=` spelling — which is why refusing it belongs HERE,
/// at the one site every caller of this resolver passes through, rather than at one CLI arm.
pub fn resolve_produced_by(spelling: &str) -> Result<String, String> {
    if spelling.trim().is_empty() {
        return Err(format!(
            "--produced-by {spelling:?} is BLANK, so there is nothing to assert against — an empty \
             prefix matches every key, which makes the provenance check pass for every series \
             while looking like an assertion, and satisfies the rule that REQUIRES one before a \
             wildcard delete. Pass a literal prefix instead, or omit the flag."
        ));
    }
    if !spelling.contains('/') {
        return Ok(spelling.to_string());
    }
    let mut prefixes: Vec<&str> = Vec::new();
    let mut named = false;
    for k in STORE_KINDS {
        for ck in k.commit_keys {
            if ck.producer == spelling {
                named = true;
                if let Some(p) = commit_key_prefix(ck.template)
                    && !prefixes.contains(&p)
                {
                    prefixes.push(p);
                }
            }
        }
    }
    if !named {
        return Err(format!(
            "--produced-by {spelling:?} looks like a producer path but no row in STORE_KINDS \
             declares it. Pass the commit-key PREFIX literally (e.g. `panel_bars:`) if the \
             producer no longer exists in this tree."
        ));
    }
    match prefixes.as_slice() {
        [] => Err(format!(
            "--produced-by {spelling:?} names a declared producer whose commit-key template \
             carries NO namespace prefix, so there is nothing to assert against — an empty prefix \
             matches every key. Pass a literal prefix instead."
        )),
        [one] => Ok((*one).to_string()),
        many => Err(format!(
            "--produced-by {spelling:?} names a producer with {} different commit-key prefixes \
             ({}). Pass the one you mean literally.",
            many.len(),
            many.join(", ")
        )),
    }
}

#[path = "store_kind_tests.rs"]
#[cfg(test)]
mod store_kind_tests;
