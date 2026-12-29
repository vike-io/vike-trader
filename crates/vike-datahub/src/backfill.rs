//! The backfill-on-demand collector seam (split-plane REQ-9): the venue → collector dispatch
//! table behind `Request::Backfill`.
//!
//! # Why a TABLE and not direct calls
//!
//! The real collectors (the rows `real_backfill_table` folds out of the gatewayhub client's two
//! rosters, directly below) do venue REST I/O — through the gatewayhub since decision 0164: this
//! daemon links no venue bridge for it — and write through the store, which only `backfill-serve`
//! compiles: a property the SERVER must not inherit unconditionally. The table is the smallest
//! injection point that solves both at once:
//!
//! - **Build shape**: the table TYPE is feature-free (`Box<dyn Fn>` over scalars — no
//!   `vike-backfill` name anywhere in its signature), so `server.rs` dispatches through it on
//!   every build; only `real_backfill_table` — the constructor that names the store and the remote
//!   sources — sits behind `backfill-serve`, which is what keeps the default server's dependency
//!   tree collector-free. ⚠ That property is what bounds how far 0059 Phase 3's collapse could reach
//!   in this file: the constructor FOLDS the rosters instead of listing six closures, but
//!   `vike_data::source::KlineSource` may NOT appear in [`BackfillTable`]'s own type, or the
//!   feature-free half would be gone.
//! - **Testability**: CI is deterministic and network-free, so the composed roundtrip test
//!   (`tests/backfill_serve/backfill_roundtrip.rs`) installs FAKE entries that write known bars through the same
//!   `Arc<HistoryStoreDataFusion>` the server serves — proving request → real store → `BackfillDone` →
//!   `LoadBars` without a venue on the wire. The REAL table is driven over a scripted gatewayhub
//!   (`vike_gatewayhub::testkit`, a dev-dependency): the sources it builds are the production
//!   ones, and what the daemon was asked is read back from the script. No test calls a venue; the
//!   `#[ignore]`d live probes are the daemon's own
//!   (`crates/vike-gatewayhub/tests/lanes/venue_interval_matrix.rs`).
//!
//! # The write-through contract
//!
//! Every entry writes INTO the store the server serves — the closure captures the same
//! `Arc<HistoryStoreDataFusion>` handle `serve` holds (upcast to the trait for serving) — so a backfilled
//! range is visible to the very next `LoadBars` on any connection, and is never lost ("writers
//! live next to the data", Principle 3). The verb handler reads the range back through the served
//! handle before replying; [`BackfillDone`](vike_datahub_client::BackfillDone) carries what
//! it found.
//!
//! # Lanes
//!
//! An entry carries a [`HistoryChannelLane`] — `vike_catalog`'s lane vocabulary, the one roster the
//! history-channels table and this table both speak — and the REQUEST picks the lane: `Backfill`
//! reaches the funding lane exactly when its interval is the reserved
//! `vike_marketdata::interval::BarInterval::Funding` label and a bar lane otherwise ([`BackfillTable::get`]), while the chart seed reaches the kline
//! lane and nothing else ([`BackfillTable::get_for_seed`]) — so opening a chart never starts a tick
//! download or a funding fetch. The funding lane is negotiated apart from the verb, by
//! `vike_datahub_client::FEATURE_BACKFILL_FUNDING`, which a server advertises exactly when its
//! table's [`BackfillTable::has_funding`] answers `true`. The tick lane is dukascopy's alone and is
//! mounted the same way — one [`HistoryChannelLane::TickBars`] row `real_backfill_table` writes by hand
//! (dukascopy has no `KlineSource` to fold a registry over), fetching through the gatewayhub's tick
//! fetch (`vike_gatewayhub_client::history::GatewayTicks`: the keyless `.bi5` archive read is the
//! daemon's) and storing+resampling through
//! `vike_backfill::venues::dukascopy::backfill_quotes_then_bars` — reachable only from a `Backfill`
//! request naming dukascopy, never from the chart seed. The OPTION-TRADES lane is one hand-written
//! [`HistoryChannelLane::OptionTrades`] row too, reached exactly when the interval is the reserved
//! `vike_data::source::OPTION_TRADES_INTERVAL` label (`reserved_label`) and negotiated by
//! `vike_datahub_client::FEATURE_BACKFILL_OPTION_TRADES`: the options surface's public trade log through
//! the gatewayhub (`vike_gatewayhub_client::history::OptionTradeSourceGateway`), stored a settled UTC day at
//! a time with the hourly chain derived from it (`vike_backfill::option_trades`).
//!
//! ⚠ **The CREDENTIALED lane is OANDA's, IG's and cTrader's, and it is the one lane whose collectors
//! spend a secret** (docs/decisions/0097-the-datahub-reads-one-practice-token-for-a-credentialed-history-lane.md,
//! and decision 0194 for the login of IG's and cTrader's sessions) — and since decision 0164 that secret
//! is NOT READ IN THIS PROCESS: the gatewayhub holds the read and spends it. Three hand-written
//! [`HistoryChannelLane::CredentialedKlines`] rows `real_backfill_table` builds, each around a session-scoped
//! `vike_gatewayhub_client::history::KlineSourceGateway::credentialed` — fetching a chunk of whole UTC days at a
//! time (OANDA's is one day, IG's and cTrader's the width of their pinned tables) through
//! `vike_backfill::kline_source::backfill_kline_source_chunked`. They answer `Backfill` (the
//! `Scope::Write` scope) at a bar interval and NOTHING else: the chart seed's lookup matches [`HistoryChannelLane::Klines`]
//! alone, and no other verb consults this table. That exclusion is 0097's verdict 3 — a
//! `Scope::Read` client must never make this daemon authenticate as its operator (0062's decision 3).
//!
//! # The registry of RUNNING requests — what the operator's two verbs read
//!
//! The table also keeps every `Backfill` request it is running right now
//! (`docs/superpowers/specs/2026-10-01-backfill-cancel-on-client-drop-design.md` §4), so the
//! registry lives where the collectors do and `crate::server`'s `serve_authed` takes no new
//! argument. `crate::server`'s `backfill_verb` registers each request just before its collector
//! runs (`BackfillTable::register`) and the returned `BackfillRunRegistration`'s `Drop` removes it — the
//! `ConnSlot` and `MarketDataSessionGuard` idiom, so a collector that PANICS still leaves no entry behind.
//! `ListBackfills` answers `BackfillTable::running`; `CancelBackfill` is `BackfillTable::cancel`,
//! which raises the flag of every request on one series whose lane can stop
//! (`stops_at_a_chunk_boundary`) and lists the rest as unstoppable. The cancel flag reaches the
//! collector through the request's stop probe, which `backfill_verb` composes from the flag and the
//! connection's peek.
//!
//! ⚠ **ONE lock, and it is never held across anything that can block or call out.** The registry is
//! shared by every connection thread. Its `Mutex` guards only the list itself: a push, a `retain`,
//! a snapshot, and raising atomic flags inside a cancel. No collector, no socket, no store and no
//! second lock is touched while it is held, so there is no lock ORDER to get wrong — the property is
//! "never nested", not "nested in the right order". A collector reads its own flag through its own
//! `Arc` without the lock, once per chunk. A poisoned lock is recovered
//! (`PoisonError::into_inner`, this crate's `market_data` idiom): every critical section is one whole
//! operation on the list, so a holder that panicked left nothing half-done — and a guard dropping
//! during an unwind must not panic a second time.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use vike_catalog::HistoryChannelLane;
use vike_datahub_client::proto::{BackfillCancelDone, BackfillRunWire};
use vike_gatewayhub_client::client::GatewayLink;
use vike_marketdata::interval::BarInterval;
use vike_model::CredentialPresence;
use vike_utility::errors::CarriedRefusal;

/// One venue's collector: `(symbol, interval, start_ms, end_ms, should_stop)` → rows written (0 =
/// the window was already ingested — the collectors are idempotent by commit key). The venue and the
/// store are baked into the closure by the table's constructor; an error is what a person reads
/// (`vike_backfill::error::CollectError::carried`), with the bridge's refusal id kept where it has one, so the
/// verb answers the refusal frame under that id (`crate::server`'s `backfill_verb`), else `Response::Error`.
///
/// `should_stop` is the REQUEST's stop probe — `true` means "stop now", and once it has said so it
/// keeps saying so. `crate::server`'s `backfill_verb` composes it from the requesting connection
/// (`docs/superpowers/specs/2026-10-01-backfill-cancel-on-client-drop-design.md` §2). A CHUNKED row —
/// the tick lane and the credentialed lane — hands it to its ingest, which asks it between chunks and
/// never inside one, and stops at that boundary with every chunk before it stored. A ONE-BATCH row —
/// the kline fold and the funding lane — has no boundary to stop at and ignores it (the
/// design's §8). A caller that cannot be cancelled — the chart seed — passes one that never fires.
///
/// ⚠ It is a borrowed `&dyn Fn() -> bool`, a std type, and not a type of this crate's or
/// `vike_backfill`'s: the alias must stay feature-free (see "Build shape" in the module doc), and a
/// borrowed closure crosses that seam as it is.
pub type BackfillFn = Box<
    dyn Fn(&str, &str, i64, i64, &dyn Fn() -> bool) -> Result<usize, CarriedRefusal> + Send + Sync,
>;

/// Whether a request on `lane` can be STOPPED — whether its collector is CHUNKED and asks the
/// request's stop probe between chunks. The ONE spelling `CancelBackfill` asks before it raises a
/// flag ([`BackfillTable::cancel`]) and `ListBackfills` reports as `BackfillRunWire::stoppable`.
///
/// ⚠ **An exhaustive `match`, the `seed_may_reach` idiom, so a lane added later does not COMPILE
/// until somebody has decided whether a cancel can stop it.** `true` is a promise that the lane's
/// row hands the probe to a chunked ingest (`BackfillFn`'s doc names which rows do); a lane that
/// answers `true` and ignores the probe would make an operator's cancel report a stop that never
/// comes. The one-batch lanes answer `false` and the cancel refuses them by name with
/// `vike_datahub_client::proto::BACKFILL_ONE_BATCH` — the design's §8 and Q6.
fn stops_at_a_chunk_boundary(lane: HistoryChannelLane) -> bool {
    match lane {
        // The option-trades row asks the probe at the top of every UTC day
        // (`vike_backfill::option_trades::backfill_option_trades`), and so does the market-rules row
        // (`vike_backfill::market_rules::backfill_market_rules`).
        // A vendor's row asks the probe before each chunk too: tardis' and databento's every UTC day, yahoo's
        // before its one chart.
        HistoryChannelLane::TickBars
        | HistoryChannelLane::CredentialedKlines
        | HistoryChannelLane::OptionTrades
        | HistoryChannelLane::MarketRules
        | HistoryChannelLane::Vendor => true,
        // The archive download is no collector of this table: `Request::FetchArchive` serves it.
        HistoryChannelLane::Klines
        | HistoryChannelLane::Funding
        | HistoryChannelLane::ArchiveDownload => false,
    }
}

/// Whether the chart seed — `Request::SeedSeries`, a `Scope::Read` verb
/// (`docs/decisions/0058-a-chart-gap-fetch-is-an-observe-verb.md`; the scope was called Observe
/// when that record was written) — may reach `lane`. The ONE
/// spelling [`BackfillTable::seed_supported`] and [`BackfillTable::get_for_seed`] both ask.
///
/// ⚠ **An exhaustive `match`, not `lane == Klines`, so a lane added later does not COMPILE until
/// somebody has decided whether a `Scope::Read` client may start it.** [`HistoryChannelLane::CredentialedKlines`]
/// is the case that decision exists for: a `true` there would let a connection holding only the
/// read-scope (observe) key make this daemon spend the operator's OANDA token, which is 0062's decision 3 and
/// 0097's verdict 3 broken at once.
fn seed_may_reach(lane: HistoryChannelLane) -> bool {
    match lane {
        HistoryChannelLane::Klines => true,
        HistoryChannelLane::TickBars
        | HistoryChannelLane::Funding
        | HistoryChannelLane::CredentialedKlines
        | HistoryChannelLane::ArchiveDownload
        | HistoryChannelLane::OptionTrades
        | HistoryChannelLane::MarketRules
        | HistoryChannelLane::Vendor => false,
    }
}

