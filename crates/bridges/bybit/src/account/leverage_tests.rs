//! bybit's leverage READ over a scripted signed transport (decision 0182): no venue network.
//!
//! ⚠ The fixtures are the venue's DOCUMENTED shapes, not captures from the demo host (the module doc
//! of `account/leverage.rs` says why that matters); a capture replaces them in the live demo drill.
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`the_account_mode_must_be_plain_cross`] | an isolated or portfolio-margin account asked to hold a figure the engine cannot model |
//! | [`one_position_row_is_read_and_every_other_shape_refused`] | a hedge account, a flat answer, a portfolio account's empty leverage or a symbol held isolated read as a number |
//! | [`the_maximum_is_the_instrument_rows_and_a_non_linear_row_is_refused`] | a figure above the symbol's maximum asked of the venue |
//! | [`a_clean_account_passes_the_probe_with_reads_only`] | the probe writing, or reading more than it says |
//! | [`each_refusal_reason_is_said_and_nothing_is_written`] | a refused account half-applied |
//! | [`held_equal_to_the_figure_is_a_no_op_with_no_sleep`] | an extra write or wait when stated equals current |
//! | [`the_poll_converges_when_the_write_lands_and_never_assumes_when_it_does_not`] | "assume it worked" |
//! | [`an_unreadable_venue_confirms_nothing_and_leaks_no_key`] | a transport failure read as a confirmation, or a credential in the words |

use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use vike_bridge_core::leverage_read::{confirm, probe};
use vike_bridge_core::scripted_rest::RestTransportScript;
use vike_bridge_core::transport::VenueApiError;
use vike_secrets::credentials::Credentials;

use super::*;
use crate::refusals::RefusalBybitLeverageId;
use vike_bridge_core::signer::SignerJson;
use vike_bridge_core::transport::json::RestTransportJson;

/// The scripted bybit transport: the shared wire over bybit's signed door (the log keeps no params). A newtype,
/// because the seam and the wire are both `vike_bridge_core`'s.
struct Scripted(RestTransportScript);

impl RestTransportJson for Scripted {
    fn signed(
        &self,
        _base_url: &str,
        path: &str,
        method: &str,
        _params: &[(&str, Value)],
        _signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        self.0.answer(method, path, Vec::new())
    }
}

/// The reader of the USER name `BTCUSDT.P` (decision 0290): its kept row's `BTCUSDT`, in `linear`.
fn reader(wire: RestTransportScript) -> LeverageReaderBybit<Scripted> {
    crate::history::kept_list_for_tests();
    let creds = Credentials {
        api_key: "k".to_string().into(),
        api_secret: "s".to_string().into(),
        passphrase: None,
    };
    LeverageReaderBybit::new(
        BybitV5Signer::new(&creds, || 0),
        Scripted(wire),
        "https://demo",
        "BTCUSDT.P",
    )
}

fn envelope(result: Value) -> Value {
    json!({"retCode": 0, "retMsg": "OK", "result": result, "retExtInfo": {}, "time": 1})
}

/// A SPOT pair holds no leverage (decision 0231): both reads refuse in words WITHOUT a request (the scripted wire
/// panics on any unscripted read), and the lane leaves the symbol at the engine's own rate.
#[test]
fn a_spot_pair_has_no_leverage_to_read() {
    crate::history::kept_list_for_tests();
    let (wire, log) = RestTransportScript::new();
    let creds = Credentials {
        api_key: "k".to_string().into(),
        api_secret: "s".to_string().into(),
        passphrase: None,
    };
    let reader = LeverageReaderBybit::new(
        BybitV5Signer::new(&creds, || 0),
        Scripted(wire),
        "https://demo",
        "DOGEUSDT",
    );
    let spot = RefusalBybitLeverage::SpotPairRead { symbol: "DOGEUSDT".into() };
    for why in [reader.held().map(|_| ()), reader.venue_max().map(|_| ())] {
        assert_eq!(why, Err(spot.to_string()), "a spot pair has no leverage");
    }
    assert!(log.borrow().is_empty(), "no request: {:?}", log.borrow());
}

/// A name with no kept row (the old spot spelling, decision 0290) is refused in words, read in no guessed book.
#[test]
fn a_name_with_no_kept_row_reads_no_leverage() {
    crate::history::kept_list_for_tests();
    let (wire, log) = RestTransportScript::new();
    let creds = Credentials::for_test("k", "s", None);
    let reader = LeverageReaderBybit::new(
        BybitV5Signer::new(&creds, || 0),
        Scripted(wire),
        "x",
        "DOGEUSDT.S",
    );
    let why = reader.held().map(|_| ()).expect_err("no kept row");
    let rows = vike_catalog::kept_list("bybit").expect("the test list is held");
    let catalog = vike_catalog::kept_row_of_user_name(&rows, "bybit", "DOGEUSDT.S").unwrap_err();
    let no_row = crate::refusals::RefusalBybitSymbol::NoKeptRow { why: catalog };
    assert_eq!(why, no_row.to_string());
    assert!(log.borrow().is_empty(), "no request: {:?}", log.borrow());
}

