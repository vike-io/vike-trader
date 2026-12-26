//! **The DESTRUCTIVE verb's input validation, driven through the REAL `DeleteSeries` arm over a
//! loopback socket** — not through `removal`'s pure helpers, because the defect this file pins was
//! a gate the SERVER stood down while every helper below it behaved exactly as documented.
//!
//! # What a client could do before this file existed
//!
//! `crates/vike-datahub/src/server/delete.rs`'s `delete_series_verb` gated its sweep on
//! `produced_by.is_none()`. The wire field is `Option<String>`, so a BLANK value is `Some("")` —
//! not absent — and it satisfied the gate. It then satisfied the provenance check too, vacuously:
//! `crates/vike-data/src/store/store_kind.rs`'s `key_matches_prefix` is `starts_with`, and every key
//! starts with the empty string. Two guards, one token, on a verb that takes the only copy.
//!
//! `crates/vike-data/src/store/store_kind.rs`'s `resolve_produced_by` had refused exactly that spelling
//! since it was written and said so in its own doc. It had ONE caller in the tree
//! (`crates/vike-datahub/src/datahub_cli/store_cmd.rs`'s `run_rm_series`, the LOCAL route) and the
//! server was not it.
//!
//! # ⚠ `HistoryStoreMemory` cannot demonstrate this, and a test over it would have passed before the fix
//!
//! That double inherits the REFUSING trait defaults for `series_commits` and
//! `delete_series_checked`, so today's code already answers `Response::Error` over it — for an
//! unrelated reason. A test asserting `Response::Error` alone would have been green against the
//! defect. Hence [`PlantedStore`]: a double that CAN answer provenance and CAN delete, and records
//! what it deleted, so "the wildcard delete happened" is what a failure says.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use vike_data::store::removal::SeriesSelector;
use vike_data::store::store_kind::key_matches_prefix;
use vike_data::{HistoryStore, HistoryStoreError, SeriesCoverage, SeriesId};
use vike_datahub::serve_authed;
use vike_datahub_client::PROTO_VERSION;
use vike_datahub_client::proto::{Request, Response};
use vike_hub_protocol::auth::{self, DATAHUB_DOMAIN, HubKeys, Scope};
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;
use vike_model::StoreKindId;
use vike_model::Venue;

const OBSERVE_KEY: &[u8] = b"observe-key-observe-key-observe-";
const CONTROL_KEY: &[u8] = b"control-key-control-key-control-";

/// The commit key every planted series records — a real `klines:` prefix, so a NON-blank assertion
/// over it genuinely succeeds and the tests below are not all measuring the same refusal.
const PLANTED_COMMIT: &str = "klines:binance:BTCUSDT:1h:2026-09-01";

// ------------------------------------------------------------------------------------------------
// The double
// ------------------------------------------------------------------------------------------------

/// A `HistoryStore` that enumerates a planted set, reports one commit key per series, and RECORDS
/// every `delete_series_checked` it was asked to perform.
///
/// ⚠ Its `delete_series_checked` honours the same `starts_with` re-check
/// `crates/vike-store/src/datafusion_hist/lifecycle.rs`'s `delete_series_checked` performs under the series
/// lock. Without that the double would be MORE permissive than the real store, and every absence
/// this file asserts would be an absence the production path might not have.
struct PlantedStore {
    series: Vec<SeriesId>,
    deleted: Mutex<Vec<SeriesId>>,
}

impl PlantedStore {
    fn new(series: Vec<SeriesId>) -> Self {
        Self { series, deleted: Mutex::new(Vec::new()) }
    }
    fn deleted(&self) -> Vec<SeriesId> {
        self.deleted.lock().unwrap().clone()
    }
}

impl HistoryStore for PlantedStore {
    fn list_series(&self) -> Result<Vec<SeriesId>, HistoryStoreError> {
        Ok(self.series.clone())
    }
    fn inventory(&self) -> Result<Vec<(SeriesId, SeriesCoverage)>, HistoryStoreError> {
        Ok(self
            .series
            .iter()
            .map(|id| (id.clone(), SeriesCoverage { rows: 1, ..SeriesCoverage::default() }))
            .collect())
    }
    fn series_commits(&self, _id: &SeriesId) -> Result<Vec<String>, HistoryStoreError> {
        Ok(vec![PLANTED_COMMIT.to_string()])
    }
    fn series_facts(
        &self,
        _id: &SeriesId,
    ) -> Result<(SeriesCoverage, Vec<String>), HistoryStoreError> {
        let coverage = SeriesCoverage { rows: 1, ..SeriesCoverage::default() };
        Ok((coverage, vec![PLANTED_COMMIT.to_string()]))
    }
    fn delete_series_checked(
        &self,
        id: &SeriesId,
        require_produced_by: Option<&str>,
    ) -> Result<(), HistoryStoreError> {
        if let Some(prefix) = require_produced_by
            && !key_matches_prefix(PLANTED_COMMIT, prefix)
        {
            return Err(HistoryStoreError::Query(format!("{} carries a foreign key", id.kind)));
        }
        self.deleted.lock().unwrap().push(id.clone());
        Ok(())
    }

