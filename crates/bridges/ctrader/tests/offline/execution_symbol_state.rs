//! The broker's own state for a symbol (`ProtoOASymbol.tradingMode`, `ProtoOALightSymbol.enabled`) is
//! read at the handshake and an order that would OPEN in a symbol it forbids is refused BY NAME, in
//! the bridge, with nothing sent: before this suite those two fields were decoded and ignored, so a
//! listed-but-disabled symbol was admitted and died as the broker's bare reject.
//!
//! No socket: the client is built over a plain command channel (`ExecutionClientCtrader::from_shared`), as in
//! `execution_resting.rs`, so each test reads the `ConnectionCommand` the actor would have been given.
//!
//! A close is NEVER refused: a `reduce_only` exit of either kind, a plain opposite-side MARKET order up
//! to the open size, and every order on a book the venue has not answered for all reach the wire. The
//! decision reads the position book and the order, never the account type, so the HEDGED book (a long
//! AND a short held at once) and the NETTED one (one side) take the same path and both are pinned.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

use vike_bridge_core::execution_drive::error_texts;
use vike_ctrader::execution::ExecutionClientCtrader;
use vike_ctrader::execution::positions::{CloseTracker, PositionTracked, PositionsById};
use vike_ctrader::instrument::symbols::SymbolMap;
use vike_ctrader::instrument::trading_state::Restriction;
use vike_ctrader::refusals::RefusalCtraderOrder;
use vike_ctrader::test_support::rejected;
use vike_ctrader::transport::connection::{ConnectionCommand, ConnectionShared};
use vike_ctrader::transport::proto::{
    ProtoOaLightSymbol, ProtoOaNewOrderReq, ProtoOaSymbol, ProtoOaTradingMode,
};
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_model::{OrderRequest, OrderType};
use vike_order_sessions::test_support::{key, table};

/// What the broker says about EURUSD: `(light.enabled, full.tradingMode)`.
type Wire = (Option<bool>, Option<i32>);

const ENABLED: Wire = (Some(true), Some(ProtoOaTradingMode::Enabled as i32));
const HIDDEN: Wire = (Some(false), None);
const DISABLED_NO_PENDINGS: Wire =
    (Some(true), Some(ProtoOaTradingMode::DisabledWithoutPendingsExecution as i32));
const DISABLED_PENDINGS: Wire =
    (Some(true), Some(ProtoOaTradingMode::DisabledWithPendingsExecution as i32));
const CLOSE_ONLY: Wire = (Some(true), Some(ProtoOaTradingMode::CloseOnlyMode as i32));
/// The four states that forbid an opening order, each with the word the refusal must carry.
const RESTRICTED: [(Wire, &str); 4] = [
    (HIDDEN, "enabled=false"),
    (DISABLED_NO_PENDINGS, "DISABLED_WITHOUT_PENDINGS_EXECUTION"),
    (DISABLED_PENDINGS, "DISABLED_WITH_PENDINGS_EXECUTION"),
    (CLOSE_ONLY, "CLOSE_ONLY_MODE"),
];

/// EURUSD (id 1) and GBPUSD (id 2, always ordinary), a 0.01-lot grid, EURUSD in the given state.
fn symbols(eurusd: Wire) -> SymbolMap {
    let light = vec![
        ProtoOaLightSymbol {
            symbol_id: 1,
            symbol_name: Some("EURUSD".into()),
            enabled: eurusd.0,
            ..Default::default()
        },
        ProtoOaLightSymbol {
            symbol_id: 2,
            symbol_name: Some("GBPUSD".into()),
            enabled: Some(true),
            ..Default::default()
        },
    ];
    let grid = |symbol_id, trading_mode| ProtoOaSymbol {
        symbol_id,
        digits: 5,
        min_volume: Some(100_000),
        step_volume: Some(100_000),
        max_volume: Some(10_000_000_000),
        lot_size: Some(10_000_000),
        trading_mode,
        ..Default::default()
    };
    SymbolMap::from_symbols(&light, &[grid(1, eurusd.1), grid(2, None)])
}

const LONG: i64 = 700_001;
const SHORT: i64 = 700_002;