fn account_info(mode: &str) -> Value {
    envelope(json!({"marginMode": mode, "unifiedMarginStatus": 5, "isMasterTrader": false}))
}

fn row(symbol: &str, leverage: &str, size: &str, index: i64) -> Value {
    json!({
        "symbol": symbol, "side": if size == "0" { "" } else { "Buy" }, "size": size,
        "leverage": leverage, "positionIdx": index, "tradeMode": 0, "avgPrice": "0"
    })
}

fn positions(rows: Vec<Value>) -> Value {
    envelope(json!({"list": rows, "category": "linear"}))
}

fn instruments(kind: &str, max: &str) -> Value {
    envelope(json!({"category": "linear", "list": [{
        "symbol": "BTCUSDT", "contractType": kind, "status": "Trading", "baseCoin": "BTC",
        "quoteCoin": "USDT", "settleCoin": "USDT",
        "leverageFilter": {"minLeverage": "1", "maxLeverage": max, "leverageStep": "0.01"},
        "priceFilter": {"tickSize": "0.10"},
        "lotSizeFilter": {"qtyStep": "0.001", "minOrderQty": "0.001", "minNotionalValue": "5"}
    }]}))
}

const INFO: &str = "/v5/account/info";
const LIST: &str = "/v5/position/list";
const INSTR: &str = "/v5/market/instruments-info";

/// A clean account: plain cross, flat at `held`, a 100x symbol.
fn clean(held: &str) -> RestTransportScript {
    RestTransportScript::new()
        .0
        .says(INFO, account_info("REGULAR_MARGIN"))
        .says(LIST, positions(vec![row("BTCUSDT", held, "0", 0)]))
        .says(INSTR, instruments("LinearPerpetual", "100.00"))
}

#[test]
fn the_account_mode_must_be_plain_cross() {
    assert_eq!(check_margin_mode(&json!({"marginMode": "REGULAR_MARGIN"})), Ok(()));
    assert_eq!(
        check_margin_mode(&json!({"marginMode": "ISOLATED_MARGIN"})),
        Err(RefusalBybitLeverage::IsolatedAccount)
    );
    assert_eq!(
        check_margin_mode(&json!({"marginMode": "PORTFOLIO_MARGIN"})),
        Err(RefusalBybitLeverage::PortfolioAccount)
    );
    assert_eq!(
        check_margin_mode(&json!({"marginMode": "SOMETHING_NEW"})),
        Err(RefusalBybitLeverage::MarginModeWord { word: "SOMETHING_NEW".into() })
    );
    assert_eq!(
        check_margin_mode(&json!({"unifiedMarginStatus": 5})),
        Err(RefusalBybitLeverage::NoMarginMode),
        "no field, no guess"
    );
}

