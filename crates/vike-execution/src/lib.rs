//! vike-execution — the live-exec fold: orders, accounting, the pre-trade gate and reconciliation.
//!
//! Folds venue events into state; durable persistence is vike-core's journal. The module map:
//! - [`execution_engine`]: `Engine`, the composition root (event fold, snapshot seed,
//!   reconcile apply, resolver-priced equity) and the [`ExecutionClient`] venue-adapter seam.
//! - The order state machine (`OrderStatus`, `OrderRecord`) and `TradingState` are vocabulary and
//!   live in vike-model; the engine here is what folds events into them.
//! - [`account`]: `Account`, the per-venue fill-fold read-model. The cross-venue view is a TYPE
//!   here but no fold: [`Portfolio`] inside [`CoreSnapshot`] (below) is plain data, and vike-core's
//!   `snapshot::build` fills it (its `equity_total` folds each venue's
//!   [`account::Account::equity_all`] in registration order).
//! - `read_model` (private; every type re-exported at this root): the published read model —
//!   [`CoreSnapshot`], [`Portfolio`], [`VenueBlock`] and the row views. The live
//!   core builds one per publish; every reader names it as `vike_execution::X`, so reading what the
//!   core publishes does not link the core.
//! - `mount_attribution` (private; re-exported at this root): [`MountAttribution`], a mount's
//!   per-instrument fill ledger and the law it is folded and valued by, so the live core and the
//!   backtest attribute a fill to a mount alike.
//! - [`halt`]: the halt-sentinel egress predicate. The pre-trade gate the engine asks is
//!   `vike_risk::RiskGate` (decision 0322); its CONFIGURATION (`RiskLimits`, the `[risk]` table's
//!   `ProfileRisk`) is vike-model's.
//! - [`bus`]: defer-and-deliver FIFO (`EventBus` + `EventBusOutbox` handler seam); [`contingency`]: the
//!   one OTO/OCO resolver; [`engine_snapshot`]: the journal DTO; [`price_board`] /
//!   [`margin_call`]: priced reads and the margin call's gather (the rule and its verdict types are
//!   `vike_risk::margin_call`'s).
//! - [`emulated`]: the law of the engine's emulated route (decision 0275): a peg the venue does not
//!   hold is chased, a visible size it does not show is sliced, one plain child limit at a time.
//! - [`rebalance`]: the pure law of a rebalance to target weights (reductions first, then the increases sized on
//!   what they raised, all cut by one scale), so the simulator and the live core size a basket alike.
//! - [`recon`]: the normalized reconciliation core (diff, resolve, policy).
//! - [`order_owners`]: the ownership file's TYPED half (decision 0113): the record the core sends, the load a boot
//!   hands it and the hook it calls; the file itself is vike-tradehub-core's.
//! - [`lanes`]: the producer-side ingest lane types (`Command`/`Ingest` + the fire-and-forget
//!   senders venue adapters hold). The consumer, the single-writer core thread, lives in
//!   `vike-core`; this crate never depends on it.
//! - [`latency_budget`]: `P99_BUDGET_NS`, the core-hop tail budget the latency gate asserts and
//!   `vike-docs` publishes — the hop from a lane send to the fold's dequeue. A bare `const`.
//! - The `runtime` feature (default ON) gates what needs `tokio`: the lane senders and
//!   `event_channel`/`market_data_channel`. Every journaled payload and the
//!   fold are unconditional, so a crate that only reads them (`vike-journal`) builds this one with
//!   `default-features = false` and links no async runtime.
//! - The order client id generator is `vike_model::orders::client_id`'s: it went down because
//!   `order_client_id` is a FIELD of `vike_model::OrderRequest`, and `vike-trader` pre-mints an order client id
//!   without linking this crate.
//!
//! Crate-specific traps: `crates/vike-execution/CLAUDE.md`. The accounting golden is
//! `tests/parity/cross_venue_equity_parity.rs`.