    // ---- inert stubs: this double exists for the delete path and nothing else -----------------
    vike_data::hist_store_stubs!(inert: all);
}

// ------------------------------------------------------------------------------------------------
// Harness
// ------------------------------------------------------------------------------------------------

fn keys() -> HubKeys {
    HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec())
}

fn planted() -> Vec<SeriesId> {
    ["BTCUSDT", "ETHUSDT", "SOLUSDT"]
        .into_iter()
        .map(|s| {
            SeriesId::per_symbol(
                StoreKindId::Bar,
                SeriesOrigin::venue(Venue::Binance),
                s,
                BarInterval::from_word("1h"),
            )
        })
        .collect()
}

/// A KEYED server over a planted store. Keyed because `delete_series_verb` refuses a key-LESS one
/// outright and this file is about the check AFTER that one.
fn spawn(store: Arc<PlantedStore>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let served: Arc<dyn HistoryStore + Send + Sync> = store;
    thread::spawn(move || {
        let _ = serve_authed(listener, served, None, Some(keys()), None, None, None);
    });
    addr
}

fn control_stream(addr: SocketAddr) -> TcpStream {
    let mut s = TcpStream::connect(addr).expect("connect");
    let nonce = vike_datahub::test_support::hello(&mut s);
    let mac = auth::sign(
        DATAHUB_DOMAIN,
        keys().key_for(Scope::Write),
        &nonce,
        PROTO_VERSION,
        Scope::Write,
    );
    write_frame(&mut s, &HandshakeFrame::Auth { scope: Scope::Write, mac }).expect("auth");
    match read_frame::<_, HandshakeReply>(&mut s).expect("auth answer") {
        HandshakeReply::AuthOk { .. } => {}
        other => panic!("expected AuthOk, got {other:?}"),
    }
    s
}

fn delete(
    addr: SocketAddr,
    selector: SeriesSelector,
    produced_by: Option<&str>,
    dry_run: bool,
) -> Response {
    let mut s = control_stream(addr);
    let req =
        Request::DeleteSeries { selector, produced_by: produced_by.map(str::to_string), dry_run };
    write_frame(&mut s, &req).expect("write DeleteSeries");
    read_frame::<_, Response>(&mut s).expect("read the answer")
}

/// A KEYED server over a freshly planted store, asked (not as a dry run) to delete the binance bar
/// SWEEP under `produced_by`: the store, to read what it deleted, and the answer.
fn delete_planted_sweep(produced_by: Option<&str>) -> (Arc<PlantedStore>, Response) {
    let store = Arc::new(PlantedStore::new(planted()));
    let addr = spawn(Arc::clone(&store));
    let r = delete(
        addr,
        SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance)),
        produced_by,
        false,
    );
    (store, r)
}

fn error_text(r: &Response) -> &str {
    match r {
        Response::Error(m) => m.as_str(),
        other => panic!("expected Response::Error, got {other:?}"),
    }
}

// ------------------------------------------------------------------------------------------------
// The floor — this harness can actually delete, so every absence below means something
// ------------------------------------------------------------------------------------------------

/// ⚠ **The non-vacuity floor.** Every test below asserts that NOTHING was deleted; if the harness
/// could never delete anything they would all pass against a server that refused every request for
/// any reason at all. This one proves a legitimate assertion still goes through and still removes
/// the planted series.
#[test]
fn the_suite_can_actually_delete() {
    let (store, r) = delete_planted_sweep(Some("klines:"));
    match r {
        Response::Deleted(done) => {
            let outcome = done.outcome.expect("a non-dry run carries an outcome");
            assert_eq!(outcome.deleted.len(), 3, "{outcome:?}");
        }
        other => panic!("a valid literal prefix must be served, got {other:?}"),
    }
    assert_eq!(store.deleted().len(), 3, "the store really removed them");
}

// ------------------------------------------------------------------------------------------------
// The blank assertion
// ------------------------------------------------------------------------------------------------

/// **A BLANK `produced_by` is refused AT THE SERVER, and nothing is deleted.**
///
/// Fails against the pre-fix server as `Response::Deleted` with three series removed — and the
/// recorder assertion is what makes the failure message say *the wildcard delete happened* rather
/// than *the variant was wrong*.
#[test]
fn a_blank_produced_by_is_refused_at_the_server_and_deletes_nothing() {
    let (store, r) = delete_planted_sweep(Some(""));
    let msg = error_text(&r);
    assert!(msg.contains("BLANK"), "the refusal names what was wrong: {msg}");
    assert!(
        msg.contains("matches every key"),
        "...and why an empty prefix is not an assertion: {msg}"
    );
    assert!(store.deleted().is_empty(), "a wildcard delete happened: {:?}", store.deleted());
}