#[test]
fn one_position_row_is_read_and_every_other_shape_refused() {
    let read = |rows: Vec<Value>| parse_position(&json!({"list": rows}), "BTCUSDT");
    assert_eq!(
        read(vec![row("BTCUSDT", "10", "0", 0)]),
        Ok(HeldLeverage { held: 10.0, position_open: false })
    );
    assert_eq!(
        read(vec![row("BTCUSDT", "2.5", "0.012", 0)]),
        Ok(HeldLeverage { held: 2.5, position_open: true }),
        "a non-zero size is an open position"
    );
    // Numbers on the wire as strings or numbers alike.
    assert_eq!(
        read(vec![json!({"symbol": "BTCUSDT", "leverage": 5, "size": 0, "positionIdx": "0"})]),
        Ok(HeldLeverage { held: 5.0, position_open: false })
    );
    // None: a flat symbol answered no row, or only another symbol's.
    let no_row = RefusalBybitLeverage::NoPositionRow { symbol: "BTCUSDT".into() };
    assert_eq!(read(vec![]), Err(no_row.clone()));
    assert_eq!(read(vec![row("ETHUSDT", "10", "0", 0)]), Err(no_row));
    // Hedge mode: two rows, or one that is positionIdx 1.
    let hedge = read(vec![row("BTCUSDT", "10", "0", 1), row("BTCUSDT", "10", "0", 2)]);
    assert_eq!(hedge, Err(RefusalBybitLeverage::HedgeRows { rows: 2, symbol: "BTCUSDT".into() }));
    assert_eq!(
        read(vec![row("BTCUSDT", "10", "0", 1)]),
        Err(RefusalBybitLeverage::HedgeIndex { index: 1.0 })
    );
    // Portfolio margin answers an empty leverage; a non-figure and a sub-1 figure are no leverage.
    for bad in ["", "abc", "0", "0.5"] {
        let why = read(vec![row("BTCUSDT", bad, "0", 0)]);
        assert_eq!(why, Err(RefusalBybitLeverage::NoUsableLeverage), "{bad:?}");
    }
    assert_eq!(parse_position(&json!({}), "BTCUSDT"), Err(RefusalBybitLeverage::NoPositionList));
    // A symbol held isolated on a classic REGULAR_MARGIN account (`tradeMode` 1, number or string) is
    // not the cross margin the engine models; cross (0) and an absent field read as today.
    for isolated in [json!(1), json!("1")] {
        let mut isolated_row = row("BTCUSDT", "10", "0", 0);
        isolated_row["tradeMode"] = isolated;
        let why = parse_position(&json!({"list": [isolated_row]}), "BTCUSDT");
        assert_eq!(why, Err(RefusalBybitLeverage::IsolatedSymbol));
    }
    let mut no_trade_mode = row("BTCUSDT", "10", "0", 0);
    no_trade_mode.as_object_mut().expect("a row").remove("tradeMode");
    assert_eq!(
        parse_position(&json!({"list": [no_trade_mode]}), "BTCUSDT"),
        Ok(HeldLeverage { held: 10.0, position_open: false })
    );
    // A size that is missing or no figure is NOT read as flat: the open-position guard fails closed.
    for no_size in [
        json!({"symbol": "BTCUSDT", "leverage": "10", "positionIdx": 0}),
        json!({"symbol": "BTCUSDT", "leverage": "10", "positionIdx": 0, "size": "n/a"}),
    ] {
        let why = parse_position(&json!({"list": [no_size]}), "BTCUSDT").unwrap_err();
        assert_eq!(why.id(), RefusalBybitLeverageId::NoUsableSize, "{why}");
    }
}

#[test]
fn the_maximum_is_the_instrument_rows_and_a_non_linear_row_is_refused() {
    assert_eq!(
        parse_max_leverage(&instruments("LinearPerpetual", "100.00"), "BTCUSDT"),
        Ok(Some(100.0))
    );
    let mut no_filter = instruments("LinearPerpetual", "100.00");
    no_filter["result"]["list"][0].as_object_mut().expect("a row").remove("leverageFilter");
    assert_eq!(parse_max_leverage(&no_filter, "BTCUSDT"), Ok(None), "unknown, not zero");
    let inverse = parse_max_leverage(&instruments("InversePerpetual", "50.00"), "BTCUSDT");
    assert_eq!(
        inverse,
        Err(RefusalBybitLeverage::NotLinearPerpetual {
            symbol: "BTCUSDT".into(),
            kind: "InversePerpetual".into()
        })
    );
    assert_eq!(
        parse_max_leverage(&instruments("LinearPerpetual", "100"), "XRPUSDT"),
        Err(RefusalBybitLeverage::NotListed { symbol: "XRPUSDT".into() })
    );
}

#[test]
fn a_clean_account_passes_the_probe_with_reads_only() {
    let (wire, log) = RestTransportScript::new();
    let wire = wire
        .says(INFO, account_info("REGULAR_MARGIN"))
        .says(LIST, positions(vec![row("BTCUSDT", "2", "0", 0)]))
        .says(INSTR, instruments("LinearPerpetual", "100.00"));
    assert_eq!(probe(&reader(wire), 10.0), Ok(()));
    let log = log.borrow();
    assert!(log.iter().all(|c| c.method == "GET"), "the probe wrote: {log:?}");
    assert!(log.iter().all(|c| !c.path.contains("set-leverage")), "{log:?}");
    let paths: Vec<&str> = log.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, [INFO, LIST, INSTR], "exactly the three reads, in order");
}

