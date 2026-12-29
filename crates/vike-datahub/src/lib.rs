//! vike-datahub — the DATA daemon: the hist store, served over the hub protocol.
//!
//! # What this crate is
//!
//! A headless server for a `vike_data::HistoryStore`. A client sends a small typed request over a
//! localhost TCP socket and gets back the ANSWER — bars, ticks, a symbol-properties row, a catalog
//! page, a coverage report — never a raw upstream slice, and never the whole store. It also serves
//! the two verbs that CHANGE the store: `Backfill` (fetch a range in) and `DeleteSeries` (take one
//! out). This crate owns NO engine and no collector: it is assembly of crates that already exist.
//!
//! It also carries `vike-backend datahub store <verb>`, the local operator tools over a store on this
//! box, which are not the daemon: `datahub_cli`'s `store_command` says why they live here.
//!
//! ⚠ **It used to serve the COMPUTE verbs too, and ruling 7 took them away**
//! (`docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md` §0). `RunBacktest`,
//! `RunParamscanProfile`, `RunWalkforwardProfile` and `ListStrategies` are served by
//! **`vike-backend backtesthub --addr`** (the Studio's `RunSlice`, `RunParamscan` and `RunWalkforward`
//! moved with them and were later retired by the research-cloud plan's row 5.4)
//! (`vike_backtesthub::backtesthub_server`) — one word for backtesting, on the crate responsible for it.
//! Both daemons run on the same box against the same store root, so compute still sits next to
//! data; what changed is that a runaway sweep and the market-data reads no longer share one
//! `MemoryMax`, one restart and one address.
//!
//! A backtest verb arriving here is answered with a named `Response::Error` — never a drop — and the
//! `Welcome` handshake does not advertise those verbs, so a client that reads it never sends one.
//! `crates/vike-datahub/tests/default_build/plane_split.rs` drives both halves.
//!
//! # ⚠ …and since ruling 10, it FILLS the store as well as serving it
//!
//! `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md` §0.5 merged
//! `vike-recorder`'s daemon into this one: *"the recorder OWNS venue subscriptions and has no
//! network surface at all; the data server has the wire and no feeds. One process should own venue
//! connections, the store, and serving."* `recorder` is that plane — the retired daemon body,
//! behind the `record` feature — and `vike-recorder` is now the LIBRARY it is assembled from.
//! Nothing about the assembly claim changes: this crate still owns no engine and no venue logic.
//!
//! ⚠ The `record` feature is what keeps a serving-only build honest. Without it this crate names
//! `vike-recorder` nowhere, links no bridge, and a `--record` flag is a startup error naming the
//! feature — never a daemon that comes up healthy and accumulates nothing.
//!
//! # ⚠ …and since decision 0164 it makes no venue call of its own
//!
//! `docs/decisions/0164-one-daemon-owns-every-venue-connection-vike-gatewayhub.md`: one daemon,
//! `vike-gatewayhub`, owns every venue connection and every venue REST call, so this crate links no
//! bridge and no `vike-bridge-core` in any feature set
//! (`crates/vike-ops/tests/architecture/named_run_closure_gate/fences.rs`'s `DATAHUB_FENCE`). Every
//! lane that used to name a bridge dials that daemon through `vike-gatewayhub-client` instead: the
//! market data hub's and the recorder's live feeds (`feeds`, `market_data`, `recording`), backfill and the chart seed's
//! klines (`backfill`), the venue catalog (`catalog`) and the options poll (`options`). Every venue
//! arm is a remote client compiled on every build, and no feature carries a dependency on a bridge.
//! The one link every lane dials from is `datahub_cli`'s `gateway_link`, built
//! once by `run`; this crate reads no venue credential and declares no venue's egress.
//!
//! # Transport
//!
//! Blocking [`std::net`] (`TcpListener` / `TcpStream`), thread-per-connection, with length-prefixed
//! `serde_json` frames ([`vike_datahub_client::proto`]). NO async runtime and NO second
//! HTTP/RPC/WS stack — the workspace `deny.toml` bans one, and this stays inside bare `std::net` +
//! `serde_json`. The backtesthub speaks the identical protocol over the identical handshake:
//! one schema, one client library, two served surfaces.
//!
//! # Backend-agnostic
//!
//! The server holds the store as `Arc<dyn HistoryStore + Send + Sync>` (the `vike-data` trait seam),
//! so the same [`serve`] runs over `HistoryStoreDataFusion` in production and over the in-memory
//! `HistoryStoreMemory` double in tests. The concrete DataFusion backend the shipped binary opens lives
//! behind the `datafusion-serve` feature (see the crate manifest).
//!
//! # Where the protocol lives (Phase 2 split)
//!
//! The wire [`proto`](vike_datahub_client::proto)col, the thin
//! [`DatahubClient`](vike_datahub_client::DatahubClient), the `HistoryStoreDatahub` (a `HistoryStore`
//! served over this protocol) and — since ruling 7 — the plane/scope tables and the bind guard BOTH
//! daemons enforce live in the LIGHT `vike-datahub-client` crate. That crate is DataFusion-free, so
//! the GUI can link it without the Arrow/DataFusion tree, and it is the ONE home of the wire
//! schema: every consumer (this server included) imports `vike_datahub_client` directly — no
//! re-export here. This crate keeps the data server: the [`serve`] loop + the shipped binary.