/// **A WHITESPACE `produced_by` is refused the same way** — and this is the test that had to be
/// written carefully.
///
/// ⚠ Against the PRE-FIX server `Some("   ")` already answered `Response::Error`, because a
/// whitespace prefix is a literal prefix matching no key and `RemovalPlan::verdict` refuses it. A
/// `matches!(_, Response::Error(_))` assertion would therefore have been GREEN against the defect —
/// a needle matching a substring of the wrong answer, which this repository has been bitten by
/// twice. Two discriminations instead:
///
/// 1. the message must carry the BLANK sentence and must NOT carry `provenance REFUSED`, which is
///    the pre-fix answer's own wording;
/// 2. the `dry_run: true` arm changes VARIANT rather than text: the server's dry-run path returns
///    the plan WITHOUT consulting `RemovalPlan::verdict`, so before the fix a blank dry run
///    rendered a plan reading `provenance: SATISFIED`.
#[test]
fn a_whitespace_produced_by_is_refused_the_same_way() {
    let store = Arc::new(PlantedStore::new(planted()));
    let addr = spawn(Arc::clone(&store));

    let r = delete(
        addr,
        SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance)),
        Some("   "),
        false,
    );
    let msg = error_text(&r);
    assert_eq!(
        msg,
        "delete_series: --produced-by \"   \" is BLANK, so there is nothing to assert against — an \
         empty prefix matches every key, which makes the provenance check pass for every series \
         while looking like an assertion, and satisfies the rule that REQUIRES one before a \
         wildcard delete. Pass a literal prefix instead, or omit the flag.",
        "the refusal is about the ASSERTION, not the plan-time verdict's refusal — that one reads \
         as a finding about the operator's store"
    );
    assert!(store.deleted().is_empty(), "{:?}", store.deleted());

    // The VARIANT discrimination: a dry run answered `Deleted` before the fix.
    let dry = delete(
        addr,
        SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance)),
        Some("\t \n"),
        true,
    );
    let msg = error_text(&dry);
    assert!(msg.contains("BLANK"), "a dry run is refused at the same door: {msg}");
}

/// **The refusal is about the ASSERTION, not about the sweep** — so a fully-named series is refused
/// too, where the sweep gate is not in play at all.
///
/// Fails against the pre-fix server as `Deleted`, with the one named series removed.
#[test]
fn a_blank_produced_by_is_refused_for_a_fully_named_series_too() {
    let store = Arc::new(PlantedStore::new(planted()));
    let addr = spawn(Arc::clone(&store));
    let selector = SeriesSelector {
        kind: StoreKindId::Bar,
        venue: SeriesOrigin::venue(Venue::Binance),
        symbol: Some("BTCUSDT".into()),
        group: None,
        interval: Some("1h".into()),
        source: None,
    };
    assert!(!selector.is_sweep(), "the fixture must not be a sweep, or this proves nothing");
    let r = delete(addr, selector, Some(""), false);
    assert!(error_text(&r).contains("BLANK"), "{r:?}");
    assert!(store.deleted().is_empty(), "{:?}", store.deleted());
}

// ------------------------------------------------------------------------------------------------
// Regression pins on the reorder
// ------------------------------------------------------------------------------------------------

/// **Over the wire a delete reaches a `source=` lane by naming it, with its dry run, and a delete that names
/// none takes the sourceless series alone.** The double lists the lane in `inventory` too, so the selector
/// is what keeps it out, whatever a store's enumeration holds.
#[test]
fn a_delete_reaches_a_lane_only_by_naming_it() {
    let archive = SeriesId::per_symbol(
        StoreKindId::Quote,
        SeriesOrigin::venue(Venue::Dukascopy),
        "EURUSD",
        None,
    );
    let lane = archive.clone().with_source("recorder");
    let store = Arc::new(PlantedStore::new(vec![archive.clone(), lane.clone()]));
    let addr = spawn(Arc::clone(&store));
    let mut selector =
        SeriesSelector::new(StoreKindId::Quote, SeriesOrigin::venue(Venue::Dukascopy));
    selector.symbol = Some("EURUSD".into());
    selector.source = Some("recorder".into());

    match delete(addr, selector.clone(), None, true) {
        Response::Deleted(done) => {
            let planned: Vec<&SeriesId> = done.plan.series.iter().map(|s| &s.id).collect();
            assert_eq!(planned, [&lane]);
            assert!(done.outcome.is_none());
        }
        other => panic!("{other:?}"),
    }
    assert!(store.deleted().is_empty(), "a dry run removes nothing");

    delete(addr, selector.clone(), None, false);
    assert_eq!(store.deleted(), vec![lane.clone()]);

    selector.source = None;
    delete(addr, selector, None, false);
    assert_eq!(store.deleted(), [lane, archive]);
}

