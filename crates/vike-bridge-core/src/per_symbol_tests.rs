//! The shared router's own contract over a recording double. Each venue's composition (its clients,
//! factories, refusal line and, for bybit, its mode check and cancel notes) is held by its own
//! crate's `tests/offline/per_symbol.rs`; the rows here are the bodies the binance, bybit and okx
//! copies had in common, pinned once.

use std::sync::atomic::{AtomicUsize, Ordering};

use vike_model::events::OrderSubmitted;
use vike_order_sessions::test_support::{key, keys, name, table};

use super::*;

type Log = Arc<Mutex<Vec<String>>>;

struct Client {
    label: String,
    log: Log,
}

impl Client {
    fn say(&self, what: String) {
        lock(&self.log).push(format!("{} {what}", self.label));
    }
}

impl VenueRest for Client {
    fn submit_order(&self, request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        self.say(format!("submit {}", name(request.order_client_id)));
        vec![Event::OrderSubmitted(OrderSubmitted {
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
        })]
    }
    fn cancel_order_typed(
        &self,
        key: OrderIdKey,
        _: &OrderSessions,
    ) -> Result<crate::rest::OrderCancelAck, VenueFailure> {
        let order_client_id = name(key);
        self.say(format!("cancel {order_client_id}"));
        if order_client_id.as_str().starts_with("bad") {
            return Err(VenueApiError {
                code: 7,
                msg: order_client_id.to_string(),
                http_status: None,
            }
            .into());
        }
        Ok(crate::rest::OrderCancelAck::Canceled)
    }
    fn confirm_order(&self, key: OrderIdKey, _: &OrderSessions, _ts: i64) -> Vec<Event> {
        self.say(format!("confirm {}", name(key)));
        Vec::new()
    }
    fn modify_order(
        &self,
        order: &OrderRequest,
        _: &OrderSessions,
        _q: Option<f64>,
        _p: Option<f64>,
    ) -> Vec<Event> {
        self.say(format!("modify {}", name(order.order_client_id)));
        Vec::new()
    }
    fn submit_batch(&self, requests: &[OrderRequest], _: &OrderSessions) -> Vec<Event> {
        self.say(format!("submit_batch {}", requests.len()));
        Vec::new()
    }
    fn cancel_batch(&self, keys: &[OrderIdKey], _: &OrderSessions) -> Result<(), VenueApiError> {
        self.say(format!("cancel_batch {}", keys.len()));
        Ok(())
    }
}

impl ConfirmByOrderClientId for Client {
    const LOOKUP_WINDOW: Option<Duration> = Some(Duration::from_secs(7));

    fn confirm_when(
        &self,
        key: OrderIdKey,
        _: &OrderSessions,
        _ts: i64,
        absent_rejects: bool,
    ) -> Vec<Event> {
        self.say(format!("confirm_when {} {absent_rejects}", name(key)));
        Vec::new()
    }
}

/// **The grid fetch of a first order on a symbol spends the order's wait, so the age is asked again before its POST**:
/// `MAX_SUBMIT_WAIT`'s sum counts from the POST, and the core's clock does not stop for a read. The client built for the
/// symbol stays, and the next order on it goes. A close has no age.
#[test]
fn an_order_past_its_wait_after_the_grid_fetch_is_refused_before_the_post() {
    use crate::exec_actor::{MAX_SUBMIT_WAIT, serving_submit};
    let (log, builds, order_client_ids) = (Log::default(), Arc::default(), Arc::default());
    let rest = router(&log, &builds, &order_client_ids);
    let table = table();
    let order = OrderRequest {
        order_client_id: key("old"),
        symbol: "ETHUSDT".into(),
        ..Default::default()
    };
    let old = Instant::now() - MAX_SUBMIT_WAIT - Duration::from_secs(1);
    let said = serving_submit(old, || rest.submit_order(&order, &table));
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        matches!(&said[1], Event::OrderRejected(r) if r.error.map(vike_errors::NestedError::written).as_ref().is_some_and(|e| e.id
            == crate::refusals::RefusalBridgeCoreOrder::TooOldToSend { waited_s: 0.0, max_s: 0 }
                .error_code()
                .id)),
        "{said:?}"
    );
    assert!(lock(&log).is_empty(), "no POST: {:?}", lock(&log));
    assert_eq!(builds.load(Ordering::SeqCst), 1, "the client it built stays");

    let close = OrderRequest {
        order_client_id: key("leg"),
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..order.clone()
    };
    serving_submit(old, || rest.submit_order(&close, &table));
    assert_eq!(*lock(&log), ["ETHUSDT submit leg"], "a close has no age");

    rest.submit_order(&OrderRequest { order_client_id: key("plain"), ..order }, &table);
    assert_eq!(lock(&log).len(), 2, "outside a served submit nothing asks");
}