/// The reserved `interval` LABEL that selects `lane` in a `Backfill` request, or `None` for a lane a
/// BAR interval reaches. The ONE spelling [`BackfillTable::get_with_lane`] and the venue lists ask.
///
/// ⚠ **An exhaustive `match`, the [`seed_may_reach`] idiom**: a lane added later does not compile until
/// somebody has said whether a bar request may reach it.
fn reserved_label(lane: HistoryChannelLane) -> Option<String> {
    match lane {
        HistoryChannelLane::Funding => Some(BarInterval::Funding.to_string()),
        HistoryChannelLane::OptionTrades => {
            Some(vike_data::source::OPTION_TRADES_INTERVAL.to_string())
        }
        HistoryChannelLane::MarketRules => Some(vike_data::source::RULES_INTERVAL.to_string()),
        // A vendor reads its own words (`trades`, `book`) in its own row, which no venue lookup reaches.
        HistoryChannelLane::Klines
        | HistoryChannelLane::TickBars
        | HistoryChannelLane::CredentialedKlines
        | HistoryChannelLane::ArchiveDownload
        | HistoryChannelLane::Vendor => None,
    }
}

/// Whether `interval` is one of the reserved labels, never a bar step.
pub(crate) fn is_reserved_label(interval: &str) -> bool {
    BarInterval::from_word(interval) == Some(BarInterval::Funding)
        || interval == vike_data::source::OPTION_TRADES_INTERVAL
        || interval == vike_data::source::RULES_INTERVAL
}

/// Whether a lane's collector reads a CREDENTIAL the operator stored — on the gatewayhub's box,
/// since decision 0164 — what the history-channels read asks before it reports a presence word for
/// a row on that lane (`crate::history`).
///
/// ⚠ **An exhaustive `match`, the [`seed_may_reach`] idiom, so a credentialed lane added later does
/// not COMPILE until somebody has decided it** — and so cannot be reported "no credential needed" by
/// omission, which would tell an operator a lane is ready that refuses every request.
pub(crate) fn needs_a_credential(lane: HistoryChannelLane) -> bool {
    match lane {
        HistoryChannelLane::CredentialedKlines => true,
        // The operator's AWS key, held on THIS box from its boot (`crate::import::download`), never
        // asked of the gatewayhub: `crate::history` answers its row before it reaches a table.
        HistoryChannelLane::ArchiveDownload => true,
        // A vendor's key (tardis', databento's) is held on THIS box from its boot, asked by its row, and no venue's
        // history row is built on the lane, so the history-channels read never probes it.
        HistoryChannelLane::Klines
        | HistoryChannelLane::TickBars
        | HistoryChannelLane::Funding
        | HistoryChannelLane::OptionTrades
        | HistoryChannelLane::MarketRules
        | HistoryChannelLane::Vendor => false,
    }
}

/// **Whether the credential one venue's credentialed lane spends is STORED** — a presence word,
/// never a value. `real_backfill_table` builds it with [`gateway_credential_probe`], which asks the
/// gatewayhub, and attaches it with [`BackfillTable::with_credential_probe`], keyed by the very
/// venue string the credentialed row was built under. Called once per history-channels request,
/// uncached, so a key stored or removed after start is what the next answer says.
///
/// ⚠ A std `Box<dyn Fn>` over a type of the protocol crate below, for [`BackfillFn`]'s reason: the
/// table's own type stays feature-free.
pub type BackfillCredentialProbe = Box<dyn Fn() -> CredentialPresence + Send + Sync>;

/// **The presence probe for `venue`'s credentialed lane: a question to the gatewayhub, never a read
/// of a store.** The credential is the gatewayhub's (decision 0164: the OANDA practice token is read
/// there, per connection, and nowhere in this process), so the word comes from
/// `vike_gatewayhub_client::credential::credential_presence`, asked afresh on every call.
///
/// ⚠ **An unreachable gatewayhub answers `NotChecked`, never `Absent`**: nothing was read, so
/// "not stored" would send an operator to store a key they may already have stored. The client
/// function is total (a dead link, a refused scope, a daemon that does not advertise the verb and a
/// reply that is not a presence word are all `NotChecked`), and its word is the report's word
/// (`vike_model::CredentialPresence`, one type for both protocols), forwarded as is.
pub fn gateway_credential_probe(link: GatewayLink, venue: &str) -> BackfillCredentialProbe {
    let venue = venue.to_string();
    Box::new(move || vike_gatewayhub_client::credential::credential_presence(&link, &venue))
}

/// The venue → collector dispatch table `serve_with_backfill` mounts, one entry per
/// `(venue, lane)`. Order is the declared order — it is what the unknown-venue errors print — and
/// for the real table it is decided by the rosters it folds: the bar lane's `KLINE_VENUES` and the
/// funding lane's `FUNDING_VENUES` (the gatewayhub client's), whose own declaration orders this
/// constructor preserves.
pub struct BackfillTable {
    entries: Vec<(String, HistoryChannelLane, BackfillFn)>,
    /// One row per DATA VENDOR (`tardis`, `databento`, `yahoo`): a vendor is no venue, and its request names the
    /// market it fetches ([`VendorAsk`]), so its rows are apart from the venues' and the request reaches one
    /// before any venue lookup (`crate::server`'s `backfill_verb`).
    vendors: Vec<(String, VendorFn)>,
    /// The import of a venue account's trade-history export into `kind=exec_fill` (`Request::ImportExecFills`), when
    /// this table mounts one: what `FEATURE_IMPORT_EXEC_FILLS` is advertised by.
    exec_fill_import: Option<ExecFillImportFn>,
    /// The `Backfill` requests running right now — the module doc's last section.
    running: Running,
    /// One presence probe per venue whose credentialed lane is mounted — what the history-channels
    /// read reports for that lane's row. A venue without one reads `NotChecked`.
    credential_probes: Vec<(String, BackfillCredentialProbe)>,
    /// The build of coarser bars after a fetch of the finer series they come from, when this table mounts one.
    bars_from_finer: Option<BarsFromFinerFn>,
}

/// The build of a venue's coarser bars from the finer series a `Backfill` just topped up: `(venue, the series' STORE
/// name, interval, the fetch's window)` → bars written, `Ok(0)` for a series no build reads from (every one but OANDA's
/// `5s`: `vike_backfill::bars_from_finer`'s `FinerSource::of_fetch`), or what a person reads. Scalars only, for
/// [`VendorAsk`]'s reason.
pub type BarsFromFinerFn =
    Box<dyn Fn(&str, &str, &str, (i64, i64)) -> Result<u64, String> + Send + Sync>;

/// One DATA VENDOR's backfill request: the `market` it fetches in the vendor's own word (tardis' exchange id,
/// databento's dataset, a MIC for yahoo), the series' store name, the interval or the vendor's tick label, and
/// the inclusive window. Scalars only, so the table's type stays feature-free (the module doc's "Build shape").
pub struct VendorAsk<'a> {
    pub market: Option<&'a str>,
    pub symbol: &'a str,
    pub interval: &'a str,
    pub start: i64,
    pub end: i64,
}