/// A client whose book holds the given EURUSD positions `(position_id, side, volume_centi)`. `fetched`
/// says whether the venue has ANSWERED for the book (`replace_all`) or it is silence (`upsert` only).
fn rig(
    eurusd: Wire,
    held: &[(i64, i32, i64)],
    fetched: bool,
) -> (ExecutionClientCtrader, mpsc::Receiver<ConnectionCommand>, tokio::sync::mpsc::Receiver<Ingest>)
{
    // An order names a USER name, read through its kept row (decision 0290).
    vike_ctrader::test_support::kept_list_for_tests();
    let (tx, commands) = mpsc::channel();
    let rows = held.iter().enumerate().map(|(n, &(position_id, side, volume))| {
        (
            position_id,
            PositionTracked { symbol_id: 1, side, volume, open_timestamp: 1_000 + n as i64 },
        )
    });
    let mut book = PositionsById::default();
    if fetched {
        book.replace_all(rows, 5_000);
    } else {
        for (id, p) in rows {
            book.upsert(id, p);
        }
    }
    let shared = ConnectionShared {
        tx,
        symbols: Arc::new(symbols(eurusd)),
        ctid: 99,
        orders: Arc::default(),
        positions: Arc::new(Mutex::new(book)),
        closes: Arc::new(Mutex::new(CloseTracker::default())),
        sessions: table(),
    };
    let (events, rx) = event_channel(64);
    // A sentinel path nobody creates: the client is wired and the halt stays unengaged.
    let halt = std::env::temp_dir().join(format!("vike-ctrader-symstate-{}", std::process::id()));
    (
        ExecutionClientCtrader::from_shared(shared, events).with_halt_path(halt.join("HALT")),
        commands,
        rx,
    )
}

#[derive(Default)]
struct Sent {
    new_orders: Vec<ProtoOaNewOrderReq>,
    closes: Vec<(i64, i64)>,
}

fn sent(commands: &mpsc::Receiver<ConnectionCommand>) -> Sent {
    let mut out = Sent::default();
    while let Ok(c) = commands.try_recv() {
        match c {
            ConnectionCommand::NewOrder { req, .. } => out.new_orders.push(req),
            ConnectionCommand::ClosePosition { position_id, volume, .. } => {
                out.closes.push((position_id, volume));
            }
            _ => {}
        }
    }
    out
}

fn order(
    symbol: &str,
    side: i32,
    qty: f64,
    order_type: OrderType,
    reduce_only: bool,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key("c1"),
        venue: vike_model::Venue::Ctrader,
        symbol: symbol.into(),
        side,
        qty,
        order_type,
        reduce_only,
        price: Some(1.1000),
        trigger_price: Some(1.0950),
        ..Default::default()
    }
}

/// Submit and report `(sent, the rejections' errors)`.
fn run(
    eurusd: Wire,
    held: &[(i64, i32, i64)],
    fetched: bool,
    req: &OrderRequest,
) -> (Sent, Vec<Option<vike_errors::ErrorCode>>) {
    let (mut exec, commands, mut rx) = rig(eurusd, held, fetched);
    exec.submit(req, &table()).unwrap();
    (sent(&commands), rejected(&mut rx))
}

/// `refused` is ONE terminal rejection of an order that would open in restricted EURUSD
/// (`RefusalCtraderOrder::SymbolRestricted`: "ctrader: EURUSD is not tradable on this account: ...; nothing was sent"),
/// the broker's own `word` in its mode. Its mode's meaning is the restriction's own sentence, so the id and the two
/// texts are compared.
fn assert_restricted(refused: &[Option<vike_errors::ErrorCode>], word: &str, what: &str) {
    let [Some(error)] = refused else {
        panic!("{what}: exactly one terminal rejection with its error wanted, got {refused:?}")
    };
    let any = RefusalCtraderOrder::SymbolRestricted { name: String::new(), mode: "", meaning: "" };
    assert_eq!(error.id, any.error_code().id, "{what}: {error:?}");
    let texts = error_texts(error);
    assert_eq!(texts.first().map(String::as_str), Some("EURUSD"), "{what}: {texts:?}");
    assert!(
        texts.get(1).is_some_and(|mode| mode.contains(word)),
        "{what}: the broker's word is missing: {texts:?}"
    );
}