pub mod account;
// A paper book's typed answers (decision 0310). Private: named from this crate's root only, one name each.
mod book_event;
pub mod bus;
pub mod contingency;
/// The cancel-then-new MODIFY state machine (pure): what to send next and how a modify ended.
pub mod modify;
// The emulated route of a `pegged` order or a visible size the venue does not hold (decision 0275).
// No outer `///` here: rustdoc would merge it with `emulated.rs`'s `//!` and resolve that module
// doc's links from THIS scope, where `OrderEmulationChildSlot` and the law's constants are not.
pub mod emulated;
pub mod engine_snapshot;
pub mod execution_engine;
pub mod halt;
// The bounded ingest-lane wait the test binaries share; named from `testing` only (one name).
#[cfg(any(test, feature = "test-support"))]
mod ingest_wait;
pub mod lanes;
pub mod latency_budget;
// The connection-state dead-man's latch (pure; vike-core's sweep acts on its trips).
pub mod link_deadman;
pub mod margin_call;
// A mount's attribution ledger. Private: named from this crate's root only, one name each.
mod mount_attribution;
// The core-local order number and the slab it indexes. Private: named from this crate's root only, one name each.
mod order_core_id;
// A map by order key off the core (the gatewayhub's and its client's stores). Private: named from this crate's root only.
mod order_key_index;
pub mod order_owners;
// The live core's sets and stamps of orders by number. Private: named from this crate's root only, one name each.
mod order_slots;
pub mod price_board;
// The published read model (what vike-core's `snapshot::build` fills on every publish). Private:
// its types are named from this crate's root only (`pub use read_model::{…}` below), one name each.
mod read_model;
// The law of a rebalance to target weights: the plan and the sizing of its increases (pure).
pub mod rebalance;
pub mod recon;
// The render proof of the refusals this crate builds: its own two enums and the gate's `RefusalExecutionRisk`.
#[cfg(test)]
mod refusal_tests;
// The event builders and finders the test binaries share; named from `testing` only (one name).
#[cfg(any(test, feature = "test-support"))]
mod test_events;

pub use account::fx::series::ConversionSeries;
pub use account::{
    Account, BalanceMode, DEFAULT_MARK_STALENESS_MS, DEFAULT_QUOTE_RATE_TTL_MS, FillFold,
    MAX_QUOTE_RATE_STEP, MIN_QUOTE_RATE_CONFIRM_GAP_MS, MarkSource, PositionEntry, PositionKey,
    QUOTE_RATE_FUTURE_SKEW_MS, delta_equity,
};
#[cfg(debug_assertions)]
pub use book_event::births_on_this_thread;
pub use book_event::{BookEvent, BookEventKind, BookFill, Polled};
pub use bus::{EventBus, EventBusFold, EventBusOutbox, EventHandler};
pub use contingency::{
    ContingencyBook, ContingencyCoreBook, ContingencyInPass, ContingencyKeyBook,
    ContingencyResolution, is_protective_exit_sibling, ouo_leg_left_alone, ouo_sibling_sizes,
    spend_ouo_reduce,
};
pub use engine_snapshot::{
    COMMISSION_KEYS_BEFORE_FORMAT_50, EngineSnapshot, EngineSnapshotAccount, FundingClock,
    NO_ACCOUNT_WORD, RETIRED_ROUTE_KEY_SUFFIX, state_hash, state_hash_before_commission_names,
};
pub use execution_engine::{
    AdmitOutcome, ENDED_ORDER_KEEP_MS, Engine, ExecutionClient, FillDrop, FundingDue, FundingNote,
    JOURNAL_CLOSED_PNLS, JournalCannotWrite, MAX_EXTRA_SYMBOLS, NothingToReduce,
    ORDER_KEY_NOT_IN_TABLE, OrderSendFence, ReconcileSnapshot, RestoredOrder, StaleMark,
    UNADMIT_QUIET_MS, UnadmitOutcome, UnansweredCommand, funding_gap, render_order_key,
};
pub use lanes::{
    AccountChange, BarSeed, BarSeries, BarUpdate, BookUpdate, Command, CoreGone, DataDelayUpdate,
    EmulatedEnd, EmulatedStep, EmulatedVerb, FlowUpdate, FundingRateUpdate, GatewayEvent, Ingest,
    MarginUpdate, MarketTick, MountReply, MountSpec, ParamsUpdate, PerpMetricSeed, QuoteUpdate,
    RebalanceChildRef, RebalanceStep, RebalanceVerb, ReconcileReports, RoutedOrder,
    RoutedOrderRoute, SeriesLaneNo, StreamStatusUpdate, SymbolAdmission, TickLaneNo,
    TradeLinkUpdate, TradeUpdate, TradingStatusFact,
};
#[cfg(feature = "runtime")]
pub use lanes::{
    BarSender, EventSender, MarketSender, SeriesLanes, TickLanes, TickSender, event_channel,
    market_data_channel,
};
pub use order_core_id::{OrderCoreId, OrderSlab};
pub use order_key_index::OrderKeyIndex;
pub use order_slots::{
    OrderKeyEntries, OrderKeyList, OrderKeyMap, OrderSlotList, OrderSlotRequests, OrderSlotSet,
    OrderSlotTimes,
};

