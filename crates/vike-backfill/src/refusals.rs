//! The refusals the operator backfill bins (`src/bin/*.rs`) and their shared harness ([`crate::cli`])
//! print to a person, declared once (`vike_errors::error_enum!`, decision 0301): each variant
//! carries its ONE text and its id. [`RefusalBackfillVikedata`], the second table, is the `vikedata`
//! library lanes' own, kept here because this module compiles in every feature set.
//!
//! The site that refuses builds the variant and prints `.rendered()` (`error [<id>]: <text>`, the id a
//! person looks up in the release's `refusals.json`), after the bin's own `<bin>: ` prefix where it
//! prints one and before a ` (see --help)` pointer where it gives one: neither is part of a text. Code
//! and tests decide on the variant, never on its words.
//!
//! An id is `backfill.<bin>.<flag>.<words>` for one bin's own argument rule, and
//! `backfill.<family>.<words>` for a failure several bins report (a store that will not open, the
//! credential store, the settings database's address rows): ONE id per family, its cause a field.
//! Words another crate owns (a collector's [`crate::CollectError`], `vike_secrets`' and `vike_venues`'
//! refusals) ride unchanged as a field of the bin's line. Only-logged lines (`tracing`), the
//! bench-fixture loader `ingest_bench_bars` and clap's own usage errors are not here. An id is
//! published, so it stays when the text is reworded.

use vike_secrets::{CredentialScopeError, CredentialUndeclaredKey};
use vike_venues::venue_urls::UrlRefusal;