/// The point: in each restricted state a plain opening order is refused with ONE terminal rejection that
/// names the symbol, the broker's own word and that nothing was sent, and nothing reaches the wire. This
/// is the test that is red on a tree that ignores the two fields (the order goes out as a `NewOrder`).
#[test]
fn an_opening_order_in_a_restricted_symbol_is_refused_by_name_and_never_sent() {
    for (wire, word) in RESTRICTED {
        for (kind, req) in [
            ("market buy", order("EURUSD", 1, 1000.0, OrderType::Market, false)),
            ("market sell", order("EURUSD", -1, 1000.0, OrderType::Market, false)),
            ("limit buy", order("EURUSD", 1, 1000.0, OrderType::Limit, false)),
            ("stop sell", order("EURUSD", -1, 1000.0, OrderType::Stop, false)),
        ] {
            let (got, refused) = run(wire, &[], true, &req);
            assert!(
                got.new_orders.is_empty() && got.closes.is_empty(),
                "{word}/{kind}: an opening order reached the wire"
            );
            assert_restricted(&refused, word, &format!("{word}/{kind}"));
        }
    }
}

/// A close is never refused, in any restricted state, on either book shape: a `reduce_only` market exit,
/// a `reduce_only` resting stop and limit (a bracket's legs), and a PLAIN opposite-side market order up
/// to the open size (the netted account's usual flatten) all reach the wire and are not rejected.
#[test]
fn a_close_always_gets_through_a_restricted_symbol() {
    for (wire, word) in RESTRICTED {
        // NETTED: one long. HEDGED: a long and a short held at once.
        for (shape, held) in [
            ("netted", vec![(LONG, 1, 100_000)]),
            ("hedged", vec![(LONG, 1, 100_000), (SHORT, -1, 100_000)]),
        ] {
            let tag = format!("{word}/{shape}");
            // reduce_only market SELL: the close route, capped at the long.
            let (got, reject) =
                run(wire, &held, true, &order("EURUSD", -1, 1000.0, OrderType::Market, true));
            assert!(reject.is_empty(), "{tag}: a reduce_only exit was refused: {reject:?}");
            assert_eq!(got.closes, vec![(LONG, 100_000)], "{tag}: reduce_only market");
            // PLAIN market SELL up to the long: a close by position id, no flag needed.
            let (got, reject) =
                run(wire, &held, true, &order("EURUSD", -1, 1000.0, OrderType::Market, false));
            assert!(reject.is_empty(), "{tag}: a plain closing order was refused: {reject:?}");
            assert_eq!(got.closes, vec![(LONG, 100_000)], "{tag}: plain market close");
            // reduce_only resting exits are sent (the broker decides what a resting exit does).
            for (kind, req) in [
                ("stop", order("EURUSD", -1, 1000.0, OrderType::Stop, true)),
                ("limit", order("EURUSD", -1, 1000.0, OrderType::Limit, true)),
            ] {
                let (got, reject) = run(wire, &held, true, &req);
                assert!(
                    reject.is_empty(),
                    "{tag}/{kind}: a reduce_only exit was refused: {reject:?}"
                );
                assert_eq!(got.new_orders.len(), 1, "{tag}/{kind}: the exit must be sent");
            }
        }
    }
}

/// The edge of "close": a plain order LARGER than the opposing position opens the excess (a flip) and is
/// refused; and in a hedged book only the OPPOSING side is closing room, so a BUY past the short is an
/// opening order while a BUY up to the short closes it.
#[test]
fn only_the_part_that_opens_is_refused() {
    for (wire, word) in RESTRICTED {
        let (got, reject) = run(
            wire,
            &[(LONG, 1, 100_000)],
            true,
            &order("EURUSD", -1, 5000.0, OrderType::Market, false),
        );
        assert!(
            got.new_orders.is_empty() && got.closes.is_empty(),
            "{word}: a flip reached the wire"
        );
        assert_eq!(reject.len(), 1, "{word}: a flip past the long is an opening order: {reject:?}");

        let hedged = [(LONG, 1, 100_000), (SHORT, -1, 100_000)];
        let (got, reject) =
            run(wire, &hedged, true, &order("EURUSD", 1, 1000.0, OrderType::Market, false));
        assert!(reject.is_empty(), "{word}: a BUY up to the short closes it: {reject:?}");
        assert_eq!(got.closes, vec![(SHORT, 100_000)], "{word}");
        let (_, reject) =
            run(wire, &hedged, true, &order("EURUSD", 1, 2000.0, OrderType::Market, false));
        assert_eq!(reject.len(), 1, "{word}: a BUY past the short opens: {reject:?}");
    }
}