/// One vendor's collector: the request and its stop probe (asked between chunks, as a chunked lane's is) → rows
/// written, or what a person reads, with the vendor's refusal id kept.
pub type VendorFn =
    Box<dyn Fn(&VendorAsk<'_>, &dyn Fn() -> bool) -> Result<usize, CarriedRefusal> + Send + Sync>;

/// The import of one venue trade-history export: `(venue, symbol, export)` → `(rows written, first ts, last ts)`, or
/// what a person reads with its refusal id kept. One append, so no stop probe. Scalars only, for [`VendorAsk`]'s
/// reason.
pub type ExecFillImportFn = Box<
    dyn Fn(&str, &str, &str) -> Result<(usize, Option<i64>, Option<i64>), CarriedRefusal>
        + Send
        + Sync,
>;

impl BackfillTable {
    /// A table of KLINE entries — the test seam, unchanged for every existing caller. Production
    /// code goes through `real_backfill_table` instead, so a fake can never be mounted by
    /// accident: this constructor takes closures, and the only closures naming real collectors
    /// live there.
    pub fn new(entries: Vec<(String, BackfillFn)>) -> Self {
        Self {
            entries: entries.into_iter().map(|(v, f)| (v, HistoryChannelLane::Klines, f)).collect(),
            vendors: Vec::new(),
            exec_fill_import: None,
            running: Running::default(),
            credential_probes: Vec::new(),
            bars_from_finer: None,
        }
    }

    /// Mount the build of coarser bars after a fetch of their finer series ([`BarsFromFinerFn`]).
    pub fn with_bars_from_finer(mut self, build: BarsFromFinerFn) -> Self {
        self.bars_from_finer = Some(build);
        self
    }

    /// **The coarser bars of `venue`'s stored series `symbol` built from its `interval` bars over `window`**, where a
    /// fetch of that series tops up the finer bars they come from (OANDA's `5s`): what the keep-fresh run asks after
    /// each `fetch:` series (`crate::renew`). `Ok(0)` when this table mounts no build or the series feeds none.
    pub fn bars_from_finer(
        &self,
        venue: &str,
        symbol: &str,
        interval: &str,
        window: (i64, i64),
    ) -> Result<u64, String> {
        self.bars_from_finer.as_ref().map_or(Ok(0), |build| build(venue, symbol, interval, window))
    }

    /// Add (or replace) the row of data VENDOR `vendor`.
    pub fn with_vendor(mut self, vendor: &str, collect: VendorFn) -> Self {
        self.vendors.retain(|(v, _)| v != vendor);
        self.vendors.push((vendor.to_string(), collect));
        self
    }

    /// The row of `venue` when it is a data vendor this table mounts.
    pub fn vendor(&self, venue: &str) -> Option<&VendorFn> {
        self.vendors.iter().find(|(v, _)| v == venue).map(|(_, f)| f)
    }

    /// The vendors this table mounts, in mount order: what `FEATURE_BACKFILL_VENDORS` is advertised by.
    pub fn vendors_supported(&self) -> Vec<&str> {
        self.vendors.iter().map(|(v, _)| v.as_str()).collect()
    }

    /// Mount the trade-history export import ([`ExecFillImportFn`]).
    pub fn with_exec_fill_import(mut self, import: ExecFillImportFn) -> Self {
        self.exec_fill_import = Some(import);
        self
    }

    /// The trade-history export import, when this table mounts one.
    pub fn exec_fill_import(&self) -> Option<&ExecFillImportFn> {
        self.exec_fill_import.as_ref()
    }

    /// Add one entry on `lane`.
    pub fn with(mut self, venue: &str, lane: HistoryChannelLane, collect: BackfillFn) -> Self {
        self.entries.push((venue.to_string(), lane, collect));
        self
    }

    /// Attach the presence probe for `venue`'s credentialed lane — see [`BackfillCredentialProbe`]. A later
    /// probe for the same venue replaces the earlier one.
    pub fn with_credential_probe(mut self, venue: &str, probe: BackfillCredentialProbe) -> Self {
        self.credential_probes.retain(|(v, _)| v != venue);
        self.credential_probes.push((venue.to_string(), probe));
        self
    }

    /// **Whether this table carries an entry for `venue` on `lane`** — the history-channels read's
    /// `mounted` answer for a built row. A lookup over the entries; no collector is called.
    pub fn mounts(&self, venue: &str, lane: HistoryChannelLane) -> bool {
        self.entries.iter().any(|(v, l, _)| v == venue && *l == lane)
    }

    /// **The presence word for the credential `venue`'s row on `lane` reads.** A lane that reads none
    /// is `NotNeeded` ([`needs_a_credential`]); one that does asks its venue's probe, per call, and
    /// is `NotChecked` when it has none — never `Absent`, because nothing was read. No collector is
    /// called and no token is read: the probe answers a word.
    pub fn credential_presence(&self, venue: &str, lane: HistoryChannelLane) -> CredentialPresence {
        if !needs_a_credential(lane) {
            return CredentialPresence::NotNeeded;
        }
        self.credential_probes
            .iter()
            .find(|(v, _)| v == venue)
            .map_or(CredentialPresence::NotChecked, |(_, probe)| probe())
    }

    /// The venues that answer a BAR interval (klines, tick-resampled bars and credentialed klines),
    /// in declared order — the unknown-venue error's set.
    pub fn supported(&self) -> Vec<&str> {
        self.venues_where(|lane| reserved_label(lane).is_none())
    }

    /// The venues with a funding-rate source, in declared order.
    pub fn funding_supported(&self) -> Vec<&str> {
        self.venues_where(|lane| lane == HistoryChannelLane::Funding)
    }

    /// The venues with an option-trades source, in declared order.
    pub fn option_trades_supported(&self) -> Vec<&str> {
        self.venues_where(|lane| lane == HistoryChannelLane::OptionTrades)
    }

    /// Whether any option-trades lane is mounted — what `backfill_option_trades` advertises.
    pub fn has_option_trades(&self) -> bool {
        !self.option_trades_supported().is_empty()
    }

    /// The venues with a market-rules source, in declared order.
    pub fn market_rules_supported(&self) -> Vec<&str> {
        self.venues_where(|lane| lane == HistoryChannelLane::MarketRules)
    }

    /// Whether any market-rules lane is mounted — what `backfill_market_rules` advertises.
    pub fn has_market_rules(&self) -> bool {
        !self.market_rules_supported().is_empty()
    }

    /// The venues the chart seed may reach — keyless klines only (`seed_may_reach`).
    pub fn seed_supported(&self) -> Vec<&str> {
        self.venues_where(seed_may_reach)
    }

    /// Whether any funding lane is mounted — what `backfill_funding` advertises.
    pub fn has_funding(&self) -> bool {
        !self.funding_supported().is_empty()
    }

    /// The entry for a `Backfill` request: the funding lane when `interval` is
    /// `BarInterval::Funding`, the option-trades lane when it is
    /// `vike_data::source::OPTION_TRADES_INTERVAL`, the market-rules lane when it is
    /// `vike_data::source::RULES_INTERVAL`, otherwise the venue's bar lane.
    pub fn get(&self, venue: &str, interval: &str) -> Option<&BackfillFn> {
        self.get_with_lane(venue, interval).map(|(_, f)| f)
    }

    /// [`Self::get`], with the LANE the entry runs on — what `crate::server`'s `backfill_verb`
    /// registers the request under, so the registry knows whether a cancel can stop it.
    pub(crate) fn get_with_lane(
        &self,
        venue: &str,
        interval: &str,
    ) -> Option<(HistoryChannelLane, &BackfillFn)> {
        let reserved = is_reserved_label(interval);
        self.entries
            .iter()
            .find(|(v, lane, _)| {
                v == venue
                    && match reserved_label(*lane) {
                        Some(label) => label == interval,
                        None => !reserved,
                    }
            })
            .map(|(_, lane, f)| (*lane, f))
    }

    /// **Register one `Backfill` request as RUNNING**, for as long as the returned [`BackfillRunRegistration`]
    /// lives — `crate::server`'s `backfill_verb` holds it across the collector call, and its `Drop`
    /// removes the entry on every way out of that call, a panic included.
    ///
    /// The request gets the next id this process has not used. `window` is the request's own
    /// inclusive `(start, end)`, `peer` its connection's peer as the server sees it, and `lane` the
    /// lane [`Self::get_with_lane`] found it on.
    pub(crate) fn register(
        &self,
        venue: &str,
        symbol: &str,
        interval: &str,
        (start, end): (i64, i64),
        peer: Option<SocketAddr>,
        lane: HistoryChannelLane,
    ) -> BackfillRunRegistration<'_> {
        let mut state = self.running.lock();
        // The id is drawn UNDER the lock that orders the list, so the list stays in id order — the
        // order `ListBackfills` promises — however two connections race to register.
        state.next_id += 1;
        let request = Arc::new(BackfillRun {
            id: state.next_id,
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            interval: interval.to_string(),
            start,
            end,
            peer,
            lane,
            started_ms: vike_model::now_ms(),
            started: Instant::now(),
            cancelled: AtomicBool::new(false),
            boundaries: AtomicU64::new(0),
        });
        state.requests.push(Arc::clone(&request));
        BackfillRunRegistration { running: &self.running, request }
    }

    /// Every request running right now, in the order they began — `ListBackfills`' answer.
    pub(crate) fn running(&self) -> Vec<BackfillRunWire> {
        let now = Instant::now();
        self.running.lock().requests.iter().map(|r| r.listed(now)).collect()
    }

    /// **Raise the cancel flag of every running request on `venue`/`symbol`/`interval` whose lane
    /// can stop**, and say which it flagged and which it could not — `CancelBackfill`'s answer. It
    /// does NOT wait: each flagged request stops at its next chunk boundary, on its own thread.
    ///
    /// The series is matched EXACTLY, on the three strings the request carried. A request on a
    /// one-batch lane (`stops_at_a_chunk_boundary` answers `false`) is reported under `unstoppable`
    /// and its flag is NOT raised: it never asks the probe, so a raised flag would read as a stop
    /// that is never coming. A flag already raised is raised again and reported again — the verb is
    /// idempotent.
    pub(crate) fn cancel(&self, venue: &str, symbol: &str, interval: &str) -> BackfillCancelDone {
        let now = Instant::now();
        let state = self.running.lock();
        let mut done = BackfillCancelDone::default();
        for request in state
            .requests
            .iter()
            .filter(|r| r.venue == venue && r.symbol == symbol && r.interval == interval)
        {
            if stops_at_a_chunk_boundary(request.lane) {
                request.cancelled.store(true, Ordering::Release);
                done.flagged.push(request.listed(now));
            } else {
                done.unstoppable.push(request.listed(now));
            }
        }
        done
    }

    /// The entry the chart seed may use: keyless klines only (`seed_may_reach`), so opening a
    /// chart never starts a tick download, a funding fetch or a credentialed fetch.
    pub fn get_for_seed(&self, venue: &str) -> Option<&BackfillFn> {
        self.entries
            .iter()
            .find(|(v, lane, _)| v == venue && seed_may_reach(*lane))
            .map(|(_, _, f)| f)
    }

    fn venues_where(&self, keep: impl Fn(HistoryChannelLane) -> bool) -> Vec<&str> {
        self.entries.iter().filter(|(_, lane, _)| keep(*lane)).map(|(v, _, _)| v.as_str()).collect()
    }
}

impl std::fmt::Debug for BackfillTable {
    /// Venue names only — the closures have nothing printable.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackfillTable")
            .field("supported", &self.supported())
            .field("funding", &self.funding_supported())
            .finish()
    }
}

/// The registry of running requests a [`BackfillTable`] keeps — the module doc's last section
/// carries the lock argument.
#[derive(Default)]
struct Running {
    state: Mutex<RunningState>,
}

/// What the registry's one lock guards.
#[derive(Default)]
struct RunningState {
    /// The last id handed out; ids start at 1 and are never reused in a process.
    next_id: u64,
    /// Every request running now, in id order.
    requests: Vec<Arc<BackfillRun>>,
}

impl Running {
    /// The registry's lock, recovered if a holder panicked — see the module doc for why that is
    /// sound here, and why it must not panic: a [`BackfillRunRegistration`] takes it inside `Drop`, which may
    /// run during an unwind.
    fn lock(&self) -> MutexGuard<'_, RunningState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One `Backfill` request the registry holds while its collector runs.
///
/// Its fields are what the request carried plus counters the server keeps — and nothing more,
/// because a read-scope (observe) key reads them (`docs/decisions/0101-cancelling-a-backfill-is-a-control-verb-served-wherever-backfill-is.md`,
/// verdict 2, whose reopener is a field beyond that).
pub(crate) struct BackfillRun {
    id: u64,
    venue: String,
    symbol: String,
    interval: String,
    start: i64,
    end: i64,
    peer: Option<SocketAddr>,
    lane: HistoryChannelLane,
    /// Wall clock at registration, for the listing.
    started_ms: i64,
    /// Monotonic clock at registration, for the listing's elapsed time.
    started: Instant,
    /// Raised by an operator's cancel and never lowered — the half of the stop probe that is not
    /// the connection's.
    cancelled: AtomicBool,
    /// How many times the collector has asked its stop probe — one per chunk begun.
    boundaries: AtomicU64,
}

impl BackfillRun {
    /// Whether an operator's cancel has been raised on this request. Read WITHOUT the registry's
    /// lock, through the request's own handle — once per chunk boundary, by the collector's thread.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Count one chunk boundary: the collector is asking its stop probe.
    pub(crate) fn reached_a_boundary(&self) {
        self.boundaries.fetch_add(1, Ordering::Relaxed);
    }

    /// This request as the wire lists it, its elapsed time measured to `now`.
    fn listed(&self, now: Instant) -> BackfillRunWire {
        BackfillRunWire {
            id: self.id,
            venue: self.venue.clone(),
            symbol: self.symbol.clone(),
            interval: self.interval.clone(),
            start: self.start,
            end: self.end,
            peer: self.peer.map(|p| p.to_string()),
            started_ms: self.started_ms,
            elapsed_ms: u64::try_from(now.saturating_duration_since(self.started).as_millis())
                .unwrap_or(u64::MAX),
            lane: self.lane.name().to_string(),
            stoppable: stops_at_a_chunk_boundary(self.lane),
            cancelled: self.cancelled(),
            boundaries: self.boundaries.load(Ordering::Relaxed),
        }
    }
}

/// **A request's place in the registry, held for as long as its collector runs** — dropping it
/// removes the entry.
///
/// ⚠ **The removal is in `Drop`, and that placement is the whole point of the type** —
/// `vike_hub_protocol::limits::ConnSlot`'s idiom, and `crate::market_data::MarketDataSessionGuard`'s. A removal written as the last
/// statement after the collector call is correct on every ordinary return and LEAKS the entry when
/// the collector panics: the connection thread unwinds and dies, and the registry would list a
/// request nobody is running, forever, with a cancel that flags nothing that will ever stop. `Drop`
/// runs on the unwind too, and the lock it takes recovers from poison rather than panicking again.
pub(crate) struct BackfillRunRegistration<'t> {
    running: &'t Running,
    request: Arc<BackfillRun>,
}

impl BackfillRunRegistration<'_> {
    /// The registered request — the handle the stop probe reads the cancel flag through.
    pub(crate) fn request(&self) -> &BackfillRun {
        &self.request
    }
}

impl Drop for BackfillRunRegistration<'_> {
    fn drop(&mut self) {
        let id = self.request.id;
        self.running.lock().requests.retain(|r| r.id != id);
    }
}