#![warn(unreachable_pub)]

pub mod server;

// ⚠ RULING 10: the RECORDING plane — venue feeds in, Parquet out, into the very store `server`
// answers from. This is `vike-recorder`'s retired daemon body; `vike-recorder` itself is now the
// library it is assembled from. Behind the `record` feature because a data server that records
// nothing must carry no recording plane. Its venue clients are the gatewayhub's (decision 0164), so no
// bridge, and none of the k256/keccak/tungstenite/rustls weight a bridge drags in, reaches this process
// under any feature.
#[cfg(feature = "record")]
pub mod recorder;

// The RECORDING plane's venue table — the one place a venue is named for recording (per venue: how
// a family resolves, whether its book carries quotes). It constructs no client: every recorder
// feed holds a handle on `feeds`' broker (decision record 0092). Behind `record` with its plane.
#[cfg(feature = "record")]
pub mod recording;

// The backfill-on-demand collector seam (split-plane REQ-9): the venue → collector table
// `serve_with_backfill` mounts, one entry per venue and LANE — a venue's klines; dukascopy's bars,
// resampled from ticks the lane downloads and stores as quotes first (so a GUI bulk Backfill of a
// dukascopy bar series is a tick download); the `interval=funding` rate series; and oanda's
// CREDENTIALED klines, the one lane whose collector reads a secret (docs/decisions/0097), which the
// chart seed can never reach. It is not klines-only. The TYPE is feature-free (a `Box<dyn Fn>`
// table — no collector name in any signature) so the server dispatches through it on every build;
// only
// `backfill::real_backfill_table` — the constructor building the gatewayhub-backed sources and
// `vike-backfill`'s ingest — is behind `backfill-serve`, which is what keeps the default build's
// tree collector-free.
pub mod backfill;

// The HISTORY-CHANNELS read's server half (`Request::HistoryChannels`, decision 0102): the catalog's
// rows plus this process's overlay — which lanes its table mounts, whether a credentialed lane's key
// is stored (a presence word from the table's probe), and what its store holds per kind. It asks the
// table a lookup and calls no collector. Feature-free and private: the verb answers on every build.
mod history;

// The CHART-GAP SEED lane (`docs/decisions/0058-a-chart-gap-fetch-is-an-observe-verb.md`): the
// per-venue token bucket and the per-process series ledger that let `Request::SeedSeries` be a
// `VerbScope::Read` write. Feature-free like `backfill`'s table type and for the same reason —
// the verb must DECODE and answer on every build, armed or not — and it REUSES that table for the
// fetch itself rather than naming a collector of its own, so it drags nothing new into the tree.
pub mod seed;