#[test]
fn each_refusal_reason_is_said_and_nothing_is_written() {
    let cases: Vec<(&str, RestTransportScript, f64, &str)> = vec![
        (
            "isolated account",
            RestTransportScript::new().0.says(INFO, account_info("ISOLATED_MARGIN")),
            10.0,
            "isolated margin",
        ),
        (
            "portfolio margin",
            RestTransportScript::new().0.says(INFO, account_info("PORTFOLIO_MARGIN")),
            10.0,
            "portfolio margin",
        ),
        (
            "hedge mode",
            RestTransportScript::new().0.says(INFO, account_info("REGULAR_MARGIN")).says(
                LIST,
                positions(vec![row("BTCUSDT", "2", "0", 1), row("BTCUSDT", "2", "0", 2)]),
            ),
            10.0,
            "hedge mode",
        ),
        (
            "an empty position list",
            RestTransportScript::new()
                .0
                .says(INFO, account_info("REGULAR_MARGIN"))
                .says(LIST, positions(vec![])),
            10.0,
            "no position row",
        ),
        (
            "a figure above the instrument's maximum",
            clean("2"),
            125.0,
            "above the venue's maximum of 100x",
        ),
        (
            "an open position at another leverage",
            RestTransportScript::new()
                .0
                .says(INFO, account_info("REGULAR_MARGIN"))
                .says(LIST, positions(vec![row("BTCUSDT", "3", "0.5", 0)]))
                .says(INSTR, instruments("LinearPerpetual", "100.00")),
            10.0,
            "open position is held at 3x",
        ),
    ];
    for (what, wire, figure, expect) in cases {
        let log = Rc::clone(&wire.log);
        let why = probe(&reader(wire), figure).unwrap_err();
        assert!(why.contains(expect), "{what}: {why}");
        assert!(log.borrow().iter().all(|c| c.method == "GET"), "{what}: wrote");
    }
    // The same open position, but already at the figure: a no-op, not a refusal.
    let wire = RestTransportScript::new()
        .0
        .says(INFO, account_info("REGULAR_MARGIN"))
        .says(LIST, positions(vec![row("BTCUSDT", "10", "0.5", 0)]))
        .says(INSTR, instruments("LinearPerpetual", "100.00"));
    assert_eq!(probe(&reader(wire), 10.0), Ok(()));
}

#[test]
fn held_equal_to_the_figure_is_a_no_op_with_no_sleep() {
    let (wire, log) = RestTransportScript::new();
    let wire = wire
        .says(INFO, account_info("REGULAR_MARGIN"))
        .says(LIST, positions(vec![row("BTCUSDT", "10", "0", 0)]))
        .says(INSTR, instruments("LinearPerpetual", "100.00"));
    let mut slept = Vec::new();
    assert_eq!(confirm(&reader(wire), 10.0, |d| slept.push(d)), Ok(10.0));
    assert!(slept.is_empty(), "stated equals current: nothing to wait for");
    assert!(log.borrow().iter().all(|c| c.method == "GET"), "no write from the lane");
}

#[test]
fn the_poll_converges_when_the_write_lands_and_never_assumes_when_it_does_not() {
    // The probe's read and the first poll see the old 2x; the second poll sees the write.
    let (wire, _) = RestTransportScript::new();
    let wire = wire
        .says(INFO, account_info("REGULAR_MARGIN"))
        .says(INSTR, instruments("LinearPerpetual", "100.00"))
        .says(LIST, positions(vec![row("BTCUSDT", "2", "0", 0)]))
        .says(LIST, positions(vec![row("BTCUSDT", "2", "0", 0)]))
        .says(LIST, positions(vec![row("BTCUSDT", "10", "0", 0)]));
    let mut slept: Vec<Duration> = Vec::new();
    assert_eq!(confirm(&reader(wire), 10.0, |d| slept.push(d)), Ok(10.0));
    assert_eq!(slept, [Duration::from_millis(250)]);

    // A read-only key: the bridge's write was refused, the venue keeps 2x, the poll ends in an error.
    let mut slept: Vec<Duration> = Vec::new();
    let why = confirm(&reader(clean("2")), 10.0, |d| slept.push(d)).unwrap_err();
    assert!(why.contains("still holds 2x"), "{why}");
    assert_eq!(slept.iter().sum::<Duration>(), Duration::from_millis(5000));
}

#[test]
fn an_unreadable_venue_confirms_nothing_and_leaks_no_key() {
    let denied =
        VenueApiError { code: 10003, msg: "API key is invalid.".to_string(), http_status: None };
    let wire = RestTransportScript::new().0.then(INFO, Err(denied));
    let why = probe(&reader(wire), 10.0).unwrap_err();
    assert!(
        why.contains(
            "bybit GET /v5/account/info: venue error 10003, message \"API key is invalid.\""
        ),
        "{why}"
    );
    // A `retCode` envelope error is read too.
    let wire = RestTransportScript::new().0.says(
        INFO,
        json!({"retCode": 10002, "retMsg": "timestamp out of range", "result": {}, "time": 1}),
    );
    let why = probe(&reader(wire), 10.0).unwrap_err();
    assert!(why.contains("10002"), "{why}");
    // The credentials are only ever in the signer; their characters are not in any sentence above.
    // secret-absent: the signer's planted key `k` and secret `s`
    assert!(!why.contains("\"k\"") && !why.contains("\"s\""), "{why}");
}