/// The PRODUCTION table: **every venue-direct collector this daemon can dispatch**, each writing
/// through `store`, the SAME `Arc<HistoryStoreDataFusion>` the caller serves, and each fetching through
/// `remote` — the link to the gatewayhub, the one daemon that makes every venue call
/// (docs/decisions/0164-one-daemon-owns-every-venue-connection-vike-gatewayhub.md). This process
/// links no venue bridge for it and reads no venue credential.
///
/// ⚠ **It names NO venue, and that is 0059 Phase 3's whole point.** This was six hand-written
/// closures naming six `backfill_<venue>_klines` functions — the second of two independent copies
/// of one roster, the other being the supervisor's own `COLLECTORS` table (a since-deleted
/// `supervisor/registry.rs`), in a crate that cannot see this one. Both collapsed into one kline
/// registry — since docs/decisions/0094 a static of THIS file, and since decision 0164 the
/// gatewayhub's (`crates/vike-gatewayhub/src/rest/kline_sources.rs`'s `KLINE_SOURCES`, with
/// `FUNDING_SOURCES` beside it) — and this constructor FOLDS the client's copy of their ORDER
/// (`KLINE_VENUES`, `FUNDING_VENUES`): adding a venue costs one impl
/// in the venue's own bridge crate, one row in that static and one name in the client's roster,
/// nothing else here. What the fold could not do, while the supervisor lived (docs/decisions/0094
/// deleted it), was silently disagree with it about which fetcher a venue gets — the class of bug
/// the two copies made possible.
///
/// ⚠ **ORDER IS OBSERVABLE.** It is what the datahub's unknown-venue refusal prints
/// (`BackfillTable::supported` preserves it) and it is the order of
/// `vike_gatewayhub_client::history::KLINE_VENUES`, which the daemon's own registry must equal in
/// order (a test in the gatewayhub pins that). `crates/vike-datahub/tests/backfill_serve/backfill_roundtrip.rs`'s
/// `the_real_table_names_every_kline_venue` pins the rendered order here. This is the collectors'
/// own order — the three that shipped first, then the three 0059 Phase 2 dispatched — and a reorder
/// of either roster is a behaviour change, not an edit.
///
/// ⚠ **It named three of six until 0059 Phase 2**, while six collectors were written. Aster and
/// deribit already matched the dispatch shape and were reachable from nothing at all; hyperliquid
/// needed a one-symbol adapter. Nothing in the tree could see that, because every test near this
/// table walked from a row OUTWARD; `crates/vike-ops/tests/venues/collector_dispatch_gate.rs` is the walk
/// in the other direction and now compares the written collector modules to the ONE registry.
///
/// ⚠ **The per-venue spellings this comment used to argue about are GONE with the closures** — the
/// crate-root re-exports for binance/bybit/okx versus module paths for the other three, and
/// hyperliquid naming its `_by_symbol` ADAPTER rather than the collector proper. The adapter's
/// reason survives and has simply moved inside the seam: a one-symbol dispatch can only express
/// `coin == symbol`, which is right for every HL perp and WRONG for HL spot, so
/// the hyperliquid bridge's `KlineSourceHyperliquid::fetch` (`crates/bridges/hyperliquid/src/history/klines.rs`) REFUSES those spellings rather than
/// guessing a coin, fetching the wrong book and spending the commit key that would make a
/// corrective re-fetch a silent zero-row success. (The refusal now crosses the hop as
/// `SourceError::Refused` with its text unchanged.)
///
/// ⚠ **`BackfillTable`'s own TYPE stays feature-free** — the fold happens here, inside
/// `backfill-serve`, and produces the same feature-free entries it always did (a venue string and
/// a `Box<dyn Fn…>`, now tagged with a [`HistoryChannelLane`]). No
/// `vike_backfill` name reaches the struct's signature, so `server.rs` still dispatches through it
/// on every build and a default server's dependency tree is still collector-free. Folding a
/// `Box<dyn KlineSource>` into the table's type instead would have undone that, which is the one
/// way an otherwise-correct version of this refactor goes wrong.
///
/// ORDER is `KLINE_VENUES`' declared order, then the two hand-written rows (dukascopy's, then
/// oanda's), which is what the unknown-venue error prints — see the ORDER note above, and
/// `tests/backfill_serve/backfill_roundtrip.rs`'s `the_real_table_names_every_kline_venue`, which pins the rendered
/// list. (It said the `Welcome` frame advertises this order too; `crate::server`'s
/// `served_features` carries no venue list at all.)
///
/// ⚠ **A source is built PER REQUEST, and holds one connection for it.** Every row builds its
/// `vike_gatewayhub_client::history` source inside the collector, so a request is one lazily dialled
/// connection to the gatewayhub (a request whose every day is stored dials nothing) and the daemon's
/// per-connection state — the OANDA token's read-once memo — lives exactly as long as the request.
/// A source shared across requests would keep that state alive between them.
///
/// ⚠ **The stop probe is NOT handed to a remote fetch.** The in-process rows never gave one to the
/// venue call: a one-batch row ignores the probe and a chunked row hands it to the ingest, which
/// asks it between chunks and never inside one. The remote sources could stop a fetch that is in
/// flight (`GatewayTicks::fetcher`, `KlineSourceGateway::with_stop`), but a cancel that lands inside a
/// fetch would then surface as that chunk's fetch ERROR where the ingest says `stopped:` — a change
/// of wording and of behaviour in a path an operator reads (`CancelBackfill`), which this rewiring
/// does not make.
///
/// Behind `backfill-serve`: this feature is what turns on the store-touching ingest
/// (`vike-backfill`); a default or plain `datafusion-serve` build carries none of it. Every row takes
/// the plain pager, whose internal paging/pacing is already venue-safe (the daemon's); the
/// `_paced` twins and their per-process pace file belonged to the one-shot CLI programs, which
/// docs/decisions/0094 deleted.
///
/// ⚠ **The FUNDING lane is folded here too**, from `FUNDING_VENUES`, and it is what replaced the
/// `funding_rate_backfill` program (docs/decisions/0094): each row becomes a
/// [`HistoryChannelLane::Funding`] entry, ingested by `vike_backfill::funding_rate::backfill_funding_rate`
/// through `store` into `kind=perp_metrics` (decision 0328). Those entries answer only a request
/// whose interval IS the reserved `funding` label, so they appear in [`BackfillTable::funding_supported`] and in
/// neither [`BackfillTable::supported`] nor the chart seed's set.
///
/// ⚠ **The TICK lane is ONE HAND-WRITTEN ROW, not a fold — the row before the last.** Dukascopy
/// carries no `KlineSource` impl to fold a registry over: its fetch is already `(symbol, start_ms,
/// end_ms) -> Vec<TickQuote>`, with no one-symbol seam left to adapt
/// (`crates/vike-ops/tests/venues/collector_dispatch_gate.rs`'s `written_kline_collectors` doc says why).
/// So its [`HistoryChannelLane::TickBars`] entry composes the gatewayhub's tick fetch
/// (`vike_gatewayhub_client::history::GatewayTicks`, which the daemon answers with the keyless `.bi5`
/// fetch) with `vike_backfill::venues::dukascopy::backfill_quotes_then_bars` (store the ticks as
/// quotes, then resample to `interval` bars) directly — the way every kline venue's row did before
/// the registry existed to fold. It answers a `Backfill` request naming dukascopy at any BAR interval (never the reserved
/// `funding` label); [`BackfillTable::get_for_seed`] still restricts the chart seed to
/// [`HistoryChannelLane::Klines`], so a chart open still cannot reach it.
///
/// ⚠ **…and the CREDENTIALED lane is the three rows after it, hand-written for the same kind of reason
/// and one more.** OANDA's, IG's and cTrader's sources DO implement `KlineSource` (the daemon's, behind its
/// `FetchCredentialed` verb), but they spend a credential, so none can be a keyless roster entry —
/// and it must not be: a roster row is a [`HistoryChannelLane::Klines`] entry, the lane the chart seed
/// reaches, and a chart open must never make the daemon spend the operator's token or log in
/// (docs/decisions/0097-the-datahub-reads-one-practice-token-for-a-credentialed-history-lane.md,
/// verdict 3, and decision 0194). So each is ONE [`HistoryChannelLane::CredentialedKlines`] row built by
/// [`credentialed_klines_row`] over `vike_gatewayhub_client::history::KlineSourceGateway::credentialed`:
/// it answers a `Backfill` for oanda, ig or ctrader at a bar interval, it is in [`BackfillTable::supported`]
/// (appended after dukascopy, oanda's, ig's, then ctrader's — the order the unknown-venue refusal prints), and it
/// is in neither [`BackfillTable::seed_supported`] nor the reach of [`BackfillTable::get_for_seed`].
/// `crates/vike-ops/tests/venues/collector_dispatch_gate.rs`'s `CREDENTIALED_ROWS` is where the
/// venues allowed a hand-written kline row are declared.
///
/// ⚠ **The oanda `account` row ADDRESSES the token and arms nothing here.** A credential belongs to
/// its account (decision 0156 item 6), so the daemon finds the token by the row — the ONE active
/// unlabelled oanda account at tier `demo` — and reads its `tier` and `active` for that and nothing
/// else (`crates/bridges/oanda/src/credentialed_klines.rs`'s `oanda_history_credentials`). What the row
/// arms is ORDERS, through `vike_tradehub_core::make_engine`, and this lane places none. The lane's gates
/// are the key's presence on that account and the `Scope::Write` scope of the verb that reaches it.
#[cfg(feature = "backfill-serve")]
pub fn real_backfill_table(
    store: std::sync::Arc<vike_store::HistoryStoreDataFusion>,
    remote: GatewayLink,
) -> BackfillTable {
    use vike_gatewayhub_client::history::{
        FUNDING_VENUES, FundingRateSourceGateway, GatewayTicks, KLINE_VENUES, KlineSourceGateway,
        OptionTradeSourceGateway,
    };

    let mut table = BackfillTable::new(
        KLINE_VENUES
            .iter()
            .copied()
            .map(|venue| {
                let store = std::sync::Arc::clone(&store);
                let remote = remote.clone();
                // One fetch and one commit per request: no boundary to stop at, so the stop probe
                // is not asked (`BackfillFn`'s doc).
                let collect: BackfillFn = Box::new(move |symbol, interval, start, end, _| {
                    let source = KlineSourceGateway::new(remote.clone(), venue);
                    vike_backfill::kline_source::backfill_kline_source(
                        &store, &source, symbol, interval, start, end,
                    )
                    .map_err(|e| e.carried())
                });
                (venue.to_string(), collect)
            })
            .collect(),
    );
    for venue in FUNDING_VENUES {
        let store = std::sync::Arc::clone(&store);
        let remote = remote.clone();
        table = table.with(
            venue,
            HistoryChannelLane::Funding,
            // One batch per request, like the kline fold above: the stop probe is not asked.
            Box::new(
                move |symbol: &str, _interval: &str, start: i64, end: i64, _: &dyn Fn() -> bool| {
                    let source = FundingRateSourceGateway::new(remote.clone(), venue);
                    vike_backfill::funding_rate::backfill_funding_rate(
                        &store, &source, symbol, start, end,
                    )
                    .map_err(|e| e.carried())
                },
            ),
        );
    }
    let tick_store = std::sync::Arc::clone(&store);
    let tick_remote = remote.clone();
    let table = table.with(
        vike_backfill::venues::dukascopy::VENUE,
        HistoryChannelLane::TickBars,
        // CHUNKED: the request's stop probe goes to the ingest, which asks it between chunks.
        Box::new(
            move |symbol: &str,
                  interval: &str,
                  start: i64,
                  end: i64,
                  should_stop: &dyn Fn() -> bool| {
                // Stored under the USER name the request carries, fetched by the datafeed's own name.
                let wire =
                    dukascopy_history_refusal(symbol).map_err(|why| format!("refused: {why}"))?;
                let ticks = GatewayTicks::new(tick_remote.clone());
                vike_backfill::venues::dukascopy::backfill_quotes_then_bars_in(
                    &tick_store,
                    symbol,
                    interval,
                    &dukascopy_history_market(symbol),
                    start,
                    end,
                    should_stop,
                    |store_name, from_ms, to_ms| {
                        let mut quotes = ticks.fetch_quotes_range(&wire, from_ms, to_ms, None)?;
                        // A row carries its series' name, as the `.bi5` import stamps it.
                        for quote in &mut quotes {
                            quote.symbol = store_name.into();
                        }
                        Ok(quotes)
                    },
                )
                .map_err(|e| e.carried())
            },
        ),
    );
    // The MARKET-RULES row: the prediction-market venue's archived rules texts (`symbol` = the series'
    // collector: `archive`, every closed market, or ONE recurring series by its slug stem, `btc-updown-5m`,
    // whose name must state its window length), a settled UTC day at a time. CHUNKED: the request's stop probe
    // goes to the ingest, which asks it at the top of every day. Reached only by the reserved `rules` label
    // (`reserved_label`), never by a bar request or the chart seed.
    let rules_store = std::sync::Arc::clone(&store);
    let rules_remote = remote.clone();
    let table = table.with(
        vike_gatewayhub_client::history::MARKET_RULES_VENUE,
        HistoryChannelLane::MarketRules,
        Box::new(
            move |collector: &str,
                  _interval: &str,
                  start: i64,
                  end: i64,
                  should_stop: &dyn Fn() -> bool| {
                use vike_data::text_log::POLYMARKET_RULES_ARCHIVE_COLLECTOR;
use vike_model::Feed;
                if collector != POLYMARKET_RULES_ARCHIVE_COLLECTOR {
                    vike_catalog::polymarket_family_minutes(collector).map_err(|why| {
                        format!(
                            "refused: a backfill of the market rules writes the archive series \
                             (`polymarket:{POLYMARKET_RULES_ARCHIVE_COLLECTOR}:rules`, every closed \
                             market) or one recurring series named by its slug stem \
                             (`polymarket:btc-updown-5m:rules`), not `{collector}`: {why}; nothing \
                             was fetched or written"
                        )
                    })?;
                }
                let source = vike_gatewayhub_client::history::MarketRulesSourceGateway::new(
                    rules_remote.clone(),
                );
                vike_backfill::market_rules::backfill_market_rules(
                    &rules_store,
                    &source,
                    (Feed::PolymarketRules, collector),
                    start,
                    end,
                    should_stop,
                )
                .map_err(|e| e.carried())
            },
        ),
    );
    let presence_link = remote.clone();
    let option_remote = remote.clone();
    let ig_remote = remote.clone();
    let ig_presence_link = remote.clone();
    let ctrader_remote = remote.clone();
    let ctrader_presence_link = remote.clone();
    let (venue, collect) = credentialed_klines_row(
        std::sync::Arc::clone(&store),
        move || KlineSourceGateway::credentialed(remote.clone(), "oanda"),
        oanda_history_refusal,
        oanda_chunk_days,
    );
    // ...and the history-channels read's PRESENCE probe for that row: a word per request, never a
    // value (decision 0102), asked of the gatewayhub that holds the credential. Keyed by the venue
    // the row was just built under, so the two cannot name different strings.
    let table = table
        .with(&venue, HistoryChannelLane::CredentialedKlines, collect)
        .with_credential_probe(&venue, gateway_credential_probe(presence_link, &venue));
    // IG's row, the second of the credentialed lane (decision 0194): the same chunked ingest at the
    // width of IG's own pinned table, the same presence probe (asked of the gatewayhub, which finds
    // all three of the demo account's fields or says which are missing).
    let (venue, collect) = credentialed_klines_row(
        std::sync::Arc::clone(&store),
        move || KlineSourceGateway::credentialed(ig_remote.clone(), "ig"),
        ig_history_refusal,
        ig_chunk_days,
    );
    let table = table
        .with(&venue, HistoryChannelLane::CredentialedKlines, collect)
        .with_credential_probe(&venue, gateway_credential_probe(ig_presence_link, &venue));
    // cTrader's row, the third of the credentialed lane (decision 0194 for the session, and its cTrader
    // block for what differs): built by the SAME function over the same kind of remote source. The
    // gatewayhub dials a read-only session of its own with the demo account's OAuth grant, so the datahub
    // holds no key here either, and the presence probe asks that gatewayhub whether the token pair is
    // stored.
    let option_store = std::sync::Arc::clone(&store);
    let finer_store = std::sync::Arc::clone(&store);
    let (venue, collect) = credentialed_klines_row(
        store,
        move || KlineSourceGateway::credentialed(ctrader_remote.clone(), "ctrader"),
        ctrader_history_refusal,
        ctrader_chunk_days,
    );
    let table = table
        .with(&venue, HistoryChannelLane::CredentialedKlines, collect)
        .with_credential_probe(&venue, gateway_credential_probe(ctrader_presence_link, &venue));
    // The OPTION-TRADES row, last: the options surface's public trade log (`symbol` = the venue's
    // currency), a settled UTC day at a time with the hourly chain derived from it. CHUNKED: the request's
    // stop probe goes to the ingest, which asks it at the top of every day. Reached only by the reserved
    // `option-trades` label (`reserved_label`), never by a bar request or the chart seed.
    table
        .with(
            vike_gatewayhub_client::history::OPTION_TRADE_VENUE,
            HistoryChannelLane::OptionTrades,
            Box::new(
                move |currency: &str,
                      _interval: &str,
                      start: i64,
                      end: i64,
                      should_stop: &dyn Fn() -> bool| {
                    let source = OptionTradeSourceGateway::new(option_remote.clone());
                    vike_backfill::option_trades::backfill_option_trades(
                        &option_store,
                        &source,
                        currency,
                        start,
                        end,
                        should_stop,
                    )
                    .map_err(|e| e.carried())
                },
            ),
        )
        .with_bars_from_finer(bars_from_finer_build(finer_store))
}