static REFUSALS: AtomicUsize = AtomicUsize::new(0);
static REFUSAL_WORDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn refusal_line(request: &OrderRequest, why: &str) {
    REFUSALS.fetch_add(1, Ordering::SeqCst);
    lock(&REFUSAL_WORDS).push(format!("{} {why}", request.symbol));
}

const MOUNTED: &str = "BTCUSDT";

/// A router whose factory builds a client labelled with the symbol, refuses `NOPE`, and counts its
/// calls in `builds`.
fn router(
    log: &Log,
    builds: &Arc<AtomicUsize>,
    order_client_ids: &Arc<OrderClientIdSymbols>,
) -> VenueRestPerSymbol<Client> {
    let (log2, builds2) = (Arc::clone(log), Arc::clone(builds));
    let make: ClientFactory<Client> = Box::new(move |symbol| {
        builds2.fetch_add(1, Ordering::SeqCst);
        if symbol.eq_ignore_ascii_case("NOPE") {
            return Err(VenueFailure::from(VenueApiError {
                code: 0,
                msg: format!("no grid row for {symbol}"),
                http_status: None,
            }));
        }
        Ok(Client { label: symbol.to_string(), log: Arc::clone(&log2) })
    });
    VenueRestPerSymbol::new(
        MOUNTED,
        Client { label: "mounted".into(), log: Arc::clone(log) },
        make,
        Arc::clone(order_client_ids),
        refusal_line,
    )
}

fn order(order_client_id: &str, symbol: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        symbol: symbol.into(),
        timestamp: 9,
        ..Default::default()
    }
}

fn calls(log: &Log) -> Vec<String> {
    std::mem::take(&mut *lock(log))
}

#[test]
fn a_mounted_or_empty_symbol_goes_to_the_mounted_client_and_the_factory_is_never_asked() {
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::default());
    let r = router(&log, &builds, &order_client_ids);
    let table = table();
    r.submit_order(&order("a", "btcusdt"), &table);
    r.submit_order(&order("b", ""), &table);
    r.modify_order(&order("a", "BTCUSDT"), &table, Some(1.0), None);
    r.cancel_order(key("a"), &table).unwrap();
    assert_eq!(
        calls(&log),
        ["mounted submit a", "mounted submit b", "mounted modify a", "mounted cancel a"]
    );
    assert_eq!(builds.load(Ordering::SeqCst), 0);
    assert_eq!(order_client_ids.symbol_of(key("a")), None, "a mounted order is never recorded");
    assert!(order_client_ids.take_touched().is_empty(), "the mounted symbol is never touched");
}

#[test]
fn a_foreign_order_builds_its_client_once_records_its_order_client_id_and_routes_every_later_call()
{
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::default());
    let r = router(&log, &builds, &order_client_ids);
    let table = table();
    r.submit_order(&order("e1", "ethusdt"), &table);
    r.submit_order(&order("e2", "ETHUSDT"), &table);
    r.cancel_order(key("e1"), &table).unwrap();
    r.confirm_order(key("e2"), &table, 3);
    r.confirm_when(key("e2"), &table, 3, true);
    // A modify naming no symbol reads the order client id map (by key); one naming it is routed by it.
    r.modify_order(&order("e1", ""), &table, None, Some(2.0));
    assert_eq!(
        calls(&log),
        [
            "ethusdt submit e1",
            "ethusdt submit e2",
            "ethusdt cancel e1",
            "ethusdt confirm e2",
            "ethusdt confirm_when e2 true",
            "ethusdt modify e1",
        ],
        "one client per symbol, built from the FIRST spelling and cached upper-cased"
    );
    assert_eq!(builds.load(Ordering::SeqCst), 1);
    assert_eq!(order_client_ids.symbol_of(key("e1")).as_deref(), Some("ethusdt"));
    assert_eq!(order_client_ids.take_touched(), ["ETHUSDT"]);
    assert_eq!(
        <VenueRestPerSymbol<Client> as ConfirmByOrderClientId>::LOOKUP_WINDOW,
        Some(Duration::from_secs(7))
    );
}