vike_errors::error_enum! {
    /// A refusal a backfill bin prints to a person: this module's doc.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBackfillBin with ids RefusalBackfillBinId {
        // ---- the shared harness (`crate::cli`) and the families several bins report ----
        /// A `crate::cli::RETIRED_VARIABLES` name is set; `set` names each with its replacement.
        RetiredVariables { set: String }
            => "backfill.env.retired_variables":
               "refusing to start — decision 0111 retired these process variables, and a set one would be \
                ignored in silence:\n{set}\nUnset them and run again. Nothing was read and nothing was written.",
        /// The settings database exists and would not read its `venue_url` rows.
        AddressRowsUnreadable { why: String }
            => "backfill.address.settings_unreadable":
               "the settings database would not read its address rows: {why}",
        /// The vendor's `live` `history` `rest` address row answered no address.
        AddressRefused { why: UrlRefusal }
            => "backfill.address.refused":
               "{why}",
        /// `$VIKE_NO_LIVE_KEYS` holds a word other than `true`/`false`, so no credential store opened.
        CredentialScope { why: CredentialScopeError }
            => "backfill.credentials.scope_refused":
               "{why}",
        /// The bin asked for a credential its own scope never declared: a defect in the bin.
        CredentialUndeclared { key: CredentialUndeclaredKey }
            => "backfill.credentials.undeclared":
               "credential scope defect: {key}",
        /// The hist store at `root` would not open.
        StoreOpenFailed { root: String, why: String }
            => "backfill.store.open_failed":
               "open store {root}: {why}",
        /// `--symbols` named no symbol.
        SymbolsEmpty
            => "backfill.symbols.empty":
               "--symbols produced no entries",
        /// The vendor collector's fetch-and-ingest failed.
        RunFailed { why: String }
            => "backfill.run.failed":
               "backfill failed: {why}",
        /// The owned scratch directory under `<project>/tmp` cannot be created.
        ScratchDirFailed { why: String }
            => "backfill.scratch.create_failed":
               "create scratch dir: {why}",
        /// The system clock reads before 1970.
        ClockBeforeEpoch { why: String }
            => "backfill.clock.before_epoch":
               "system clock is before the unix epoch: {why}",

        // (The `databento_backfill`, `tardis_backfill` and `eod_backfill` refusals stood here and are RETIRED with
        // their bins, 2026-11-28: the vendors are the datahub's rows, `crate::provider_market`'s refusals.)

        // (The three `exec_trade_backfill` refusals stood here and are RETIRED with their bin, 2026-11-28: the
        // export is the datahub's `ImportExecFills` verb, `crate::execution_import`'s refusals.)

        // (The `events_api_backfill` refusals stood here, and the day-range and tokens-file families only it reported:
        // RETIRED with the bin, 2026-11-28, the datahub's `vike-events` vendor row, `crate::provider_market`'s refusals.)

        // (The twelve `vike_archive_backfill` refusals stood here and are RETIRED with their bin, 2026-11-28: the
        // archive is the datahub's `vike-archive` vendor row, `crate::provider_market`'s refusals.)

        // ---- vikedata_backfill ----
        /// `--days` with `--start`/`--end`.
        VikedataDaysWithRange
            => "backfill.vikedata.days.with_range":
               "--days and --start/--end are two different run shapes; pass one",
        /// A `--days` that is not a whole number.
        VikedataDaysNotANumber { days: String }
            => "backfill.vikedata.days.not_a_number":
               "--days '{days}' is not a whole number",
        /// `--days 0`.
        VikedataDaysZero
            => "backfill.vikedata.days.zero":
               "--days must be at least 1",
        /// A `--start` that is not a window boundary.
        VikedataStartNotADate { start: String }
            => "backfill.vikedata.start.not_a_date":
               "--start '{start}' is not a date",
        /// An `--end` that is not a window boundary.
        VikedataEndNotADate { end: String }
            => "backfill.vikedata.end.not_a_date":
               "--end '{end}' is not a date",
        /// The cohort window refused the `--start`/`--end` pair (its words are the collector's).
        VikedataWindowRefused { why: String }
            => "backfill.vikedata.window.refused":
               "{why}",
        /// `--start` without `--end`.
        VikedataStartNeedsEnd
            => "backfill.vikedata.start.needs_end":
               "--start needs --end",
        /// `--end` without `--start`.
        VikedataEndNeedsStart
            => "backfill.vikedata.end.needs_start":
               "--end needs --start",
        /// No run shape at all.
        VikedataNoRunShape
            => "backfill.vikedata.no_run_shape":
               "pass --schedule, or --days N, or --start DATE --end DATE",
        /// `--catch-up` without `--schedule`.
        VikedataCatchUpNeedsSchedule
            => "backfill.vikedata.catch_up.needs_schedule":
               "--catch-up is the SCHEDULED shape's look-back; it needs --schedule. A \
                manual run names its own window with --days or --start/--end.",
        /// An `--axis` that names no ladder axis.
        VikedataAxisUnknown { axis: String }
            => "backfill.vikedata.axis.unknown":
               "unknown --axis '{axis}': size|pnl|tier",
        /// A `--grading` that names no grading.
        VikedataGradingUnknown { grading: String }
            => "backfill.vikedata.grading.unknown":
               "unknown --grading '{grading}': realized|unrealized",
        /// `--schedule` with a typed window boundary (`--days`, `--start` or `--end`): the timer's safety.
        VikedataScheduleWithBoundary { flag: &'static str }
            => "backfill.vikedata.schedule.with_boundary":
               "--schedule and {flag} are two different run shapes; pass one. --schedule derives \
                whole COMPLETE UTC days off a fixed grid precisely so no boundary is typed — a \
                typed one slides with the clock, and two firings over overlapping hours are two \
                commit keys, so the shared hours land TWICE.",
        /// `--schedule` with `--axis` or `--grading`: the polled ladder set is the settings rows'.
        VikedataScheduleWithLadder { flag: &'static str }
            => "backfill.vikedata.schedule.with_ladder":
               "--schedule polls the ladders the config.vikedata_hl_cohorts row names, so {flag} has \
                no meaning here: a schedule that retyped one would be a second copy of that row. \
                Write the row (`vike-trader config set config.vikedata_hl_cohorts …`), or use \
                --asset/--axis/--grading with --start/--end for an ad-hoc read.",
        /// A `--catch-up` that is not a whole number; `max` is the look-back ceiling.
        VikedataCatchUpNotANumber { catch_up: String, max: u32 }
            => "backfill.vikedata.catch_up.not_a_number":
               "--catch-up '{catch_up}' is not a whole number (1..={max} days of look-back)",
        /// The schedule refused the `--catch-up` (its words are the collector's).
        VikedataScheduleRefused { why: String }
            => "backfill.vikedata.schedule.refused":
               "{why}",
        /// `--panel` with a ladder or schedule flag.
        VikedataPanelWithLadder
            => "backfill.vikedata.panel.with_ladder":
               "--panel takes only --start/--end — it fetches no ladder and may not ride the schedule",
        /// `--panel` without both `--start` and `--end`.
        VikedataPanelNeedsRange
            => "backfill.vikedata.panel.needs_range":
               "--panel needs --start and --end",
        /// A `--panel` boundary that is neither a date nor unix seconds.
        VikedataPanelNotADate
            => "backfill.vikedata.panel.not_a_date":
               "--start/--end must be dates or unix seconds",
        /// A `--panel` window whose end is not after its start.
        VikedataPanelEndNotAfterStart
            => "backfill.vikedata.panel.end_not_after_start":
               "--end must be after --start",
        /// The cohort API key is not in the credential store: absent is a refusal, never a fallback.
        VikedataApiKeyMissing { key: &'static str }
            => "backfill.vikedata.api_key.missing":
               "{key} is not in the credential store, so this run is REFUSED. An \
                unauthenticated fetch 403s part-way through the window and would store a partial \
                batch under a commit key claiming the whole one.",
        /// No kept instrument row of `exchange` is listed as `--asset`, so the series a panel or a cohort run writes
        /// is unknown (decision 0290: the store files a series under the instrument's one name, never the coin).
        VikedataAssetUnnamed { exchange: String, asset: String }
            => "backfill.vikedata.asset.unnamed":
               "{exchange}/{asset}: this project's kept instrument list of {exchange} has no row listed as \
                `{asset}`, so the series to write is unknown; refresh it (`vike-trader data catalog refresh --venue \
                {exchange}`) and run again. Nothing was fetched and nothing was written.",
        /// The settings rows a scheduled run polls could not be read (an unreadable store, an illegal row).
        VikedataSettingsUnread { why: String }
            => "backfill.vikedata.settings.unread":
               "the config.vikedata_hl_* rows could not be read, so this run polls nothing: {why}",
        /// A `config.vikedata_hl_*` row names an item this run cannot honour.
        VikedataRowRefused { key: &'static str, why: String }
            => "backfill.vikedata.row.refused":
               "config.{key}: {why}. Nothing was fetched; correct the row with `vike-trader config set \
                config.{key} …`.",
        /// One coin's bars or funding over the run's span failed; the other fetches still run.
        VikedataSeriesFailed { what: String, start: i64, end: i64, why: String }
            => "backfill.vikedata.series.failed":
               "backfill failed: {what} window=[{start}, {end}] (epoch ms): {why}",
        /// The hourly asset panel fetch failed.
        VikedataPanelFetchFailed { exchange: String, asset: String, why: String }
            => "backfill.vikedata.panel.fetch_failed":
               "panel fetch {exchange}/{asset}: {why}",
        /// The store refused the panel's rows.
        VikedataPanelAppendFailed { exchange: String, asset: String, why: String }
            => "backfill.vikedata.panel.append_failed":
               "append perp_metrics {exchange}/{asset}: {why}",
        /// One ladder's window failed; the other ladders still run.
        VikedataLadderFailed { ladder: String, start: i64, end: i64, why: String }
            => "backfill.vikedata.ladder.failed":
               "backfill failed: ladder={ladder} window=[{start}, {end}]: {why}",
    }
}

vike_errors::error_enum! {
    /// A `data.vike.io` bar, funding or refill run of the `vikedata` library (its `ohlcv`, `funding` and `schedule`
    /// modules) refused or failed, travelling in a `crate::CollectError` as `carried()`. Declared HERE, outside the
    /// `vikedata` feature, so the workspace's refusal catalog (`crates/vike-backend/tests/refusal_catalog.rs`) can
    /// name it from a build that does not compile the lane.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBackfillVikedata with ids RefusalBackfillVikedataId {
        /// A response body that is not the shape the lane reads.
        DecodeFailed { url: String, why: String }
            => "backfill.vikedata.decode.failed":
               "vikedata: decode {url}: {why}",
        /// A candle the wire should not send: off the step's grid, outside the window, out of order, or a price
        /// that is no positive number. Each means the response changed shape.
        CandleRefused { url: String, ts: i64, why: &'static str }
            => "backfill.vikedata.candle.refused":
               "vikedata {url}: the candle at {ts} {why}; nothing was written",
        /// A settled rate that is not a finite number.
        RateNotANumber { url: String, ts: i64 }
            => "backfill.vikedata.rate.not_a_number":
               "vikedata {url}: the rate at {ts} is not a number; nothing was written",
        /// A window that took more pages than its ceiling: never a short window written as a whole one.
        PagesExceeded { url: String, pages: usize }
            => "backfill.vikedata.pages.exceeded":
               "vikedata {url}: the window took more than {pages} pages; nothing was written. Fetch a shorter span.",
        /// A bar interval the store cannot measure, refused before any request.
        IntervalUnmeasured { interval: String }
            => "backfill.vikedata.interval.unmeasured":
               "vikedata: interval `{interval}` is no bar step this store measures (a count and one of s/m/h/d, as \
                `1m`, `1h`, `4h`); nothing was fetched",
        /// A bar window that answered no candle at all: the vendor's answer to a coin it does not know.
        NoCandle { url: String }
            => "backfill.vikedata.bars.none":
               "vikedata {url}: no candle at all in the window. The vendor answers a coin it does not know (`KBONK` \
                for `kBONK`: the name is case-sensitive) with an empty page; nothing was written",
        /// A funding window that answered no settled rate of the coin.
        NoSettledRate { url: String, coin: String }
            => "backfill.vikedata.funding.none":
               "vikedata {url}: no settled rate of {coin} in the window; nothing was written",
        /// `--until` names the UTC day the clock is still in, or a later one.
        UntilNotComplete { newest: String }
            => "backfill.vikedata.until.not_complete":
               "vikedata: --until reaches the UTC day the clock is still in; the newest day a run may fetch is \
                {newest}",
        /// `--since` names a day after the last day the run would fetch.
        SinceAfterLast
            => "backfill.vikedata.since.after_last":
               "vikedata: --since is after the last day this run would fetch",
    }
}