/// A book the venue has not answered for is SILENCE, not proof that no position is held: an order on it
/// is NOT refused by the bridge (the broker decides), so a restart cannot trap a close behind a refusal.
#[test]
fn an_unfetched_book_refuses_nothing() {
    for (wire, word) in RESTRICTED {
        let (got, reject) =
            run(wire, &[], false, &order("EURUSD", 1, 1000.0, OrderType::Market, false));
        assert!(reject.is_empty(), "{word}: refused on a book that has not spoken: {reject:?}");
        assert_eq!(got.new_orders.len(), 1, "{word}: the order must reach the broker");
    }
}

/// No regression: an ENABLED symbol, an absent tradingMode, and another symbol while EURUSD is
/// restricted are all admitted exactly as before.
#[test]
fn an_ordinary_symbol_is_untouched() {
    let buy = |symbol| order(symbol, 1, 1000.0, OrderType::Market, false);
    for (label, wire, symbol) in [
        ("ENABLED", ENABLED, "EURUSD"),
        ("absent tradingMode", (Some(true), None), "EURUSD"),
        ("nothing stated", (None, None), "EURUSD"),
        ("another symbol, EURUSD closed-only", CLOSE_ONLY, "GBPUSD"),
    ] {
        let (got, reject) = run(wire, &[], true, &buy(symbol));
        assert!(reject.is_empty(), "{label}: refused: {reject:?}");
        assert_eq!(got.new_orders.len(), 1, "{label}: the order must be sent");
    }
}

/// The map the client holds is a SHARED cell for the trading state: rewriting it (what the actor does on a
/// symbol-changed event and at every reconnect) changes the verdict of the very next order, in both directions,
/// with no client rebuilt. Red on a map whose state is fixed at the handshake.
#[test]
fn a_restriction_rewritten_in_the_shared_map_changes_the_next_verdict() {
    vike_ctrader::test_support::kept_list_for_tests();
    let map = Arc::new(symbols(ENABLED));
    let (tx, commands) = mpsc::channel();
    let mut book = PositionsById::default();
    book.replace_all(std::iter::empty::<(i64, PositionTracked)>(), 5_000);
    let shared = ConnectionShared {
        tx,
        symbols: map.clone(),
        ctid: 99,
        orders: Arc::default(),
        positions: Arc::new(Mutex::new(book)),
        closes: Arc::new(Mutex::new(CloseTracker::default())),
        sessions: table(),
    };
    let (events, mut rx) = event_channel(64);
    let halt =
        std::env::temp_dir().join(format!("vike-ctrader-symstate-cell-{}", std::process::id()));
    let mut exec =
        ExecutionClientCtrader::from_shared(shared, events).with_halt_path(halt.join("HALT"));
    let buy = order("EURUSD", 1, 1000.0, OrderType::Market, false);

    exec.submit(&buy, &table()).unwrap();
    assert!(rejected(&mut rx).is_empty(), "an ordinary symbol");
    assert_eq!(sent(&commands).new_orders.len(), 1);

    map.set_restrictions(HashMap::from([(1, Restriction::CloseOnly)]));
    exec.submit(&buy, &table()).unwrap();
    assert_restricted(&rejected(&mut rx), "CLOSE_ONLY_MODE", "close-only");
    assert!(sent(&commands).new_orders.is_empty(), "the restricted symbol must not reach the wire");

    map.set_restrictions(HashMap::new());
    exec.submit(&buy, &table()).unwrap();
    assert!(rejected(&mut rx).is_empty(), "the broker freed the symbol");
    assert_eq!(sent(&commands).new_orders.len(), 1);
}