#[test]
fn an_unseen_order_client_id_falls_back_to_the_mounted_symbol() {
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::default());
    let r = router(&log, &builds, &order_client_ids);
    let table = table();
    r.cancel_order(key("never-seen"), &table).unwrap();
    r.confirm_when(key("never-seen"), &table, 1, false);
    assert_eq!(calls(&log), ["mounted cancel never-seen", "mounted confirm_when never-seen false"]);
    assert_eq!(builds.load(Ordering::SeqCst), 0);
}

#[test]
fn a_factory_failure_is_submitted_then_rejected_in_its_words_and_remembered() {
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::default());
    let r = router(&log, &builds, &order_client_ids);
    let table = table();
    let before = REFUSALS.load(Ordering::SeqCst);
    let events = r.submit_order(&order("n1", "NOPE"), &table);
    match events.as_slice() {
        [Event::OrderSubmitted(s), Event::OrderRejected(j)] => {
            assert_eq!((s.order_client_id, s.timestamp), (key("n1"), 9));
            assert_eq!(j.order_client_id, key("n1"));
            assert_eq!((j.timestamp, j.cause.is_none()), (9, true));
            // words no variant carries: no error on the record, the words in the venue's refusal line alone
            assert!(j.error.is_none(), "{j:?}");
        }
        other => panic!("a refused submit is [Submitted, Rejected]: {other:?}"),
    }
    assert!(REFUSALS.load(Ordering::SeqCst) > before, "the venue's own refusal line runs");
    assert!(lock(&REFUSAL_WORDS).contains(&"NOPE no grid row for NOPE".to_string()));
    // Inside the TTL the factory is not asked again, and every verb answers its own refusal shape.
    r.submit_order(&order("n2", "nope"), &table);
    let cancel = r.cancel_order(key("n1"), &table).unwrap_err();
    assert_eq!((cancel.code, cancel.msg.as_str()), (0, "no grid row for NOPE"));
    match r.modify_order(&order("n1", "NOPE"), &table, Some(1.0), None).as_slice() {
        [Event::OrderModifyRejected(m)] => {
            assert_eq!((m.order_client_id, m.error.is_none()), (key("n1"), true));
            assert!(m.timestamp > 0, "stamped when made, never 0");
        }
        other => panic!("a refused modify is one OrderModifyRejected: {other:?}"),
    }
    assert!(
        r.confirm_order(key("n1"), &table, 1).is_empty(),
        "a status query with no client says nothing"
    );
    assert_eq!(builds.load(Ordering::SeqCst), 1, "one blocking fetch for the burst");
    assert!(calls(&log).is_empty(), "nothing was signed on a guessed grid");
}

#[test]
fn cancel_and_status_take_the_light_client_unless_the_full_one_exists() {
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::<OrderClientIdSymbols>::default());
    let lights = Arc::new(AtomicUsize::new(0));
    let (log2, lights2) = (Arc::clone(&log), Arc::clone(&lights));
    let r = router(&log, &builds, &order_client_ids).with_light_factory(Box::new(move |symbol| {
        lights2.fetch_add(1, Ordering::SeqCst);
        Ok(Client { label: format!("light-{symbol}"), log: Arc::clone(&log2) })
    }));
    let table = table();
    order_client_ids.record(key("s1"), "SOLUSDT");
    r.cancel_order(key("s1"), &table).unwrap();
    r.confirm_order(key("s1"), &table, 1);
    assert_eq!(calls(&log), ["light-SOLUSDT cancel s1", "light-SOLUSDT confirm s1"]);
    assert_eq!((builds.load(Ordering::SeqCst), lights.load(Ordering::SeqCst)), (0, 1));
    // Once a submit built the full client, cancel takes it.
    r.submit_order(&order("s2", "SOLUSDT"), &table);
    r.cancel_order(key("s2"), &table).unwrap();
    assert_eq!(calls(&log), ["SOLUSDT submit s2", "SOLUSDT cancel s2"]);
    // A modify still needs the grid.
    assert_eq!(builds.load(Ordering::SeqCst), 1);
}