// The VENUE-CATALOG lane
// (`docs/decisions/0062-a-venue-catalog-fetch-is-an-observe-verb-and-not-a-write.md`): the provider
// table, the per-venue bucket and the TTL memo behind `Request::VenueCatalog`. Feature-free like
// `backfill`'s and `seed`'s table types and for the same reason — the verb must DECODE and answer
// on every build, armed or not. `real_catalog_table` builds the eight remote entries over the gatewayhub
// (decision 0164).
//
// ⚠ Unlike `seed`, it does NOT reuse the backfill table: that table is COLLECTORS writing the
// store, and this verb writes nothing. The two would have been one seam only if a catalog were a
// time series, which 0062's decision 1 argues at length it is not.
pub mod catalog;

// The venues' KEPT instrument lists, `<project>/instruments/<venue>.json`: the operator's refresh and the read (the
// owner's rulings of 2026-11-12 and 2026-11-16, `docs/decisions/0062`'s amendments). This daemon is their only writer;
// the daily update (`catalog_update`) writes only their differences, and this module starts no thread.
pub mod instrument_lists;

// The live tokens of the rolling families the recorder records (`Request::LiveFamilyTokens`): what the recorder holds of
// each family's live windows, answered from memory with no venue call. Feature-free so the verb answers on every build;
// the recorder (behind `record`) is its one writer.
pub mod live_family_tokens;

// The share splits of the stored series, read from Yahoo at the operator's refresh of the kept lists (the owner's
// ruling of 2026-11-16, decision 0289's amendment): the refresh verb is its one caller, and no timer fills them.
mod stock_splits;

// The split WARNING (the owner's ruling of 2026-11-17): a stored share series' overnight jump that looks like a split no
// split row covers, found as the store writes it, logged and served to the Data Manager. It writes no split row.
pub mod split_watch;

// The writer of the `kind=properties` tape, off the catalog lane's lists and armed by the
// `flags.record_properties` row. Feature-free: it holds the store through the `vike-data` trait, and only
// the mount is the serving build's.
pub mod properties_tape;

// The OPTIONS lane (`Request::OptionsChain`): option-chain snapshots this process holds and folds
// from the venue's own public feeds, so the desktop's Options tool opens no venue socket. Feature-free
// like the lanes above and for their reason — the verb must DECODE and answer on every build — with
// only `options::book` (the folds) and `options::gateway` (the poll thread, the chain recorder and the
// source over the gatewayhub that fetches the chain, the feeds and the index) behind `options-serve`.
pub mod options;

// The TOOL-FEEDS lane (`Request::NewsFeed`, `Request::EconomicCalendar`, `Request::EquityCalendar`): the
// news RSS providers, ForexFactory, Finnhub earnings, FMP dividends and Nasdaq IPOs, polled by this
// process so the desktop's tool windows fetch from no provider. Feature-free like the lanes above and for
// their reason — the verbs must DECODE and answer on every build — with only `tool_feeds::http` (the
// one module that links `ureq`) behind `tool-feeds-serve`.
pub mod tool_feeds;

// The ARCHIVE IMPORT lane
// (`docs/decisions/0100-the-archive-import-reads-the-datahubs-own-box-and-a-day-has-one-owner.md`):
// the imports root, the confined walk and open, the format seam, the one-import slot and the
// `ImportArchive` verb. Feature-free like the three lanes above and for their reason — the verb must
// DECODE and answer on every build — with only `import::formats` (which NAMES the Dukascopy format
// and folds the concrete store into it) behind `backfill-serve`.
pub mod import;

// The EXECUTION STREAM: a tradehub streams every execution and order-lifecycle record its OMS journaled, and
// this stores each one idempotently into the `kind=exec_fill` / `kind=execution_order` / `kind=exec_forecast`
// series (`docs/decisions/0084-only-the-datahub-touches-the-store.md`: the datahub is the one writer process),
// keeping one cursor per journal in `vike.db`. It replaced the journal materializer, so this process reads no
// journal file. Feature-free: it names the `HistoryStore` trait, never the concrete backend, and
// `datahub_cli`'s `start_execution_stream` phase mounts it wherever a settings database is kept.
pub mod execution_stream;

// The KEEP-FRESH scheduler: once a day it renews the series the `config.datahub_renew` row lists through the backfill
// and archive-import verbs above, as a client's request would. Feature-free: it names the verbs and the `HistoryStore`
// trait, and `datahub_cli`'s `start_renew` phase arms it from the rows.
pub mod renew;