/// Test-support fakes — NEVER trade against these (the `event_channel()` convention).
/// The one real simulated venue is `vike_paper::ExecutionClientPaper`; these exist
/// only so vike-execution's own tests can exercise the OMS plumbing without depending on
/// vike-paper (which sits above this crate).
///
/// Compiled only under `cfg(test)` or the `test-support` feature, which a consumer turns on as a
/// DEV-dependency feature — so a shipped binary cannot name these at all. The doc line above stays
/// as the second belt.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    /// The one `Engine<RecordingClient>` builder this crate's own test binaries share.
    pub use crate::execution_engine::test_clients::EngineBuilder;
    /// Records submits/cancels without emitting any venue events.
    pub use crate::execution_engine::test_clients::RecordingClient;
    /// Fills instantly at the requested price — no fill model, no market data.
    pub use crate::execution_engine::test_clients::TestExecutionClient;
    /// A binance `BTCUSDT` market order, the reason a refused order was denied with, and the drain
    /// of a client's queued venue events through the engine's fold.
    pub use crate::execution_engine::test_clients::{denied_reason, market_order, pump};
    /// The default engine on a venue/symbol, and the same over a BOXED client, so engines of
    /// differing client types share one core.
    pub use crate::execution_engine::test_clients::{dyn_engine, engine_on};
    /// Drains an ingest lane until a picked event or a deadline — a live smoke's terminal wait.
    pub use crate::ingest_wait::await_event;
    /// Waits (bounded) for the next event on an ingest lane — the `exec_actor_*` binaries' helper.
    pub use crate::ingest_wait::recv_event;
    /// [`recv_event`] with the caller's bound — for a live venue whose round trips take seconds.
    pub use crate::ingest_wait::recv_event_within;
    /// Builders and finders: the resting limit order, a scripted accept, a cancel, the first
    /// reject, the first bare fill, a refusal's words, a note's figure, text param and nested note, a snapshot's runtime
    /// notes by id; and the seeded walk generator.
    pub use crate::test_events::{
        Lcg, accept_submit, bare_fill, canceled, cents, figure, nested, param_items, param_text,
        rejection, resting_limit, said, said_note_in, said_notes_in,
    };

    /// The account key a test names by its WORD (`sim`, `binance#ALT`), read through the one exact reading
    /// (`vike_model::accounts::account_keys::AccountRef::from_word`); a word that is no key panics, naming it.
    #[must_use]
    pub fn account_key(word: &str) -> vike_model::accounts::account_keys::AccountRef {
        vike_model::accounts::account_keys::AccountRef::from_word(word)
            .unwrap_or_else(|e| panic!("a test's account key: {e}"))
    }

    /// Fold `events` through `engine` in order, as the core would hand them over; what the folds
    /// put in the outbox is dropped.
    pub fn fold<S: vike_model::orders::client_id::OrderSessionsNew>(
        engine: &mut crate::Engine<RecordingClient<S>>,
        events: &[vike_model::events::Event],
    ) {
        use crate::EventHandler;
        let mut outbox = crate::EventBusOutbox::default();
        for event in events {
            engine.on_event(event, &mut outbox);
        }
    }

    /// One frozen parity fixture, `dir/name` parsed as JSON. `dir` is the caller's (a
    /// `CARGO_MANIFEST_DIR`-relative path: `src/` may not bake one) and `exporter` is the deleted script
    /// that once wrote the set, named in the panic as PROVENANCE, not as an instruction: regeneration is
    /// not a supported operation (`fixtures/README.md`). vike-execution's r5 and vike-binance's r6 suites
    /// each carried the loader.
    ///
    /// The oracle spelled the order client id key with its two words the other way round; the
    /// workspace's one word is `order_client_id` (owner 2026-11-11), so the loader maps that ONE key as
    /// it reads ([`oracle_words`]) and every reader names the workspace's word. The file stays
    /// byte-frozen.
    pub fn frozen_fixture(dir: &std::path::Path, name: &str, exporter: &str) -> serde_json::Value {
        let path = dir.join(name);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| {
            panic!(
                "{path:?} missing — it is COMMITTED and frozen; its exporter ({exporter}) was deleted \n                 with the Python app, so restore the file from git rather than regenerating it"
            )
        });
        let mut fixture = serde_json::from_str(&text).unwrap();
        oracle_words(&mut fixture);
        fixture
    }

    /// Rename the oracle's order client id key to the workspace's, at every depth of `value`.
    pub fn oracle_words(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(id) = map.remove("client_order_id") {
                    map.insert("order_client_id".to_string(), id);
                }
                map.values_mut().for_each(oracle_words);
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(oracle_words),
            _ => {}
        }
    }

    /// A one-way (`Both`) position report of `qty` on `venue`/`symbol`, as a reconcile client returns
    /// one.
    ///
    /// DEFAULTS: `average_price` `100.0`, `ts` `0`, the default margin mode, no isolated margin, no delta. A
    /// test whose fold reads the report's time or price states it with struct update over this.
    pub fn position_report(
        venue: vike_model::Venue,
        symbol: &str,
        qty: f64,
    ) -> vike_model::PositionStatusReport {
        vike_model::PositionStatusReport {
            venue,
            symbol: symbol.into(),
            position_side: vike_model::events::PositionSide::Both,
            qty,
            average_price: 100.0,
            timestamp: 0,
            margin_mode: Default::default(),
            isolated_margin: None,
            delta: None,
            collateral_rate: None,
        }
    }

    /// A one-way (`Both`) cross-margined position of `size` on `venue`/`symbol`, as the read model
    /// publishes it.
    ///
    /// DEFAULTS: `average_price`, `unrealized`, `leverage` and `liquidation_price` all `0.0`, no mark source, no
    /// isolated margin, no lot. A test that reads one of those states it with struct update over this.
    pub fn position_view(venue: &str, symbol: &str, size: f64) -> crate::PositionView {
        crate::PositionView {
            venue: venue.into(),
            symbol: symbol.into(),
            position_side: vike_model::events::PositionSide::Both,
            size,
            average_price: 0.0,
            unrealized: 0.0,
            mark_source: None,
            leverage: 0.0,
            liquidation_price: 0.0,
            margin_mode: vike_model::MarginMode::Cross,
            isolated_margin: None,
            lot: None,
            shares: Vec::new(),
        }
    }
}
pub use margin_call::check_margin_call_priced;
pub use mount_attribution::{MountAttribution, MountAttributionRow};
pub use price_board::{
    MarkStatus, PriceBoardConfig, PriceBoardEquity, PriceBoardPosition, PriceSource,
};
pub use read_model::{
    AccountLedgerTotals, ArmingNotRunningView, COUNTER_NAMES, CoreCounters, CoreSnapshot,
    DENIED_ORDERS_KEPT, GroupCurve, Interned, MountStopCause, MountView, MountViewKind,
    OrderDeniedView, OrderEmulationStopView, OrderEmulationView, OrderEmulationViewKind,
    OrderHeldView, OrderView, Portfolio, PositionView, QuoteRateView, RecentLine, RecentLineWords,
    RecentNoteView, RecentNotes, ReconcileAlertView, ReconcileBlock, SymbolList, VenueBlock,
};