/// **The sweep gate still refuses a MISSING assertion.** Passes before AND after — it is a
/// REGRESSION pin on moving the sweep gate behind the resolver, not a fail-first test, and it is
/// labelled so nobody counts it as one.
#[test]
fn the_sweep_gate_still_refuses_a_missing_assertion() {
    let (store, r) = delete_planted_sweep(None);
    let msg = error_text(&r);
    assert!(msg.contains("SWEEP"), "{msg}");
    assert!(store.deleted().is_empty(), "{:?}", store.deleted());
}

/// **A declared producer PATH is RESOLVED by the server**, the way the local route has always
/// resolved it. `crates/vike-data/src/demo.rs` is a declared producer in `STORE_KINDS` whose
/// commit-key template carries the `demo-tape:` prefix.
///
/// Fails against the pre-fix server: the path was asserted LITERALLY, no key started with it, and
/// the operator was told their store carried foreign provenance — a wrong answer that reads as a
/// serious finding about the data, which is exactly what let it survive.
///
/// Here the resolved prefix does NOT match the planted `klines:` key, so the correct answer is a
/// provenance refusal naming the resolved prefix rather than the path. That is the discrimination:
/// before the fix the message quoted the PATH, after it the resolved PREFIX.
#[test]
fn a_declared_producer_path_is_resolved_by_the_server() {
    let (store, r) = delete_planted_sweep(Some("crates/vike-data/src/demo.rs"));
    let msg = error_text(&r);
    // the verdict quotes the prefix it ASSERTED: the resolved one, so not the PATH literally
    assert!(
        msg.contains("--produced-by \"demo-tape:v\""),
        "the server resolved the path to the prefix STORE_KINDS declares: {msg}"
    );
    assert!(store.deleted().is_empty(), "{:?}", store.deleted());
}

/// **An UNDECLARED producer path is refused by name**, rather than asserted literally and reported
/// as foreign data. Fails closed: nothing is deleted either way, but the message is the difference
/// between "your argument was never resolved" and "your store is foreign".
#[test]
fn an_undeclared_producer_path_is_refused_by_name() {
    let (store, r) = delete_planted_sweep(Some("crates/vike-data/src/no_such_producer.rs"));
    let msg = error_text(&r);
    assert!(msg.contains("STORE_KINDS"), "the refusal names the roster it consulted: {msg}");
    assert!(store.deleted().is_empty(), "{:?}", store.deleted());
}

/// **An executed delete leaves one WARN naming the series, the prefix and the rows, and a rehearsal
/// none.** No route journals a delete, so this line is the only record of one. It is read through the
/// GLOBAL capture because the server logs from its connection thread, and filtered by a symbol no
/// other test in this binary plants. The local route's half is
/// `crates/vike-datahub/tests/datafusion_serve/store_cli/verbs.rs`'s
/// `data_rm_logs_its_executed_delete_and_a_rehearsal_logs_none`.
#[test]
fn every_executed_delete_leaves_one_warning_and_a_rehearsal_none() {
    const SYMBOL: &str = "WARNPINUSDT";
    let mine = || {
        vike_log::capture::global("vike_data::store::removal")
            .into_iter()
            .filter(|e| e.field("series").is_some_and(|s| s.contains(SYMBOL)))
            .collect::<Vec<_>>()
    };
    assert!(mine().is_empty(), "the capture is installed before the first delete");

    let id = SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::venue(Venue::Binance),
        SYMBOL,
        BarInterval::from_word("1h"),
    );
    let store = Arc::new(PlantedStore::new(vec![id]));
    let addr = spawn(Arc::clone(&store));
    let mut selector = SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance));
    selector.symbol = Some(SYMBOL.to_string());
    selector.interval = Some("1h".to_string());

    let rehearsal = delete(addr, selector.clone(), Some("klines:"), true);
    assert!(matches!(rehearsal, Response::Deleted(_)), "{rehearsal:?}");
    assert!(mine().is_empty(), "a rehearsal deleted nothing and says nothing");

    let done = delete(addr, selector, Some("klines:"), false);
    assert!(matches!(done, Response::Deleted(_)), "{done:?}");
    assert_eq!(store.deleted().len(), 1, "the delete ran");
    let events = mine();
    assert_eq!(events.len(), 1, "one series, one line: {events:?}");
    assert_eq!(events[0].level, tracing::Level::WARN);
    assert_eq!(events[0].message, "series deleted");
    assert_eq!(events[0].field("prefix"), Some("klines:"));
    assert_eq!(events[0].field("rows"), Some("1"));
}