/// **The build of OANDA's coarser bars after a fetch of its `5s` series** ([`BarsFromFinerFn`]), over the fetch's
/// window: every interval the store keeps of the symbol that `5s` bars build, through `vike_backfill::bars_from_finer`'s
/// `bars_from_finer`, the code `store bars-from-finer` runs. A symbol with no such series builds nothing and reads no
/// list; otherwise its market is its kept row's (an FX pair's `4h` and `1d` cut by its day, decision 0329), and a
/// symbol the kept list does not carry is refused, never built on the UTC day.
#[cfg(feature = "backfill-serve")]
fn bars_from_finer_build(
    store: std::sync::Arc<vike_store::HistoryStoreDataFusion>,
) -> BarsFromFinerFn {
    use vike_backfill::bars_from_finer::{FinerSource, bars_from_finer, intervals_from_finer};
    Box::new(move |venue: &str, symbol: &str, interval: &str, window: (i64, i64)| {
        let Some(source) = FinerSource::of_fetch(venue, interval) else { return Ok(0) };
        let intervals = intervals_from_finer(&store, source, symbol).map_err(|e| e.to_string())?;
        if intervals.is_empty() {
            return Ok(0);
        }
        let rows = vike_catalog::kept_list(venue).unwrap_or_default();
        let row = vike_catalog::kept_row_of_store_name(&rows, venue, symbol)?;
        let market = vike_catalog::trading_calendar(venue, Some(row))
            .unwrap_or(vike_venues::SessionCalendar::ALWAYS_OPEN);
        let reports = bars_from_finer(&store, source, symbol, &market, &intervals, window, false)
            .map_err(|e| e.to_string())?;
        Ok(reports.iter().map(|r| r.written as u64).sum())
    })
}

/// The credential-store name of tardis' key, held on THIS box from its boot and asked per request (the vendor's first
/// day of each month is a keyless sample, so an absent key still fetches those).
pub const TARDIS_API_KEY: &str = "TARDIS_API_KEY";
/// The credential-store name of databento's key, held on THIS box from its boot and asked per request; required.
pub const DATABENTO_API_KEY: &str = "DATABENTO_API_KEY";
/// The credential-store name of data.vike.io's archive key (its `X-API-Key`, the events API's too), held on THIS box
/// from its boot and asked per request; required: every day file and page 401s without it.
pub const VIKE_ARCHIVE_API_KEY: &str = "VIKE_ARCHIVE_API_KEY";