#[test]
fn a_batch_is_native_only_when_every_order_is_mounted_and_a_fan_out_keeps_the_first_error() {
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::default());
    let r = router(&log, &builds, &order_client_ids);
    let table = table();
    r.submit_batch(&[order("m1", MOUNTED), order("m2", "")], &table);
    assert_eq!(calls(&log), ["mounted submit_batch 2"]);
    r.submit_batch(&[order("m3", MOUNTED), order("x1", "XRPUSDT")], &table);
    assert_eq!(calls(&log), ["mounted submit m3", "XRPUSDT submit x1"]);

    r.cancel_batch(&keys(&["m1", "m2"]), &table).unwrap();
    assert_eq!(calls(&log), ["mounted cancel_batch 2"], "no foreign id: the native batch");
    let err = r.cancel_batch(&keys(&["bad-1", "x1", "bad-2"]), &table).unwrap_err();
    assert_eq!((err.code, err.msg.as_str()), (7, "bad-1"), "first error wins");
    assert_eq!(
        calls(&log),
        ["mounted cancel bad-1", "XRPUSDT cancel x1", "mounted cancel bad-2"],
        "a foreign id fans out per id, each to its own symbol, every id attempted"
    );
}

#[test]
fn cancel_batch_with_runs_the_callers_own_cancel_for_each_id_of_the_fan_out() {
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::<OrderClientIdSymbols>::default());
    let r = router(&log, &builds, &order_client_ids);
    order_client_ids.record(key("f1"), "DOGEUSDT");
    let seen = Mutex::new(Vec::new());
    r.cancel_batch_with(&keys(&["m1", "f1"]), &table(), |k| {
        lock(&seen).push(name(k).to_string());
        Ok(crate::rest::OrderCancelAck::Canceled)
    })
    .unwrap();
    assert_eq!(*lock(&seen), ["m1", "f1"]);
    assert!(calls(&log).is_empty(), "the caller's cancel, not the router's, ran");
}

#[test]
fn touch_is_upper_cased_deduplicated_never_empty_and_bounded_by_the_engines_cap() {
    let order_client_ids = OrderClientIdSymbols::default();
    order_client_ids.touch("eth");
    order_client_ids.touch("ETH");
    order_client_ids.touch("");
    assert_eq!(order_client_ids.take_touched(), ["ETH"]);
    assert!(order_client_ids.take_touched().is_empty(), "the list starts again");
    for i in 0..vike_execution::MAX_EXTRA_SYMBOLS + 5 {
        order_client_ids.touch(&format!("S{i}"));
    }
    assert_eq!(order_client_ids.take_touched().len(), vike_execution::MAX_EXTRA_SYMBOLS);
}

#[test]
fn note_submit_records_only_a_foreign_order() {
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::<OrderClientIdSymbols>::default());
    let r = router(&log, &builds, &order_client_ids);
    r.note_submit(&order("m", "BtcUsdt"));
    r.note_submit(&order("f", "adausdt"));
    assert_eq!(
        (order_client_ids.symbol_of(key("m")), order_client_ids.symbol_of(key("f")).as_deref()),
        (None, Some("adausdt"))
    );
    assert_eq!(order_client_ids.take_touched(), ["ADAUSDT"]);
    assert!(r.all_mounted(&[order("1", ""), order("2", "btcusdt")]));
    assert!(!r.all_mounted(&[order("1", ""), order("2", "ADAUSDT")]));
    assert_eq!(r.mounted_symbol(), MOUNTED);
    assert!(
        calls(&log).is_empty() && builds.load(Ordering::SeqCst) == 0,
        "bookkeeping signs nothing"
    );
}

/// `adopt`, the body the binance, aster, bybit and okx `adopt_restored` each carried: every restored
/// order that names a symbol is recorded as named (by its key), an empty symbol is not recorded at all.
/// Kill proof: drop `record`'s empty guard and `"blank"` is mapped to `""`.
#[test]
fn adopt_records_each_restored_order_that_names_a_symbol() {
    let order_client_ids = OrderClientIdSymbols::default();
    order_client_ids.adopt(&[
        vike_execution::RestoredOrder::new(key("rest-eth"), "ETHUSDT"),
        vike_execution::RestoredOrder::new(key("blank"), ""),
        vike_execution::RestoredOrder {
            venue_order_id: Some("8812".into()),
            ..vike_execution::RestoredOrder::new(key("rest-sol"), "SOL-USDT-SWAP")
        },
    ]);
    assert_eq!(order_client_ids.symbol_of(key("rest-eth")).as_deref(), Some("ETHUSDT"));
    assert_eq!(order_client_ids.symbol_of(key("rest-sol")).as_deref(), Some("SOL-USDT-SWAP"));
    assert_eq!(order_client_ids.symbol_of(key("blank")), None);
    assert!(
        order_client_ids.take_touched().is_empty(),
        "adopting is not a command: nothing is touched"
    );
}

