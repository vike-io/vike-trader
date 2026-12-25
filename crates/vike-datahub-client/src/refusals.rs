//! The datahub's refusals, declared once (`vike_errors::error_enum!`) in the crate the daemon and every reader of
//! its wire link, and sent as the refusal frame (`vike_hub_protocol::refusal::HubRefusal`,
//! [`crate::proto::Response::Refused`]) to a client that said it reads one: the ones a client DECIDES on (the
//! strategy lane's cap) and the ones a person READS, the answers of the history reads, the archive import and
//! download, the CSV upload and the series delete (refusal step 3).
//!
//! A string-returning verb of [`crate::DatahubClient`] shows a frame as [`shown`] (`error [<id>]: <text>`); a verb
//! that decides on one reads its id with [`RefusalDatahubId::from_word`]. A store failure is ONE id per kind of
//! [`vike_data::HistoryStoreError`] (`impl From<&HistoryStoreError>`), the store's words a field (a data rule's
//! refusal carried whole, its frame under the rule's own id). A refusal the
//! datahub answers without an id is still `Response::Error`.

use std::io;

use vike_data::HistoryStoreError;
use vike_hub_protocol::refusal::HubRefusal;
use vike_market_stream::opener::StreamOpenCapped;

vike_errors::error_enum! {
    /// A datahub refusal: this module's doc.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDatahub with ids RefusalDatahubId {
        /// `StrategyOpen` met the strategy lane's connection cap (`crates/vike-datahub/src/strat/mod.rs`'s
        /// `StrategyLane::open_session`): a CAP, which only an operator mends. The tradehub reads it as such
        /// (`vike_data::DataClientError::Cap` on every subscribe of that lane) and never restarts on it.
        StrategyLaneFull { cap: usize } => "datahub.strategy_lane.full":
            "strategy lane: already serving {cap} streams (the lane's connection cap): raise the cap or close a \
             stream",
        // ---- the store answered a failure (`impl From<&HistoryStoreError>`), one id per kind ----
        /// A `HistoryStoreError::Query`: the query or a decode failed.
        StoreQuery { why: String } => "datahub.store.query": "hist query: {why}",
        /// A `HistoryStoreError::Io`: the filesystem or a manifest failed.
        StoreIo { why: String } => "datahub.store.io": "hist io: {why}",
        /// A `HistoryStoreError::Unsupported`: this store does not serve the kind asked for.
        StoreUnsupported { why: String } => "datahub.store.unsupported": "hist unsupported: {why}",
        /// A `HistoryStoreError::SupersedeRefused`: worded as a query failure, its own id.
        StoreSupersedeRefused { why: String } => "datahub.store.supersede_refused": "hist query: {why}",
        /// A `HistoryStoreError::Rule`: a connection's data rule refused the read, its frame under the rule's own id.
        StoreRule { refusal: vike_model::RefusalDataRule } => carries refusal, "datahub.store.rule":
            "hist query: {refusal}",
        // ---- a client's connection that reads one market (`crate::DatahubClient::set_market`), refused locally ----
        /// The server does not advertise `crate::proto::FEATURE_MARKET_READS`, which would ignore the field.
        MarketReadsNotOffered { market: String } => "datahub.market_reads.not_offered":
            "this datahub reads no market's series (it does not advertise `market_reads`), so a read of \
             `market={market}` was not sent: it would answer the series that names no market. Upgrade the data \
             daemon this client dials",
        /// A request other than the four market reads, on a connection that reads one market.
        MarketReadOtherVerb { verb: &'static str, market: String } => "datahub.market_reads.other_verb":
            "{verb} names no market, and this connection reads `market={market}` alone (its bar and tick \
             reads), so it was not sent",
        // ---- a trade-count bar run's first ordinal (`Request::TradeOrdinal`, decision 0315) ----
        /// The server does not advertise `crate::proto::FEATURE_TRADE_ORDINAL`: it predates the verb.
        TradeOrdinalNotOffered => "datahub.trade_ordinal.not_offered":
            "this datahub cannot count a series' trades (it does not advertise `trade_ordinal`), so a trade-count \
             bar run (`<n>t`) cannot be numbered: upgrade the data daemon this client dials",
        /// This datahub's maintenance prunes `kind=trade` (`config.recorder_retention_days_by_kind` or the recording
        /// profile's `[maintenance].retention_days`): a pruned day moves the count's origin and every ordinal after it.
        TradeCountPruned { days: u32 } => "datahub.trade_ordinal.trades_pruned":
            "this datahub's maintenance deletes stored trades older than {days} days, so a trade-count bar (`<n>t`) \
             has no fixed origin: each pruned day would move every bar after it. Count bars need a store that keeps \
             its recorded trades (no `trade` retention on this box)",
        // ---- a symbol's dated properties over a range (`Request::ScanProperties`), refused locally ----
        /// The server does not advertise `crate::proto::FEATURE_SCAN_PROPERTIES`: it predates the verb. A backtest
        /// reads it as "ask day by day" (`crates/vike-backtest/src/run/dispatch.rs`'s `dated_ticks`).
        ScanPropertiesNotOffered => "datahub.scan_properties.not_offered":
            "this datahub cannot scan a symbol's dated properties (it does not advertise `scan_properties`), so the \
             scan was not sent: upgrade the data daemon this client dials",
        // ---- a strategy's live trade-count bars (`crates/vike-datahub/src/strat/count_bars.rs`, decision 0315) ----
        /// The strategy lane was asked a `<n>t` key whose trades this datahub's recorder does not record (no recorder
        /// runs, it holds no trades of the pair, or the key is on a test network): the fold counts the recorder's
        /// rows only, the rows a backtest reads.
        CountBarsNotRecorded { venue: String, symbol: String } => "datahub.count_bars.not_recorded":
            "this datahub does not record the trades of ({venue:?}, {symbol:?}), so it cannot fold them into \
             trade-count bars (`<n>t`): count bars are folded from the trades this box records, the rows a backtest \
             reads. Record the pair's trades on this box and subscribe again",
        /// The pair's store holds no live-recorded trade yet, so its count has no origin (decision 0315).
        CountBarsNoLiveTape { venue: String, symbol: String } => "datahub.count_bars.no_live_tape":
            "({venue:?}, {symbol:?}) has no live-recorded trade in this datahub's store yet, so its trade count has \
             no origin and a trade-count bar (`<n>t`) cannot be numbered: the recorder's first flush of its trades \
             gives it one",
        // ---- the history reads (`crates/vike-datahub/src/server/range_reads.rs`'s `range_rows`) ----
        /// A range read with no `limit` over more rows than one reply carries. `range` is `[<start>, <end>]`, each
        /// end its epoch-ms or `open` (one field, so the refusal stays under clippy's `result_large_err` bound).
        RangeOverCeiling {
            verb: &'static str,
            series: String,
            range: String,
            ceiling: usize,
            unit: &'static str,
            ceiling_name: &'static str,
        } => "datahub.history.range.over_ceiling":
            "{verb} {series} over {range} holds more than {ceiling} {unit} ({ceiling_name}, the most one \
             reply can carry) and this request sent no `limit`, so it is refused and the rest of the range was not \
             read. Send a `limit` and start each next request at the last `ts` + 1 of the reply before it \
             (`HistoryStoreDatahub` pages that way), or narrow the range.",
        /// A range read with no `limit` whose rows are under their ceiling and whose JSON passes the frame.
        RangeOverFrame {
            verb: &'static str,
            series: String,
            range: String,
            unit: &'static str,
            frame_bytes: usize,
            ceiling_name: &'static str,
        } => "datahub.history.range.over_frame":
            "{verb} {series} over {range} is more than one reply can carry: its {unit} pass MAX_FRAME_LEN \
             ({frame_bytes} bytes) of JSON although they number no more than {ceiling_name}, and this request sent \
             no `limit`, so it is refused rather than sent to fail at the frame. Send a `limit` and start each next \
             request at the last `ts` + 1 of the reply before it (`HistoryStoreDatahub` pages that way), or narrow \
             the range.",
        /// A page whose FIRST timestamp's rows alone pass the frame, answered in place of an empty page.
        FirstTimestampOverFrame { verb: &'static str, series: String, unit: &'static str, ts: i64, frame_bytes: usize }
            => "datahub.history.timestamp.over_frame":
            "{verb} {series}: the {unit} at ts {ts} alone pass MAX_FRAME_LEN ({frame_bytes} bytes), so no page can \
             carry them; none is sent, because an empty page would read as the end of the range. This range cannot \
             be read past ts {ts} over this wire.",
        // ---- a bar read resampled (`crates/vike-datahub/src/server/bar_resample.rs`'s `resampled_bars`) ----
        /// A resampled read that sent a `limit`.
        ResampleWithLimit { to: String } => "datahub.history.resample.limit":
            "LoadBars resampled to {to} is answered whole, in one reply: send no `limit`, and narrow the range \
             instead.",
        /// A resampled read with an open end.
        ResampleOpenRange { to: String } => "datahub.history.resample.open_range":
            "LoadBars resampled to {to} must name both ends of its range, so the windows it answers can be counted \
             before anything is read.",
        /// A resample from or to an interval with no measurable width.
        ResampleUnmeasurable { interval: String, to: String } => "datahub.history.resample.unmeasurable":
            "LoadBars cannot resample {interval} to {to}: an interval it cannot measure.",
        /// A resample to a target that is not a whole multiple of the stored interval.
        ResampleNotAMultiple { interval: String, to: String } => "datahub.history.resample.not_a_multiple":
            "LoadBars cannot resample {interval} to {to}: the target must be a whole multiple of the stored \
             interval, so every stored bar falls in one window.",
        /// A resampled range touching more windows than one reply carries.
        ResampleOverWindows { to: String, start: i64, end: i64, windows: i64, ceiling: usize }
            => "datahub.history.resample.over_windows":
            "LoadBars resampled to {to} over [{start}, {end}] touches {windows} windows, more than \
             RESAMPLED_BARS_CEILING ({ceiling}), the most one reply carries. Resample to a coarser interval, or \
             narrow the range.",
        /// A resampled range that reads more stored bars than the scan ceiling.
        ResampleOverScan { interval: String, to: String, start: i64, end: i64, scan_ceiling: usize }
            => "datahub.history.resample.over_scan":
            "LoadBars of {interval} resampled to {to} over [{start}, {end}] reads more than RESAMPLE_SCAN_CEILING \
             ({scan_ceiling}) stored bars, so it was stopped. Narrow the range, or resample a coarser stored \
             interval.",
        /// `HistoryChannels` could not read the store's inventory.
        HistoryChannelsInventory { why: String } => "datahub.history.channels.inventory":
            "HistoryChannels: the store's inventory: {why}",
        // ---- the archive import (`crates/vike-datahub/src/import/mod.rs`'s `import_archive_verb`) ----
        /// A server with no import lane. ⚠ It must keep naming the capability and saying nothing was read
        /// (`crates/vike-datahub-client/tests/archive_import_negotiation.rs` pins both), and name no SCOPE: a
        /// key-less server is not refusing on scope grounds.
        ImportNoLane => "datahub.import.no_lane":
            "ImportArchive: this datahub mounts no archive import lane, so the `archive_import` capability is \
             absent from its Welcome.features. Nothing was read and nothing was written. Its startup log says why: \
             either it has no project directory above it (so no imports root, <project>/market_data/imports), or it \
             was built without `--features backfill-serve`, which carries the format registry.",
        /// The request failed the shared validator (`crate::archive::validate_import_spec`).
        ImportSpecRefused { why: String } => "datahub.import.spec_refused": "ImportArchive: {why}",
        /// The request named a format this datahub does not register; the format is the client's and is not echoed.
        ImportFormatUnknown { registered: String } => "datahub.import.format.unknown":
            "ImportArchive: this datahub registers no archive format by that name. It registers [{registered}]. \
             Nothing was read and nothing was written.",
        /// The format refused the dataset.
        ImportDatasetRefused { format: &'static str, why: String } => "datahub.import.dataset.refused":
            "ImportArchive {format}: {why} Nothing was read and nothing was written.",
        /// A format that writes a user's file, asked with no target series. It names the CLI's flags, `--lane` the
        /// whole `user-<label>` lane (`--label` is retired, `cli.data.label.retired`).
        ImportTargetMissing { format: &'static str } => "datahub.import.target.missing":
            "ImportArchive {format}: this format writes a user's file, whose series its rows cannot name: give the \
             venue, the symbol, the interval and the lane (--venue, --symbol, --interval, --lane user-<label>). \
             Nothing was read and nothing was written.",
        /// A format that names its own series, asked with a target.
        ImportTargetUnwanted { format: &'static str } => "datahub.import.target.unwanted":
            "ImportArchive {format}: this format names its own series from its files, so it takes no venue, symbol, \
             interval or lane. Nothing was read and nothing was written.",
        /// `replace_holed` asked of a format that replaces no stored day.
        ImportReplacesNoDay { format: &'static str } => "datahub.import.replace_holed.unsupported":
            "ImportArchive {format}: this format replaces no stored day. Replacing a holed day is for a format that \
             reads a vendor's own verified daily files into the venue's series (decision 0268, point 4). Nothing was \
             read and nothing was written.",
        /// The format refused the folder the request reads.
        ImportRequestDirRefused { format: &'static str, why: String } => "datahub.import.request_dir.refused":
            "ImportArchive {format}: {why} Nothing was read and nothing was written.",
        /// Another decoding request holds the one slot: ONE import per datahub, a second refused, not queued.
        ImportBusy => "datahub.import.busy":
            "ImportArchive: another archive import (or `verify`) is already running on this datahub, and it runs ONE \
             at a time — each holds a whole day's decoded ticks in memory, and two would double that inside one \
             memory cap. Nothing was read and nothing was written; send it again once the running one has answered. \
             (A plan-only dry run decodes nothing and is not held to this.)",
        /// The dataset's walk refused.
        ImportWalkRefused { format: &'static str, why: String } => "datahub.import.walk.refused":
            "ImportArchive {format}: {why}",
        /// A probe file could not be placed.
        ImportProbeRefused { format: &'static str, why: String } => "datahub.import.probe.refused":
            "ImportArchive {format}: {why} Nothing was written.",
        /// The window, its omitted bounds filled in, is over the day cap.
        ImportOverDayCap { format: &'static str, days: i64, cap: i64 } => "datahub.import.over_day_cap":
            "ImportArchive {format}: with its omitted bound(s) filled in from the dataset, this request would decode \
             {days} days, over IMPORT_MAX_DAYS = {cap}: one request is synchronous and this wire carries no progress \
             frame. Send explicit bounds and split the window by calendar month (a plan-only dry run is not bounded \
             by this cap). Nothing was read and nothing was written.",
        /// The format would not open its session.
        ImportSessionRefused { format: &'static str, why: String } => "datahub.import.session.refused":
            "ImportArchive {format}: {why}",
        /// The store failed at one day of an import.
        ImportStoreFailed { format: &'static str, dataset: String, day: i64, why: String }
            => "datahub.import.store_failed":
            "ImportArchive {format} {dataset}: the store failed at day {day}: {why}. Every day before it is stored \
             and stays so; repeating the request resumes there.",
        // ---- the archive download (`crates/vike-datahub/src/import/mod.rs`'s `fetch_archive_verb`) ----
        /// A server whose lane mounts no download.
        FetchNoDownload => "datahub.fetch.no_download":
            "FetchArchive: this datahub mounts no archive download, so `archive_fetch` is absent from its \
             Welcome.features. Nothing was listed and nothing was downloaded. Its startup log says why: no import \
             lane (no project above it, or a build without `--features backfill-serve`); the SEC downloads mount on \
             every lane that has one.",
        /// The request failed the shared validator (`crate::archive_fetch::validate_fetch_spec`).
        FetchSpecRefused { why: String } => "datahub.fetch.spec_refused": "FetchArchive: {why}",
        /// A format no mounted download fills.
        FetchFormatNotDownloaded { formats: String } => "datahub.fetch.format.not_downloaded":
            "FetchArchive: this datahub downloads only the [{formats}] archives. Another format's files are put in \
             its folder by hand. Nothing was listed and nothing was downloaded.",
        /// The format refused the dataset.
        FetchDatasetRefused { format: &'static str, why: String } => "datahub.fetch.dataset.refused":
            "FetchArchive {format}: {why} Nothing was listed and nothing was downloaded.",
        /// The download failed (no key, a key the bucket refuses, a listing that failed).
        FetchFailed { format: &'static str, why: String } => "datahub.fetch.failed": "FetchArchive {format}: {why}",
        // ---- the CSV upload (`crates/vike-datahub/src/import/upload.rs`, `crates/vike-datahub/src/server/upload.rs`) ----
        /// No import lane carrying the csv-bars format.
        UploadNoLane => "datahub.csv_upload.no_lane":
            "CsvUpload: this datahub takes no CSV upload: it mounts no import lane carrying the csv-bars format, so \
             `csv_upload` is absent from its Welcome.features. Nothing was read and nothing was written. Its startup \
             log says why: it has no project directory above it, or it was built without `--features \
             backfill-serve`.",
        /// The operator has not armed the upload (`flags.datahub_csv_upload`).
        UploadNotArmed => "datahub.csv_upload.not_armed":
            "CsvUpload: this datahub's operator has not turned CSV uploads on, so `csv_upload` is absent from its \
             Welcome.features. Nothing was read and nothing was written. On the datahub's box: `vike-trader config set \
             flags.datahub_csv_upload true`, then restart it.",
        /// The request failed the shared validator (`crate::upload::validate_upload_spec`).
        UploadSpecRefused { why: String } => "datahub.csv_upload.spec_refused": "CsvUpload: {why}",
        /// The declared size is over the format's cap.
        UploadTooLarge { bytes: u64, cap: u64 } => "datahub.csv_upload.too_large":
            "CsvUpload: the file is {bytes} bytes, over this datahub's cap of {cap} bytes for one file. Nothing was \
             read and nothing was written. Split it into files of fewer days, each under another label.",
        /// The format refused the upload's target or columns.
        UploadFormatRefused { why: String } => "datahub.csv_upload.format_refused": "CsvUpload: {why}",
        /// Another upload or archive import holds the one slot.
        UploadBusy => "datahub.csv_upload.busy":
            "CsvUpload: another upload or archive import is running on this datahub, and it runs ONE at a time: each \
             holds a whole file in memory. Nothing was read and nothing was written; send it again once the running \
             one has answered.",
        /// A chunk ran past the declared size.
        UploadOverrun { declared: u64, total: u64 } => "datahub.csv_upload.overrun":
            "CsvUpload: the file's text runs past the {declared} bytes the upload declared ({total} received). The \
             upload is dropped and nothing was stored; send it again.",
        /// The upload ended short of its declared size.
        UploadShort { got: u64, declared: u64 } => "datahub.csv_upload.short":
            "CsvUpload: the upload ended after {got} of the {declared} bytes it declared. Nothing was stored; send \
             the file again.",
        /// The store failed storing the file (a file the decoder refuses is an answer, `CsvUploadDone::refused`).
        UploadFailed { why: String } => "datahub.csv_upload.failed": "CsvUpload: {why}",
        /// Another request arrived mid-upload.
        UploadBrokenOff => "datahub.csv_upload.broken_off":
            "CsvUpload: a request other than the upload's next chunk or its end arrived, so the upload was dropped \
             and nothing was stored, and that request was not served. Send the upload again, then the request.",
        /// A chunk or an end on a connection with no upload open.
        UploadNotOpen => "datahub.csv_upload.not_open":
            "no CSV upload is open on this connection: it was refused, or it ended, or another request broke it off. \
             Nothing of it was stored; open it again with CsvUpload.",
        // ---- the series delete (`crates/vike-datahub/src/server/delete.rs`'s `delete_series_verb`) ----
        /// A KEY-LESS server serves no delete verb at all.
        DeleteKeyless => "datahub.delete.keyless":
            "this datahub holds no hub keys, so it serves no delete verb at all. A key-less server authenticates \
             nothing — its handshake informs, it does not gate — so `Scope::Write` would be a word nothing \
             enforces, and an irreversible verb behind a word is the state \
             docs/decisions/0025-datahub-remote-posture.md exists to prevent. Register a device on this server's \
             access list (`vike-trader backend mint-missing`), or run the delete on the box with `vike-trader data history \
             rm --store DIR`.",
        /// `produced_by` is not an assertion (`vike_data::store::store_kind::resolve_produced_by`).
        DeleteProducedByRefused { why: String } => "datahub.delete.produced_by_refused": "delete_series: {why}",
        /// A sweep with no provenance assertion.
        DeleteSweepUnasserted { selector: String } => "datahub.delete.sweep_unasserted":
            "refusing a SWEEP with no provenance assertion: {selector} matches more than one series, and deleting by \
             name alone is what `produced_by` exists to replace. Name every dimension, or pass the commit-key prefix \
             the rows carry.",
        // ---- the vendor backfill (`crate::DatahubClient::backfill_vendor`, refused locally) ----
        /// A vendor backfill to a server that does not advertise the vendor lane (`FEATURE_BACKFILL_VENDORS`).
        BackfillVendorsUnserved { vendor: String, advertised: String } => "datahub.backfill.vendors_unserved":
            "this datahub does not serve a data vendor's backfill (`{vendor}`; it advertises {advertised}): nothing was \
             sent. A vendor backfill needs a `backfill-serve` server from a release that carries the vendor lane.",
        /// A backfill naming a market for a venue's own history (`crates/vike-datahub/src/server/backfill.rs`'s
        /// `backfill_verb`): a venue's market is the venue, and only a vendor (`vendors`) fetches one.
        BackfillMarketOfAVenue { venue: String, market: String, vendors: String } => "datahub.backfill.market_of_a_venue":
            "`{venue}`'s own history names no market (`{market}` was asked): its market is the venue. A market is \
             what a data vendor's backfill fetches ({vendors}). Nothing was fetched or written.",

        // ---- a trade-history export's import (`crate::DatahubClient::import_exec_fills`) ----
        /// The import to a server that does not advertise it (`FEATURE_IMPORT_EXEC_FILLS`).
        ImportExecFillsUnserved { advertised: String } => "datahub.import_exec_fills.unserved":
            "this datahub does not import a trade-history export (it advertises {advertised}): nothing was sent. The \
             import needs a `backfill-serve` server from a release that carries it.",
        /// An export larger than one request carries (`crate::upload::UPLOAD_CHUNK_BYTES`), refused by the client and
        /// the server alike.
        ImportExecFillsTooLarge { bytes: usize, cap: usize } => "datahub.import_exec_fills.too_large":
            "the export is {bytes} bytes and one import carries at most {cap}: nothing was sent or written. Export the \
             trades in shorter windows and import each.",
        // ---- a person's symbol lists (`crates/vike-datahub/src/server/symbol_sets.rs`, row 3.8) ----
        /// `SetSymbolSet` named a list another person holds where a name is one list for everyone: while the server
        /// keeps its pre-split `vike.db` in step (the mirror), or on a store from before the split
        /// (`crates/vike-secrets/src/symbol_set.rs`'s module doc). Once the mirror is off two persons may hold one name.
        SymbolSetNameTakenWhileMirrored { name: String } => "datahub.symbol_set.name_taken_while_mirrored":
            "the symbol list was not saved: another person holds a list called `{name}`, and while this server keeps \
             its settings in step with vike.db a name is one list for everyone; pick another name",
        /// `DeleteSymbolSet` named a shared list: every person reads it, and only the install's own user changes it.
        SymbolSetShared { name: String } => "datahub.symbol_set.shared":
            "the symbol list was not removed: `{name}` is a shared list, not yours",
        /// `SetSymbolSet` named a NEW list for a person already holding `cap` lists
        /// (`crates/vike-secrets/src/symbol_set.rs`'s `SYMBOL_SETS_PER_USER_MAX`, counted inside the write).
        SymbolSetListsFull { cap: usize } => "datahub.symbol_set.lists_full":
            "the symbol list was not saved: you already hold {cap} symbol lists, the most one person may. Remove one, \
             or save over one you hold",
        /// `SetSymbolSet` would grow a person's lists past `cap` symbols together
        /// (`crates/vike-secrets/src/symbol_set.rs`'s `SYMBOL_SET_SYMBOLS_PER_USER_MAX`, counted inside the write).
        SymbolSetSymbolsFull { total: usize, cap: usize } => "datahub.symbol_set.symbols_full":
            "the symbol list was not saved: your lists would hold {total} symbols together, more than the {cap} one \
             person's lists may hold. Remove some symbols or lists first",
        /// `SetSymbolSet` carried a word holding a control character, or a symbol no stored series could be named by
        /// (`crates/vike-datahub/src/server/symbol_sets.rs`'s `hostile_word`).
        SymbolSetWordRefused { word: String } => "datahub.symbol_set.word_refused":
            "the symbol list was not saved: {word:?} holds a control character, or is no symbol a stored series can \
             be named by",
        // ---- a `backtester`'s reads named by a series id or a kind (`crates/vike-datahub/src/server/backtester_view.rs`'s
        // `answer`) ----
        /// A `backtester` named a series of an account kind (`vike_model::StorePlane::Account`): the operator's own
        /// fills, orders, funding payments, equity or forecasts, closed to the role whatever the box's rule.
        BacktesterAccountSeries { verb: &'static str, kind: vike_model::StoreKindId }
            => "datahub.backtester.account_series":
            "{verb} of a `{kind}` series: this connection holds the role backtester, which reads no account's own \
             series (fills, orders, funding payments, equity, forecasts), and nothing was read",
        // ---- the kept rows of named venues (`crates/vike-datahub/src/server/route.rs`'s `kept_rows_step`) ----
        /// `KeptRowsOfVenues` asked more words, or sent more held stamps, than any reader does
        /// (`crates/vike-datahub/src/instrument_lists.rs`'s `KEPT_ROWS_ASKED_MAX`); `field` names which.
        KeptRowsOverCap { field: &'static str, held: usize, cap: usize } => "datahub.kept_rows.over_cap":
            "KeptRowsOfVenues: the request holds {held} {field}, more than the {cap} any reader asks, so it was \
             refused and nothing was read",
        // ---- a `backtester`'s venue catalog (`crates/vike-datahub/src/server/venue_catalog.rs`'s
        // `held_venue_catalog_verb`, the research cloud's row 9.3) ----
        /// The server holds no list of the venue (no fresh memo, no kept list), and a `backtester`'s ask never reaches
        /// the venue.
        CatalogNotHeld { venue: String } => "datahub.catalog.not_held":
            "this server holds no list of `{venue}` yet, and this connection's ask never reaches the venue: nothing \
             was fetched. The list is held once the server's operator refreshes it",
    }
}

/// A store failure as the datahub answers it: one id per kind, the store's words a field, the text byte for byte
/// the error's own `Display`.
impl From<&HistoryStoreError> for RefusalDatahub {
    fn from(error: &HistoryStoreError) -> Self {
        match error.clone() {
            HistoryStoreError::Query(why) => RefusalDatahub::StoreQuery { why },
            HistoryStoreError::Io(why) => RefusalDatahub::StoreIo { why },
            HistoryStoreError::Unsupported(why) => RefusalDatahub::StoreUnsupported { why },
            HistoryStoreError::SupersedeRefused(why) => {
                RefusalDatahub::StoreSupersedeRefused { why }
            }
            HistoryStoreError::Rule(refusal) => RefusalDatahub::StoreRule { refusal },
        }
    }
}

/// What a person reads for a refusal frame: `error [<id>]: <text>` (`vike_utility::errors::render_refusal`).
#[must_use]
pub fn shown(refusal: &HubRefusal) -> String {
    vike_utility::errors::render_refusal(&refusal.id, &refusal.text)
}

/// Under its SHOWN id: a carrier's (`StoreRule`) is the carried refusal's own.
impl From<RefusalDatahub> for HubRefusal {
    fn from(refusal: RefusalDatahub) -> Self {
        HubRefusal::new(refusal.shown_id(), &refusal).with_error(refusal.checked_error())
    }
}

/// The [`crate::proto::Response::Error`] text a client that does not read the frame is answered for `refusal`: a
/// cap carries the words an older engine classes a cap by (`vike_market_stream::legacy`), every other refusal its
/// text.
#[must_use]
pub fn older_text(refusal: HubRefusal) -> String {
    match RefusalDatahubId::from_number(vike_hub_protocol::catalog_id::number_of(&refusal.id)) {
        Some(RefusalDatahubId::StrategyLaneFull) => {
            vike_market_stream::legacy::older_cap_text(&refusal.text)
        }
        _ => refusal.text,
    }
}

/// The error a refused `StrategyOpen` is, decided by the frame's id: the lane's cap is a
/// [`StreamOpenCapped`] (the stream engine then answers every subscribe with a cap), any other refusal its text.
/// Either reads `error [<id>]: <text>` (`vike_utility::errors::render_refusal`): the id is shown, never decided on.
#[must_use]
pub fn open_refused(refusal: HubRefusal) -> io::Error {
    let shown = vike_utility::errors::render_refusal(&refusal.id, &refusal.text);
    match RefusalDatahubId::from_number(vike_hub_protocol::catalog_id::number_of(&refusal.id)) {
        Some(RefusalDatahubId::StrategyLaneFull) => io::Error::other(StreamOpenCapped(shown)),
        _ => io::Error::other(shown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The lane's cap is a cap by its id**: an open refused by it is a `StreamOpenCapped`, and an older client is
    /// answered words its engine classes as a cap; a frame whose id this build does not know is its text alone.
    #[test]
    fn the_lanes_cap_is_a_cap_by_its_id_for_every_reader() {
        let frame = HubRefusal::from(RefusalDatahub::StrategyLaneFull { cap: 3 });
        assert_eq!(frame.id, "datahub.strategy_lane.full");
        let open = open_refused(frame.clone());
        assert!(open.get_ref().is_some_and(|e| e.is::<StreamOpenCapped>()), "{open}");
        assert!(open.to_string().contains("3 streams"), "{open}");
        assert_eq!(open.to_string(), format!("error [datahub.strategy_lane.full]: {}", frame.text));
        assert!(older_text(frame.clone()).starts_with(&frame.text));
        assert_ne!(older_text(frame.clone()), frame.text, "an older reader is told it is a cap");
        let unknown = HubRefusal::new("datahub.newer", "a cap, not a link");
        assert!(
            open_refused(unknown.clone()).get_ref().is_some_and(|e| !e.is::<StreamOpenCapped>())
        );
        assert_eq!(older_text(unknown), "a cap, not a link");
    }

    /// **A store failure is one id per kind and its text is the error's own words**, so an older client reads what
    /// it always read; a person reads the frame `error [<id>]: <text>`.
    #[test]
    fn a_store_failure_keeps_its_words_under_the_id_of_its_kind() {
        let kinds = [
            (HistoryStoreError::Query("q".into()), "datahub.store.query"),
            (HistoryStoreError::Io("i".into()), "datahub.store.io"),
            (HistoryStoreError::Unsupported("u".into()), "datahub.store.unsupported"),
            (HistoryStoreError::SupersedeRefused("s".into()), "datahub.store.supersede_refused"),
        ];
        for (error, id) in kinds {
            let frame = HubRefusal::from(RefusalDatahub::from(&error));
            assert_eq!((frame.id.as_str(), frame.text.as_str()), (id, error.to_string().as_str()));
            assert_eq!(older_text(frame.clone()), error.to_string());
            assert_eq!(shown(&frame), format!("error [{id}]: {error}"));
        }
    }

    /// **A data rule's refusal is framed under the rule's own id**, its words once, the error it travels as kept.
    #[test]
    fn a_rule_refusal_from_the_store_is_framed_under_the_rules_id() {
        let rule = vike_model::DataRule::parse("exec_fill").expect("the row reads");
        let refused = rule.admits(vike_model::StoreKindId::ExecFill, None).expect_err("closed");
        let frame =
            HubRefusal::from(RefusalDatahub::from(&HistoryStoreError::Rule(refused.clone())));
        assert_eq!(frame.id, "data.rule.kind_closed");
        assert_eq!(frame.text, format!("hist query: {refused}"));
        assert!(frame.error.is_some(), "it travels as its error too");
        assert_eq!(shown(&frame), format!("error [data.rule.kind_closed]: hist query: {refused}"));
    }
}