/// **The DATA VENDORS' rows** (the owner's «ок через datahub» of 2026-11-28: only the datahub writes market data, so
/// tardis', databento's and yahoo's history is fetched here, not by a standalone bin): each answers a `Backfill`
/// whose `venue` is the vendor and whose `market` is the vendor's own word for what it fetches, and stores under
/// `venue=<vendor>/market=<market>` (`vike_store::HistoryStoreDataFusion::in_market`).
///
/// - **tardis**: `market` is the exchange id (`binance-futures`), read through
///   `vike_backfill::tardis::exchange::row_of`; the symbol is the series' STORE name (`BTCUSDT.P`, decision 0290). For a
///   venue's market the kept row of that name on the venue's list ([`history_row`]) gives what tardis is asked by (its
///   `raw_symbol`), and its contract must be a product of the id (`TardisProduct::admits`), so spot and perpetual are two
///   series fetched from two ids; for an exchange no bridge trades, the symbol is tardis' own. The interval is
///   `trades`, `quotes`, `book`, or a bar step (the trades, resampled into the `source=tardis` lane).
/// - **databento**: `market` is the dataset (`GLBX.MDP3`); a consolidated one (`DBEQ.*`, `EQUS.*`) is refused. One
///   settled UTC day per request, through a scratch directory under the project's `tmp/`.
/// - **yahoo**: `market` is an optional MIC override; without it the chart's `exchangeName` names it, and an index
///   has none.
/// - **vike-archive** (data.vike.io's Polymarket archive): `market` is `polymarket` (the flat day files) or one
///   asset-tenor family (`btc-5m`), the symbol a token id or `all`, the interval `book`, `trade`, `quote` or `all`
///   (`vike_backfill::vike_archive::client::archive_ask`). Its rows are Polymarket's own, under `venue=polymarket`
///   with no `market=`; the address is the archive's published root.
/// - **vike-events** (data.vike.io's live events API, the archive's key): `market` is `polymarket`, the symbol a token
///   id, the interval `book`, `trade`, `quote` or `all` (`vike_backfill::events_api::events_ask`); each ended day is
///   paged on its own, the same `venue=polymarket` series.
/// - **coinbase** (Coinbase Exchange's public candles, keyless): no `market`, the symbol `USDT-USD` and the interval
///   `1d` alone, the USDT→USD rate; its ended days land in the rate's lane, `user-coinbase:binance:USDTUSD:1d`, the
///   series a backtest reads when its profile names it (`vike_backfill::coinbase`'s module doc). The keep-fresh entry
///   `coinbase:USDT-USD:1d` asks this row.
///
/// The keys are asked of `keys`, one scoped name per request (the tool feeds' rule), and answered from the read the
/// datahub's boot made of them (`crates/vike-boot/src/lib.rs`'s `boot`, step 3), so a key stored after start is used
/// from the datahub's next start; a value reaches no log or error. A vendor's base address is its `venue_url` row,
/// read once here; a box whose row is missing mounts the vendor and answers each request with why.
#[cfg(feature = "backfill-serve")]
pub fn with_vendor_rows(
    table: BackfillTable,
    store: &std::sync::Arc<vike_store::HistoryStoreDataFusion>,
    settings_dir: Option<&std::path::Path>,
    keys: std::sync::Arc<dyn crate::tool_feeds::ToolFeedKeyReader>,
    tmp_root: std::path::PathBuf,
) -> BackfillTable {
    use vike_backfill::provider_market::RefusalBackfillProviderMarket;
    let base_of = |vendor: &str| -> Result<String, CarriedRefusal> {
        let unread = |why: String| RefusalBackfillProviderMarket::VendorAddressUnread {
            vendor: vendor.to_string(),
            why,
        };
        let dir =
            settings_dir.ok_or_else(|| unread("no settings directory".to_string()).carried())?;
        vendor_base(dir, vendor).map_err(|why| unread(why).carried())
    };
    let (tardis_store, tardis_keys, tardis_base) =
        (std::sync::Arc::clone(store), std::sync::Arc::clone(&keys), base_of("tardis"));
    let tardis: VendorFn = Box::new(move |ask, should_stop| {
        let exchange = vendor_market(ask, "tardis", "tardis:binance-futures:BTCUSDT.P:1m")?;
        let wire = tardis_wire_symbol(exchange, ask.symbol, history_row)?;
        let key = vendor_key(tardis_keys.as_ref(), TARDIS_API_KEY)?;
        vike_backfill::tardis::ingest::backfill_tardis(
            &tardis_store,
            tardis_base.as_ref().map_err(Clone::clone)?,
            key.as_ref().map(|k| k.expose().as_str()),
            (exchange, ask.symbol, &wire),
            ask.interval,
            (ask.start, ask.end),
            should_stop,
        )
        .map_err(|e| e.carried())
    });
    let (archive_store, archive_keys) =
        (std::sync::Arc::clone(store), std::sync::Arc::clone(&keys));
    let archive: VendorFn = Box::new(move |ask, should_stop| {
        use vike_backfill::vike_archive::client::{VENDOR, archive_ask, backfill_archive};
        let market = vendor_market(ask, VENDOR, "vike-archive:polymarket:<token id>:book")?;
        let archive = archive_ask(market, ask.symbol, ask.interval).map_err(|e| e.carried())?;
        let key = vendor_key(archive_keys.as_ref(), VIKE_ARCHIVE_API_KEY)?.ok_or_else(|| {
            RefusalBackfillProviderMarket::VendorKeyMissing {
                key: VIKE_ARCHIVE_API_KEY.to_string(),
            }
            .carried()
        })?;
        backfill_archive(
            &archive_store,
            (vike_backfill::vike_archive::DEFAULT_BASE, key.expose()),
            &archive,
            (ask.start, ask.end),
            vike_model::now_ms(),
            should_stop,
        )
        .map_err(|e| e.carried())
    });
    let (events_store, events_keys) = (std::sync::Arc::clone(store), std::sync::Arc::clone(&keys));
    let events: VendorFn = Box::new(move |ask, should_stop| {
        use vike_backfill::events_api::{DEFAULT_BASE, VENDOR, backfill_events, events_ask};
        let market = vendor_market(ask, VENDOR, "vike-events:polymarket:<token id>:all")?;
        let events = events_ask(market, ask.symbol, ask.interval).map_err(|e| e.carried())?;
        let key = vendor_key(events_keys.as_ref(), VIKE_ARCHIVE_API_KEY)?.ok_or_else(|| {
            RefusalBackfillProviderMarket::VendorKeyMissing {
                key: VIKE_ARCHIVE_API_KEY.to_string(),
            }
            .carried()
        })?;
        let window = (ask.start, ask.end);
        backfill_events(
            &events_store,
            (DEFAULT_BASE, key.expose()),
            &events,
            window,
            vike_model::now_ms(),
            should_stop,
        )
        .map_err(|e| e.carried())
    });
    let (databento_store, databento_base) = (std::sync::Arc::clone(store), base_of("databento"));
    let databento: VendorFn = Box::new(move |ask, should_stop| {
        let dataset = vendor_market(ask, "databento", "databento:GLBX.MDP3:ES:1m")?;
        vike_backfill::databento::dataset::market_of(dataset).map_err(|e| e.carried())?;
        let kind =
            vike_backfill::databento::databento_kind(ask.interval).map_err(|e| e.carried())?;
        let key = vendor_key(keys.as_ref(), DATABENTO_API_KEY)?.ok_or_else(|| {
            RefusalBackfillProviderMarket::VendorKeyMissing { key: DATABENTO_API_KEY.to_string() }
                .carried()
        })?;
        let scratch =
            vike_paths::scratch::ScratchDir::create_in(&tmp_root, "databento").map_err(|e| {
                let vendor = "databento".to_string();
                RefusalBackfillProviderMarket::VendorScratchFailed { vendor, why: e.to_string() }
                    .carried()
            })?;
        let base = databento_base.as_ref().map_err(Clone::clone)?;
        vike_backfill::databento::backfill_days(
            &databento_store,
            (base, key.expose()),
            (dataset, ask.symbol),
            &kind,
            (ask.start, ask.end),
            vike_model::now_ms(),
            scratch.path(),
            should_stop,
        )
        .map_err(|e| e.carried())
    });
    let (yahoo_store, yahoo_base) = (std::sync::Arc::clone(store), base_of("yahoo"));
    let yahoo: VendorFn = Box::new(move |ask, should_stop| {
        if should_stop() {
            let refusal = RefusalBackfillProviderMarket::VendorStopped {
                vendor: "yahoo".to_string(),
                word: ask.market.unwrap_or_default().to_string(),
                symbol: ask.symbol.to_string(),
                day: vike_model::time::epoch_ms_to_utc_date(ask.start),
                written: 0,
            };
            return Err(refusal.carried());
        }
        vike_backfill::eod::backfill_yahoo(
            &yahoo_store,
            yahoo_base.as_ref().map_err(Clone::clone)?,
            (ask.market, ask.symbol, ask.interval),
            (ask.start, ask.end),
        )
        .map_err(|e| e.carried())
    });
    // Coinbase's USDT→USD daily rate, a data PROVIDER into the rate's lane (`vike_backfill::coinbase`'s module doc).
    let (coinbase_store, coinbase_base) =
        (std::sync::Arc::clone(store), base_of(vike_backfill::coinbase::VENDOR));
    let coinbase: VendorFn = Box::new(move |ask, should_stop| {
        vike_backfill::coinbase::backfill_usdt_rate(
            &coinbase_store,
            coinbase_base.as_ref().map_err(Clone::clone)?,
            (ask.market, ask.symbol, ask.interval),
            (ask.start, ask.end),
            vike_model::now_ms(),
            should_stop,
        )
        .map_err(|e| e.carried())
    });
    table
        .with_vendor("tardis", tardis)
        .with_vendor("databento", databento)
        .with_vendor("yahoo", yahoo)
        .with_vendor(vike_backfill::coinbase::VENDOR, coinbase)
        .with_vendor(vike_backfill::vike_archive::client::VENDOR, archive)
        .with_vendor(vike_backfill::events_api::VENDOR, events)
}

/// **data.vike.io's pass for the keep-fresh scheduler** (`config.datahub_renew`'s `vikedata:hyperliquid` entry):
/// the collector's SCHEDULED run, in-process — `vike_backfill::vikedata_backfill_cli`'s `polled` over
/// `vike_backfill::vikedata::scheduled_windows`, then its `fetch_attempts` — into `store`, the store the server
/// serves. data.vike.io is a data PROVIDER, never a venue: it is asked at its published root
/// (`vike_backfill::vikedata::VIKEDATA_BASE`), with the collector's own key (`VIKE_API_KEY`, named by
/// `vike_backfill::vikedata_backfill_cli::API_KEY_ENV`, so its one registry row stays the collector's) read from
/// THIS box's store at each run, the tool feeds' scoped read.
///
/// WHAT it fetches is `config`'s three `config.vikedata_hl_*` rows and nothing else (the timer's own reader): the
/// cohort ladders over each of the run's last `days` complete UTC days, the bars and the settled funding over their
/// span, funding only for the symbols `config.vikedata_hl_funding` names; an unset row polls nothing, and a run whose
/// rows name nothing at all says so at `warn` and fetches nothing, as the timer's run does.
#[cfg(feature = "backfill-serve")]
pub fn vikedata_pass(
    store: std::sync::Arc<vike_store::HistoryStoreDataFusion>,
    keys: std::sync::Arc<dyn crate::tool_feeds::ToolFeedKeyReader>,
    config: vike_config::Config,
) -> crate::renew::VikedataPass {
    use vike_backfill::vikedata_backfill_cli::{
        API_KEY_ENV, DEFAULT_EXCHANGE, fetch_attempts, polled,
    };
    use vike_config::datahub_renew::DATAHUB_RENEW_VIKEDATA;
    Box::new(move |now_ms: i64, days: u32, report: &mut dyn FnMut(String, Result<u64, String>)| {
        let windows = vike_backfill::vikedata::scheduled_windows(now_ms.div_euclid(1_000), days)
            .map_err(|e| e.to_string())?;
        let attempts = polled(&config, &windows, None, None).map_err(|r| r.to_string())?;
        if attempts.is_empty() {
            // As the timer's own run: unset rows poll nothing, by design; said, never a failure.
            tracing::warn!(
                "vike-datahub renew: {DATAHUB_RENEW_VIKEDATA} is listed, but no config.vikedata_hl_* row names \
                 anything to poll"
            );
            return Ok(());
        }
        let key = vendor_key(keys.as_ref(), API_KEY_ENV).map_err(|r| r.to_string())?.ok_or_else(
            || {
                let key = API_KEY_ENV.to_string();
                vike_backfill::provider_market::RefusalBackfillProviderMarket::VendorKeyMissing {
                    key,
                }
                .to_string()
            },
        )?;
        let auth = (key.expose().as_str(), vike_backfill::vikedata::VIKEDATA_BASE);
        fetch_attempts(&attempts, &store, auth, DEFAULT_EXCHANGE, &mut |attempt, outcome| {
            let name = format!("{DATAHUB_RENEW_VIKEDATA} {}", attempt.label());
            report(name, outcome.map(|(rows, _)| rows as u64).map_err(|r| r.to_string()));
        });
        Ok(())
    })
}

/// The `market` a vendor's request must name, or its refusal with the spelling of one (`example`).
#[cfg(feature = "backfill-serve")]
fn vendor_market<'a>(
    ask: &VendorAsk<'a>,
    vendor: &str,
    example: &str,
) -> Result<&'a str, CarriedRefusal> {
    ask.market.ok_or_else(|| {
        vike_backfill::provider_market::RefusalBackfillProviderMarket::VendorMarketMissing {
            vendor: vendor.to_string(),
            example: example.to_string(),
        }
        .carried()
    })
}

/// **What tardis is asked for the series stored as `symbol` under `exchange`'s market**: for a venue's market, the
/// `raw_symbol` of the venue's kept row of that store name (`kept_row`: [`history_row`] in production), refused when
/// the row's contract is no product of the id (a perpetual is never fetched from a spot id); for an exchange no bridge
/// trades, `symbol` itself.
#[cfg(feature = "backfill-serve")]
fn tardis_wire_symbol(
    exchange: &str,
    symbol: &str,
    kept_row: impl Fn(&str, &str) -> Result<vike_model::Instrument, String>,
) -> Result<String, CarriedRefusal> {
    let (market, product) =
        vike_backfill::tardis::exchange::row_of(exchange).map_err(|e| e.carried())?;
    let Some(venue) = market.venue() else { return Ok(symbol.to_string()) };
    let row = kept_row(venue.word(), symbol).map_err(CarriedRefusal::from)?;
    if !product.admits(&row.contract) {
        let refusal =
            vike_backfill::provider_market::RefusalBackfillProviderMarket::TardisIdListsNoSuchProduct {
                exchange: exchange.to_string(),
                symbol: symbol.to_string(),
                venue: venue.word().to_string(),
            };
        return Err(refusal.carried());
    }
    Ok(row.raw_symbol)
}