/// A recorded foreign order is never forgotten to make room: the router's table (`OrderClientIdSymbols::default`)
/// has no cap and the router never calls `forget` (`record` says why). A cleared map would send an old foreign order's cancel to the MOUNTED
/// symbol, where the venue answers "unknown order" (binance -2011, bybit 110001, okx 51401) and the
/// cancel reads "already gone" over a resting order. Folded from the per-venue copies (binance, bybit
/// and okx `order_client_id_map_failure_repro.rs`, okx `tests/offline/per_symbol.rs`), with both symbol spellings
/// they recorded, kept verbatim.
#[test]
fn a_recorded_foreign_order_client_id_is_never_forgotten_to_make_room() {
    let table = OrderSessions::new();
    for foreign in ["ETHUSDT", "ETH-USDT-SWAP"] {
        let order_client_ids = OrderClientIdSymbols::default();
        for n in 0..10_000 {
            order_client_ids.record(table.parse(&format!("c{n}")), foreign);
        }
        assert_eq!(order_client_ids.symbol_of(table.parse("c0")).as_deref(), Some(foreign));
        assert_eq!(order_client_ids.symbol_of(table.parse("c9999")).as_deref(), Some(foreign));
    }
}

/// The bounded table alpaca, oanda and vike-ibkr keep (their three copies' rows, folded): a recorded order keeps
/// its symbol and an unknown one the venue's spelling; past the cap a NEW order is not recorded and the venue's line
/// runs (told the order by its key's number), nothing is evicted for it, re-recording a known order is not growth,
/// and only an order that ended leaves.
#[test]
fn a_capped_table_refuses_a_new_order_when_full_and_only_a_finished_order_leaves_it() {
    static FULL: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());
    let s =
        OrderClientIdSymbols::with_cap(2, |order, cap| lock(&FULL).push((order.to_string(), cap)));
    s.record(key("c1"), "BTCUSD");
    s.record(key("c2"), "ETH/USD");
    assert_eq!(s.label(key("c1"), "BTC/USD"), "BTCUSD");
    assert_eq!(s.label(key("c2"), "ETH/USD"), "ETH/USD");
    assert_eq!(s.label(key("foreign"), "BTC/USD"), "BTC/USD");
    s.record(key("c3"), "SOLUSD");
    assert_eq!(s.label(key("c3"), "SOL/USD"), "SOL/USD", "past the cap: not recorded");
    assert_eq!(*lock(&FULL), [(key("c3").number().to_string(), 2)], "and the venue's line said so");
    assert_eq!(s.label(key("c1"), "BTC/USD"), "BTCUSD", "and nothing was evicted for it");
    s.record(key("c1"), "BTCUSD"); // re-recording a known order is not growth
    assert_eq!(lock(&FULL).len(), 1);
    s.forget(key("c1"));
    s.forget(key("never-recorded"));
    assert_eq!(s.label(key("c1"), "BTC/USD"), "BTC/USD", "the ended order left");
    assert_eq!(s.label(key("c2"), "ETH/USD"), "ETH/USD", "a live order stayed");
    s.record(key("c3"), "SOLUSD");
    assert_eq!(s.label(key("c3"), "SOL/USD"), "SOLUSD", "the freed slot took the new order");
}

/// An empty order client id or symbol is never recorded, so an unnamed fill keeps the venue's spelling.
#[test]
fn an_empty_order_client_id_or_symbol_is_never_recorded() {
    let s = OrderClientIdSymbols::default();
    s.record(OrderIdKey::EMPTY, "BTCUSD");
    s.record(key("c1"), "");
    assert_eq!(s.label(OrderIdKey::EMPTY, "BTC/USD"), "BTC/USD");
    assert_eq!(s.symbol_of(key("c1")), None);
}