// The daily UPDATE of the kept instrument lists (decision 0337): once a day every venue's full list is read through the
// catalog lane and only its differences are written beside the kept list. Feature-free: it names the lane and the
// kept-list writer, and `datahub_cli`'s `start_catalog_update` phase arms it from its two rows.
pub mod catalog_update;

// ⚠ `wire_run` is GONE — it MOVED to `vike-studio-core` (`crates/vike-studio-core/src/wire_run.rs`)
// when ruling 7 took the backtest verbs off this daemon. It was the DTO↔studio boundary for
// `RunSlice`/`RunSweep`/`RunWalkforward`, and it was the sole place this crate named
// `vike-studio-core`; with the verbs served by `vike-backend backtesthub --addr`, keeping the boundary
// here would have left the data crate holding the backtest plane's conversions and its
// `vike-studio-core`/`vike-rhai` edges for nobody. It went to the crate that owns the types it
// converts INTO, which is also the only crate below the backtesthub's mount point that can name
// both those types and the wire DTOs.

// The published starter dataset's plain HTTPS download, which `vike-datahub store fetch-starter` loads
// into a store on this box. Behind `fetch-starter`, the feature that carries `ureq` for it.
#[cfg(feature = "fetch-starter")]
pub mod starter;

// The `vike-datahub` CLI as a library function, so the bin and the `vike-backend` multicall dispatcher
// reach one copy. Not feature-gated: BOTH cfg arms live inside, so a feature-off build still gets
// its `--help` and its rebuild hint from the same place.
pub mod datahub_cli;

// The LIVE MARKET-DATA plane (the datahub market-data wire design, §5–§7): the hub that owns every
// venue subscription, its sink, its mailbox and its venue table.
//
// ⚠ NOT feature-gated, and §8 item 4 specified that it would be. The TYPE appears in
// `server::serve_authed`'s public signature, so a `#[cfg]` on it would force one at every call site
// AND on `handle_connection`'s `MarketDataSubscribe` arm — and cfg-ing THAT away breaks leg (3) of
// `FEATURE_MARKET_DATA`'s contract, under which a build without the plane must still DECODE the
// verb and answer a clean `Response::Error`. It is the `BackfillTable` rule two paragraphs up,
// applied again, and it costs nothing because `feeds::venues::build_client`, the one function that
// builds a venue's client, builds a remote one over the gatewayhub (decision 0164), and
// `pub mod live` is UNGATED in `vike-data` and this crate already takes that crate with default
// features.
pub mod market_data;

// The STRATEGY LANE (wave 2 of `vike-gatewayhub`): the tradehub's price path. A keyed, `Scope::Trade`-only
// stream per venue on the tube (`vike-market-stream`), subscribed through the feed broker as its third
// holder, so a key market data or the recorder already holds is subscribed once. Feature-free like `market_data`, for
// `market_data`'s reason: the verb must DECODE and answer on every build, and the hub's TYPE is in
// `server::ServerLanes`. Mounted only by a datahub that holds the strategy-lane key.
pub mod strat;

// The ONE owner of venue clients in this process — see decision record 0092 (one venue client per
// process). Feature-free except for its venue table's arms (remote clients over the gatewayhub since
// decision 0164); BOTH planes take their clients from it —
// the market data plane through `market_data::venues::market_builder`, the recorder through `recording`.
pub mod feeds;

// The loopback, key and frame helpers this crate's integration binaries share, compiled once here
// instead of once per binary, and the start-history bar its unit tests share with them. Behind
// `test-support`, which only the self dev-dependency turns on (or this crate's own `cfg(test)`).
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

// ⚠ `VerbScope`/`required_scope` are NOT re-exported here any more: `required_scope` MOVED to
// `vike_datahub_client::proto`, which is the crate BELOW both daemons, so the backtesthub
// (`vike_backtesthub::backtesthub_server`, layer 65) enforces the identical table this one does;
// `VerbScope` and `scope_admits` sit in `vike_hub_protocol::auth`. Import them from there — no
// `pub use` shim, per this workspace's convention on a code MOVE.
pub use server::{serve, serve_authed, serve_with_backfill};