/// One vendor key, read on THIS box: `None` when the store holds none.
#[cfg(feature = "backfill-serve")]
fn vendor_key(
    keys: &dyn crate::tool_feeds::ToolFeedKeyReader,
    name: &str,
) -> Result<Option<vike_model::secret::Secret<String>>, CarriedRefusal> {
    use crate::tool_feeds::ToolFeedKeyRead;
    match keys.read(name) {
        ToolFeedKeyRead::Present(key) => Ok(Some(key)),
        ToolFeedKeyRead::Absent => Ok(None),
        ToolFeedKeyRead::Unreadable => Err(
            vike_backfill::provider_market::RefusalBackfillProviderMarket::VendorKeyUnreadable {
                key: name.to_string(),
            }
            .carried(),
        ),
    }
}

/// A vendor's `venue_url` history address (the release's seed on a store that has none), or why not in words.
#[cfg(feature = "backfill-serve")]
fn vendor_base(settings_dir: &std::path::Path, vendor: &str) -> Result<String, String> {
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType};
    let rows = vike_secrets::venue_url::read_venue_urls(settings_dir).map_err(|e| e.to_string())?;
    vike_secrets::venue_url::venue_urls_of(&rows, vendor)
        .url(UrlType::Live, UrlChannel::History, UrlProtocol::Rest, "")
        .map(str::to_string)
        .map_err(|e| e.to_string())
}

/// **One [`HistoryChannelLane::CredentialedKlines`] row: `(venue, collector)` for a `KlineSource` the
/// gatewayhub answers with a credential it holds**, fetched a UTC day at a time through
/// `vike_backfill::kline_source::backfill_kline_source_chunked` once `refuse` has passed the
/// request. [`real_backfill_table`] builds OANDA's from a session-scoped
/// `vike_gatewayhub_client::history::KlineSourceGateway::credentialed` and `oanda_history_refusal`; a
/// test builds one over a fake source through this SAME body, which is why it takes the source's
/// constructor rather than naming it.
///
/// - **The venue is the SOURCE's own** (`KlineSource::venue`), read once here from an instance that
///   is built and dropped without being fetched from — a remote source dials lazily, so nothing
///   reaches the gatewayhub — the way the roster fold takes each row's. The table key and the store
///   partition the chunked ingest writes under are then the same string by construction.
/// - **`refuse` is asked FIRST**, before a manifest is read, the gatewayhub is dialled or the venue
///   is asked, and whatever it names (`Err`) is a refusal of the whole request. It is for what would be
///   STORED wrongly rather than fetched wrongly — a second spelling of one instrument, a sparse
///   series under a dense label — which is this daemon's to decide: the source returns what the
///   venue serves. What it admits (`Ok`) is the venue's own name of the instrument, its WIRE name
///   (decision 0290): the series is stored under the name the request carries (the user name, which is
///   the store name) and the venue is asked by the wire name alone (`WireNamed`).
/// - **The chunked ingest, never the per-window one.** A credentialed history is years of
///   sub-minute bars, and `vike_backfill::kline_source::backfill_kline_source_chunked`'s own doc
///   carries why one series must take ONE of the two ingests. The request's stop probe goes with
///   it, so a request whose client has gone stops at the next day boundary rather than running its
///   years out — the incident `docs/superpowers/specs/2026-10-01-backfill-cancel-on-client-drop-design.md`
///   was written from was this lane.
/// - ⚠ **A source PER REQUEST, and the request is the SESSION** — docs/decisions/0097's verdict 2 in
///   so many words: the credential is read when a request arrives and dropped when it ends. The
///   read is the gatewayhub's now, and it is made once per CONNECTION: a remote source holds one
///   lazily dialled connection for its life, and the ingest fetches once per day chunk, so a
///   source shared across requests (or a connection per chunk) would read the store once per DAY or
///   keep the token between requests. Each call builds its source from `source_for` instead: the
///   daemon reads the store when the request's first chunk needs a fetch (a request whose days
///   are all stored or unsettled dials nothing and reads nothing), and the source — with its
///   connection, and so the daemon's one copy of the token — is dropped when the call returns. A key
///   stored, rotated or removed between requests is what the next one sees.
///
/// - **`chunk_days` is the chunk's width in whole UTC days, a pure function of the interval and the
///   lane's own table** (`vike_backfill::kline_source::backfill_kline_source_chunked`'s `chunk_days`):
///   OANDA's row passes one for every interval, which is byte for byte the day-a-chunk ingest this
///   function had before the knob; IG's passes `ig_chunk_days`. ⚠ A series' width is part of its
///   key identity, so a lane's table changes only with the series deleted and fetched again.
///
/// Errors are the ingest's own text, and `refuse`'s under the same `refused: ` prefix a
/// `CollectError::Refused` prints. The two token refusals are the daemon's, carried over the hop as
/// `SourceError::Refused` with their text unchanged, and every string the source composes from the
/// wire is masked of the token before it can become one (`crates/bridges/oanda/src/history/klines.rs`'s
/// module doc).
#[cfg(feature = "backfill-serve")]
pub fn credentialed_klines_row<S>(
    store: std::sync::Arc<vike_store::HistoryStoreDataFusion>,
    source_for: impl Fn() -> S + Send + Sync + 'static,
    refuse: fn(&str, &str, i64, i64) -> Result<String, String>,
    chunk_days: fn(&str) -> u32,
) -> (String, BackfillFn)
where
    S: vike_data::source::KlineSource + 'static,
{
    let venue = source_for().venue().to_string();
    let collect: BackfillFn = Box::new(move |symbol, interval, start, end, should_stop| {
        let wire = refuse(symbol, interval, start, end).map_err(|why| format!("refused: {why}"))?;
        let source = WireNamed { source: source_for(), wire };
        vike_backfill::kline_source::backfill_kline_source_chunked(
            &store,
            &source,
            symbol,
            interval,
            start,
            end,
            chunk_days(interval),
            should_stop,
        )
        .map_err(|e| e.carried())
    });
    (venue, collect)
}

/// **A history source asked by the venue's own name**, whatever name the ingest stores the series under
/// (decision 0290: the store name is the user name, `EURUSD`, and the venue's spelling, `EUR_USD`, goes on the
/// wire only). The ingest hands `fetch` the store name; the venue is asked for `wire`.
#[cfg(feature = "backfill-serve")]
struct WireNamed<S> {
    source: S,
    wire: String,
}

#[cfg(feature = "backfill-serve")]
impl<S: vike_data::source::KlineSource> vike_data::source::KlineSource for WireNamed<S> {
    fn venue(&self) -> &str {
        self.source.venue()
    }