/// **The router finds a foreign order's symbol BY ITS KEY** (N5″-5.0a): an order the router never saw submitted
/// (recorded by key, or taught by the adopt hook) is routed to its own symbol by every door, cancel, status, confirm,
/// a modify naming no symbol and a batch cancel.
#[test]
fn the_router_finds_the_symbol_by_key() {
    let (log, builds, order_client_ids) =
        (Log::default(), Arc::new(AtomicUsize::new(0)), Arc::<OrderClientIdSymbols>::default());
    let r = router(&log, &builds, &order_client_ids);
    let table = table();
    let (by_key, restored) = (key("k1"), key("t1"));
    order_client_ids.record(by_key, "solusdt");
    order_client_ids.adopt(&[vike_execution::RestoredOrder::new(restored, "xrpusdt")]);
    r.cancel_order(by_key, &table).unwrap();
    r.confirm_order(by_key, &table, 3);
    r.confirm_when(by_key, &table, 3, true);
    r.modify_order(&order("k1", ""), &table, None, Some(2.0));
    r.cancel_batch(&[by_key], &table).unwrap();
    r.cancel_order(restored, &table).unwrap();
    assert_eq!(
        calls(&log),
        [
            "solusdt cancel k1",
            "solusdt confirm k1",
            "solusdt confirm_when k1 true",
            "solusdt modify k1",
            "solusdt cancel k1",
            "xrpusdt cancel t1",
        ]
    );
    assert_eq!(builds.load(Ordering::SeqCst), 2, "one client per foreign symbol");
}

impl GridBorrower for Client {
    fn regrid(&mut self, grid: SymbolProperties) {
        self.say(format!("regrid {}", grid.tick_size));
    }
}

/// **Every client signs on its symbol's LENT grid and follows the cell** (G4): the mounted client and a foreign one
/// are moved onto the cell's grid on their first call and again only after the lender stored a new grid, before
/// the order goes; a symbol the lender has no cell for keeps the grid its client was built on.
#[test]
fn every_client_follows_its_lent_cell_and_moves_before_the_order_after_a_refresh() {
    use crate::grid_cell::GridCell;
    let grid = |tick| SymbolProperties { tick_size: tick, step_size: 0.001, ..Default::default() };
    let (mounted, foreign) = (GridCell::new(grid(0.1)), GridCell::new(grid(0.5)));
    let lent: HashMap<String, GridCell> =
        [(MOUNTED.to_string(), mounted.clone()), ("ETHUSDT".to_string(), foreign.clone())].into();
    let asks = Arc::new(AtomicUsize::new(0));
    let asks2 = Arc::clone(&asks);
    let lender = GridLender::new(move |symbol| {
        asks2.fetch_add(1, Ordering::SeqCst);
        lent.get(&symbol.to_uppercase()).cloned().ok_or_else(|| format!("no cell for {symbol}"))
    });
    let (log, builds, order_client_ids) = (Log::default(), Arc::default(), Arc::default());
    let r = router(&log, &builds, &order_client_ids).with_grids(lender);
    let table = table();

    r.submit_order(&order("a", "btcusdt"), &table);
    r.submit_order(&order("b", "ETHUSDT"), &table);
    r.submit_order(&order("c", "BTCUSDT"), &table);
    assert_eq!(
        calls(&log),
        [
            "mounted regrid 0.1",
            "mounted submit a",
            "ETHUSDT regrid 0.5",
            "ETHUSDT submit b",
            "mounted submit c",
        ],
        "first use sets each client; nothing moved, nothing set"
    );

    // The lender's refresh: the venue made both grids finer.
    mounted.store(grid(0.01));
    foreign.store(grid(0.05));
    r.submit_order(&order("d", "BTCUSDT"), &table);
    r.modify_order(&order("b", "ETHUSDT"), &table, None, Some(2.0));
    assert_eq!(
        calls(&log),
        ["mounted regrid 0.01", "mounted submit d", "ETHUSDT regrid 0.05", "ETHUSDT modify b"],
        "the next call of each client signs on the new grid"
    );
    assert_eq!(asks.load(Ordering::SeqCst), 2, "each cell is borrowed once, then only looked at");

    r.submit_order(&order("e", "SOLUSDT"), &table);
    assert_eq!(calls(&log), ["SOLUSDT submit e"], "no cell: the client keeps its own grid");
}