    fn fetch(
        &self,
        _store_name: &str,
        interval: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Vec<vike_marketdata::Bar>, vike_data::source::SourceError> {
        self.source.fetch(&self.wire, interval, start_ms, end_ms)
    }
}

/// **The kept row a history request names on `venue`, by the instrument's USER name** (decision 0290): the venue's
/// KEPT list (`vike_catalog::kept_list`, `<project>/instruments/<venue>.json`) through the translator. The series is
/// stored under the name the request carries, so the name must be the user name exactly as the translator spells it
/// (`EURUSD`, never `eurusd` or the venue's `EUR_USD`): a second spelling of one instrument would be stored as a
/// SECOND series of it. No list, no row, two rows or a second spelling is refused in words, before anything is
/// fetched or written. Compiled in every build: [`oanda_history_refusal`] is the start history's gap fetch's too.
fn history_row(venue: &str, symbol: &str) -> Result<vike_model::Instrument, String> {
    // Echoed back bounded: the symbol is the client's text, and no user name is this long.
    if symbol.len() > 40 {
        let shown: String = symbol.chars().take(40).collect();
        return Err(format!(
            "{venue} history: {shown:?}… names no instrument (a user name is at most forty characters). \
             Nothing was fetched or written"
        ));
    }
    let rows = vike_catalog::kept_list(venue).unwrap_or_default();
    let row = vike_catalog::kept_row_of_user_name(&rows, venue, symbol)
        .map_err(|why| format!("{why}. Nothing was fetched or written"))?;
    let user = vike_catalog::user_name_of_row(row)?;
    if user != symbol {
        return Err(format!(
            "{venue} history stores a series under the instrument's user name, and {symbol:?} is a second \
             spelling of `{user}`: ask for `{user}`. A second spelling of one instrument would be stored as a \
             SECOND series of it. Nothing was fetched or written"
        ));
    }
    Ok(row.clone())
}

/// **Dukascopy history's refusal** — the tick lane's (`real_backfill_table`'s `TickBars` row), asked before anything is
/// fetched: the symbol is the instrument's USER name with a row in the kept dukascopy list ([`history_row`], audit flag
/// DUK-5: a name the list has no row of, or a second spelling of one, would be stored as a second series). `Ok` is the
/// name the keyless `.bi5` datafeed files it under (`vike_catalog::bi5_dataset_name`: `AAPLUSUSD` for `AAPL.CFD`), which
/// the gatewayhub's tick fetch is asked by.
#[cfg(feature = "backfill-serve")]
fn dukascopy_history_refusal(symbol: &str) -> Result<String, String> {
    Ok(vike_catalog::bi5_dataset_name(&history_row("dukascopy", symbol)?.raw_symbol))
}

/// **The market a Dukascopy series' bars are cut by** (decision 0329): the calendar its kept row states (an FX pair's
/// day from 17:00 New York), UTC's for a row that states none. Asked after [`dukascopy_history_refusal`] let the
/// request through.
#[cfg(feature = "backfill-serve")]
fn dukascopy_history_market(symbol: &str) -> vike_venues::SessionCalendar {
    history_row("dukascopy", symbol)
        .ok()
        .and_then(|row| vike_catalog::trading_calendar("dukascopy", Some(&row)))
        .unwrap_or(vike_venues::SessionCalendar::ALWAYS_OPEN)
}

/// **OANDA's chunk width: one UTC day, at every interval** — the width every commit key OANDA has
/// ever spent was minted at (`{venue}:{symbol}:{interval}:{c0}-{c1}` over one grid day). ⚠ It is
/// part of the series' key identity, so it is NOT a tuning knob: another width would key every
/// day again under a different name and store each bar twice. Pinned by
/// `backfill_tests.rs`'s `oanda_is_fetched_a_utc_day_at_a_time_at_every_interval` and, below the
/// row, by `vike-backfill`'s `oanda_golden` tests, which hold the keys themselves.
#[cfg(feature = "backfill-serve")]
fn oanda_chunk_days(_interval: &str) -> u32 {
    1
}

/// The first instant of OANDA's DENSE sub-minute candle series, 2005-01-03T00:00:00Z.
///
/// ⚠ **MEASURED on four instruments, applied to all.** The S5 probe (branch `probe/oanda-s5`,
/// 2026-09-30) found, on EUR_USD, USD_JPY, GBP_USD and AUD_USD, ONE end-of-day candle per trading
/// day under the S5 label from 2002 until the Sunday open of 2005-01-02, and the real 5-second
/// series from that week on. Nothing was measured on another instrument, and none is known to be
/// dense earlier, so the floor is every instrument's. The grid's first whole day of the dense
/// series is the Monday, which is the day a chunked request may start on.
const OANDA_DENSE_SUBMINUTE_FROM_MS: i64 = 1_104_710_400_000;

/// **OANDA history's two refusals** — `refuse` for [`credentialed_klines_row`], asked before the
/// ingest reads anything. Both are about what would be STORED:
///
/// 1. **The symbol must be the instrument's USER name** ([`history_row`], decision 0290): `EURUSD`, the
///    name the series is stored under, with a row in the kept oanda list. OANDA's own `EUR_USD` is that
///    row's WIRE name, what the venue is asked by (the `Ok`), and as a request it is refused in words:
///    a second spelling would store a SECOND series of one instrument, and the store dedups by commit
///    key and never by row, so nothing downstream would notice.
/// 2. **A sub-minute step may not start before [`OANDA_DENSE_SUBMINUTE_FROM_MS`].** Before that day
///    the venue answers the S-class granularities with about one candle a DAY, which would be stored
///    as a 5-second series and spend each day's commit key on it — permanently, since no verb retires
///    a key. Refused, not clamped: a clamp would store less than was asked while reporting success.
///    Steps of a minute and more are unmeasured before 2005 and are not refused.
///
/// The ONE name the credentialed OANDA lane is asked by: the start history's gap fetch
/// (`crate::strat::history::StartHistoryGapSourceGateway`) calls it too, so the two callers of that lane
/// cannot spell one instrument two ways (`US500.CFD` is asked as `SPX500_USD`). So it is in every build.
pub(crate) fn oanda_history_refusal(
    symbol: &str,
    interval: &str,
    start_ms: i64,
    _end_ms: i64,
) -> Result<String, String> {
    let row = history_row("oanda", symbol)?;
    let sub_minute =
        vike_marketdata::interval::bar_step_ms(interval).is_some_and(|step| step < 60_000);
    if sub_minute && start_ms < OANDA_DENSE_SUBMINUTE_FROM_MS {
        let from = vike_model::time::utc_rfc3339(OANDA_DENSE_SUBMINUTE_FROM_MS.div_euclid(1000));
        return Err(format!(
            "oanda serves {interval} candles as a DENSE series only from {from}: before that day it \
             answers the sub-minute granularities (5s, 10s, 15s, 30s) with about one candle a DAY, \
             which would be stored as a {interval} series. Refused rather than clamped — start the \
             window at {from} or later. Nothing was fetched or written"
        ));
    }
    Ok(vike_catalog::wire_name_of_row(&row))
}

/// **IG's chunk width in whole UTC days**, from the pinned table of
/// `vike_catalog::IG_HISTORY_STEPS` (about 500 bars a chunk, one to 28 days). A request for an
/// interval the table lacks is refused by [`ig_history_refusal`] before this is asked, so the `1`
/// is never a width a series is keyed at. ⚠ Part of every IG series' key identity: the table is
/// pinned by `vike-catalog`'s `the_chunk_width_table_is_pinned` and moves only with the series
/// deleted and fetched again.
#[cfg(feature = "backfill-serve")]
fn ig_chunk_days(interval: &str) -> u32 {
    vike_catalog::ig_history_step(interval).map_or(1, |step| step.chunk_days)
}

/// **IG history's refusals** — `refuse` for [`credentialed_klines_row`], asked before anything is
/// fetched. All are about what would be STORED, so none is a clamp:
///
/// 1. **The symbol must be the instrument's USER name** ([`history_row`], decision 0290): `EURUSD`, the
///    name the series is stored under, with a row in the kept ig list. A pair has several epics, and the
///    kept list holds the ONE the operator added for it: that row's epic (`CS.D.EURUSD.MINI.IP`, five
///    upper-case dotted segments) is what IG is asked by (the `Ok`). An epic as a request is refused in
///    words: a second spelling of one instrument would be stored as a SECOND series.
/// 2. **The interval must be one IG's history serves** (`vike_catalog::IG_HISTORY_STEPS`) **and one
///    that is ADMITTED** (`vike_catalog::IG_ADMITTED_INTERVALS`: the hour and the day, the only
///    resolutions the probe read; the others are refused as unmeasured). One second is the live
///    feed's; a week and a month have no fixed step.
/// 3. **The first chunk must start inside IG's documented depth** (with a day of slack). A chunk is
///    fetched, stored and its key spent as a unit, and what IG does past its depth (cut, empty, an
///    error) was not measured, so a chunk straddling the boundary could be stored short for good.
///    The refusal names the earliest start that works today.
/// 4. **The whole window must cost at most a quarter of IG's week** (`vike_catalog::ig_window_points`,
///    the calendar bound over whole chunks, up to the last chunk that has ended), so a typo cannot
///    spend the week.
#[cfg(feature = "backfill-serve")]
fn ig_history_refusal(
    symbol: &str,
    interval: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<String, String> {
    let epic = vike_catalog::wire_name_of_row(&history_row("ig", symbol)?);
    match ig_history_refusal_at(vike_model::now_ms(), &epic, interval, start_ms, end_ms) {
        Some(why) => Err(why),
        None => Ok(epic),
    }
}

/// [`ig_history_refusal`]'s refusals of the `epic` its kept row names, against an explicit `now_ms`, so a
/// test stands on the depth boundary.
#[cfg(feature = "backfill-serve")]
fn ig_history_refusal_at(
    now_ms: i64,
    epic: &str,
    interval: &str,
    start_ms: i64,
    end_ms: i64,
) -> Option<String> {
    use vike_model::MS_PER_DAY;
    use vike_model::time::epoch_ms_to_utc_date;

    // Echoed back bounded: the epic is a row's text and the interval the client's.
    let bounded = |s: &str| -> String { s.chars().take(40).collect() };
    if !vike_catalog::is_ig_epic(epic) {
        return Some(format!(
            "ig history asks IG by the EPIC of the instrument's kept row — five upper-case dotted \
             segments, like `CS.D.EURUSD.MINI.IP` — and the kept ig list's row names {:?}, which is \
             not one (`vike-trader data instruments` writes the operator's rows). Nothing was fetched \
             or written",
            bounded(epic)
        ));
    }
    let Some(step) = vike_catalog::ig_history_step(interval) else {
        return Some(format!(
            "ig serves history for 1m 2m 3m 5m 10m 15m 30m 1h 2h 3h 4h and 1d bars, and {:?} is not \
             one of them: one-second bars are the live feed's, and a week or a month has no fixed \
             step to fetch by. Nothing was fetched or written",
            bounded(interval)
        ));
    };
    if !vike_catalog::ig_interval_admitted(interval) {
        return Some(vike_catalog::ig_unmeasured_words(interval));
    }
    let width = i64::from(step.chunk_days) * MS_PER_DAY;
    // The oldest instant a chunk may start at: the documented depth back from now, and a day of slack.
    let oldest = now_ms.saturating_sub((i64::from(step.depth_days) + 1) * MS_PER_DAY);
    let first_chunk = start_ms.div_euclid(width).checked_mul(width);
    if first_chunk.is_none_or(|first| first < oldest) {
        // The earliest start whose chunk begins on or after `oldest`: the first grid line at or after it.
        let lines = oldest.div_euclid(width) + i64::from(oldest.rem_euclid(width) != 0);
        let earliest = lines.saturating_mul(width);
        return Some(format!(
            "ig serves {interval} bars about {} days back (its documented depth, an indication), and \
             this request's first {}-day chunk begins at {}, before that. A chunk answered short \
             would be stored short and its key spent for good, so the request is refused, not \
             clamped. The earliest start that works today is {} (it moves forward a day a day). \
             Nothing was fetched or written",
            step.depth_days,
            step.chunk_days,
            first_chunk
                .map_or_else(|| "an unrepresentable instant".to_string(), epoch_ms_to_utc_date),
            epoch_ms_to_utc_date(earliest),
        ));
    }
    // The whole window's size, before any login: one wrong request (a typo for the interval, a decade of
    // hours) could otherwise spend most of IG's week before the bridge's per-request cap stops it.
    // Up to the last chunk that has ENDED: the chunk that holds now is never fetched (the ingest also
    // waits ten minutes after a chunk ends, which only ever makes this count a chunk early).
    let settled_end = (now_ms.saturating_sub(step.step_ms) + 1).div_euclid(width) * width - 1;
    let points = vike_catalog::ig_window_points(step, start_ms, end_ms.min(settled_end));
    let limit = u64::from(vike_catalog::IG_WEEKLY_POINTS)
        * u64::from(vike_catalog::IG_WINDOW_SHARE_PERCENT)
        / 100;
    if points > limit {
        return Some(format!(
            "ig history: this request's window could use up to {points} points of IG's weekly \
             historical-data allowance (one point a row, whole {}-day chunks, up to the last chunk \
             that has ended), more than \
             {} percent of the week ({limit} of {} points). A wrong window could spend most of the \
             week, so it is refused before any login: split the window, ask a wider interval, or \
             start later. Nothing was fetched or written",
            step.chunk_days,
            vike_catalog::IG_WINDOW_SHARE_PERCENT,
            vike_catalog::IG_WEEKLY_POINTS,
        ));
    }
    None
}

/// **cTrader's chunk width: one UTC day for the minute intervals up to `30m`, seven for `1h` and
/// coarser.** A chunk is one `GetTrendbars` window (`KlineSourceCtrader`'s own pieces are never wider than
/// these, so a chunk is one request unless the venue cuts its answer), so the width is the lane's
/// request COST: an hour bar is 24 rows a day and five years of them 261 requests at seven days where
/// one day would be 1,826, and the venue's reply latency is not measured (one
/// forum report says twenty seconds a request). The minute intervals stay at a day because their
/// window ceiling per period is not measured either, and a day is at most 1,440 rows. Every interval
/// the source does not serve (`1w`, `1M`, an unknown word) answers one: the source refuses it before
/// asking anything, so the width is never used.
///
/// ⚠ A series' width is part of its KEY IDENTITY, exactly as OANDA's and IG's are: the same bars fetched at
/// another width are other batches to a store that dedups by commit key, and each shared bar is
/// stored twice. Change this table only with the series deleted and fetched again. Pinned by
/// `backfill_tests.rs`'s `ctrader_chunk_widths_are_pinned`.
///
/// ⚠ The chunk that holds the present is never written, so up to seven days at the end of an hourly
/// or daily series stay unstored until a later run (the recent edge); `docs/ops/ctrader-history.md`
/// says so.
#[cfg(feature = "backfill-serve")]
fn ctrader_chunk_days(interval: &str) -> u32 {
    match interval {
        "1h" | "4h" | "12h" | "1d" => 7,
        _ => 1,
    }
}

/// **cTrader history's one refusal** — `refuse` for [`credentialed_klines_row`], asked before the
/// ingest reads anything: the symbol must be a plausible broker symbol NAME, because the name
/// becomes a store partition and a commit-key segment. The charset is ASCII letters and digits and
/// `.` `_` `-` `#` `+` (brokers write `EURUSD`, `EURUSD.r`, `NAS100.cash`, `#AAPL`), at most forty
/// characters; a slash, a colon, a space, an empty name or anything else is refused naming the form.
///
/// ⚠ It cannot check the name AGAINST the broker's list, because the datahub holds no session: the
/// gatewayhub's source does, after its handshake, and refuses an unlisted name (and a wrong case,
/// since names are the broker's own and case-significant) before any trendbar request leaves. So a
/// second spelling of one instrument is refused THERE, and what is refused HERE is only what could
/// never be a name.
#[cfg(feature = "backfill-serve")]
fn ctrader_history_refusal(
    symbol: &str,
    _interval: &str,
    _start_ms: i64,
    _end_ms: i64,
) -> Result<String, String> {
    let well_formed = !symbol.is_empty()
        && symbol.len() <= 40
        && symbol
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'#' | b'+'));
    if well_formed {
        // The broker's own name is the series' and the wire's alike (decision 0290's ctrader names are not this lane's yet).
        return Ok(symbol.to_string());
    }
    let shown: String = symbol.chars().take(40).collect();
    Err(format!(
        "ctrader history stores a series under the BROKER's own symbol name, written exactly as the \
         broker lists it (like EURUSD or NAS100.cash: ASCII letters, digits and . _ - # +, at most \
         forty characters), and {shown:?} is not one. Nothing was fetched or written"
    ))
}

#[path = "backfill_tests.rs"]
#[cfg(test)]
mod backfill_tests;
