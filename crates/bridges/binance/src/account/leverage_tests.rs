//! binance's leverage READ over a scripted signed transport (decision 0182): no venue network.
//!
//! ⚠ The fixtures are the venue's DOCUMENTED shapes; a capture replaces them in the live demo drill.
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`one_both_cross_row_is_read_and_every_other_shape_refused`] | a hedge or isolated account, or a missing row, read as a number |
//! | [`the_bracket_maximum_is_optional_and_never_refuses`] | an unreadable bracket stopping a start it was never required for |
//! | [`a_spot_symbol_has_no_leverage_to_read`] | a spot engine asked to hold a futures leverage |
//! | [`a_clean_account_passes_the_probe_with_reads_only`] | the probe writing, or reading more than it says |
//! | [`each_refusal_reason_is_said_and_nothing_is_written`] | a refused account half-applied |
//! | [`held_equal_to_the_figure_is_a_no_op_with_no_sleep`] | an extra wait when stated equals current |
//! | [`the_poll_converges_when_the_write_lands_and_never_assumes_when_it_does_not`] | "assume it worked", and a rejected over-maximum figure going unseen |
//! | [`an_unreadable_venue_confirms_nothing`] | a transport failure (a portfolio-margin account answers /fapi with an error) read as a confirmation |

use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use vike_bridge_core::leverage_read::{confirm, probe};
use vike_bridge_core::scripted_rest::RestTransportScript;
use vike_bridge_core::transport::VenueApiError;
use vike_secrets::credentials::Credentials;

use super::*;

/// The scripted binance transport: a path with nothing scripted answers a venue error (`-2014`), as
/// the real bracket does for a key that cannot read it.
fn scripted() -> RestTransportScript {
    let unreadable = VenueApiError {
        code: -2014,
        msg: "API-key format invalid.".to_string(),
        http_status: None,
    };
    RestTransportScript::new().0.unscripted(unreadable)
}

fn reader(
    wire: RestTransportScript,
) -> LeverageReaderBinance<BinanceHmacSigner, RestTransportScript> {
    let creds = Credentials {
        api_key: "k".to_string().into(),
        api_secret: "s".to_string().into(),
        passphrase: None,
    };
    LeverageReaderBinance::new(
        BinanceHmacSigner::new(&creds, || 0),
        wire,
        "https://fapi.test",
        "BTCUSDT",
    )
}

fn row(symbol: &str, leverage: &str, amt: &str, side: &str, margin: &str) -> Value {
    json!({
        "symbol": symbol, "positionAmt": amt, "entryPrice": "0.0", "leverage": leverage,
        "marginType": margin, "positionSide": side, "isolatedMargin": "0.00000000",
        "updateTime": 0
    })
}

fn flat(leverage: &str) -> Value {
    json!([row("BTCUSDT", leverage, "0.000", "BOTH", "cross")])
}

fn bracket(max: u32) -> Value {
    json!([{"symbol": "BTCUSDT", "notionalCoef": 1.0, "brackets": [
        {"bracket": 1, "initialLeverage": max, "notionalCap": 50000, "notionalFloor": 0},
        {"bracket": 2, "initialLeverage": max / 2, "notionalCap": 250000, "notionalFloor": 50000}
    ]}])
}

const RISK: &str = "/fapi/v2/positionRisk";
const BRACKET: &str = "/fapi/v1/leverageBracket";

/// A clean account: cross, one-way, flat at `held`, a 125x symbol.
fn clean(held: &str) -> RestTransportScript {
    scripted().says(RISK, flat(held)).says(BRACKET, bracket(125))
}

#[test]
fn one_both_cross_row_is_read_and_every_other_shape_refused() {
    let read = |body: Value| parse_position_risk(&body, "BTCUSDT");
    assert_eq!(read(flat("10")), Ok(HeldLeverage { held: 10.0, position_open: false }));
    assert_eq!(
        read(json!([row("BTCUSDT", "5", "-0.010", "BOTH", "cross")])),
        Ok(HeldLeverage { held: 5.0, position_open: true }),
        "a short is signed"
    );
    // Case-insensitive margin word, numbers as numbers.
    assert_eq!(
        read(
            json!([{"symbol": "BTCUSDT", "positionAmt": 0, "leverage": 3, "marginType": "CROSS"}])
        ),
        Ok(HeldLeverage { held: 3.0, position_open: false })
    );
    assert_eq!(read(json!([])), Err(RefusalBinanceLeverage::NoRow { symbol: "BTCUSDT".into() }));
    assert!(read(json!([row("ETHUSDT", "10", "0", "BOTH", "cross")])).is_err());
    // Hedge mode: LONG and SHORT rows, or one row that is a side.
    let hedge = read(json!([
        row("BTCUSDT", "10", "0", "LONG", "cross"),
        row("BTCUSDT", "10", "0", "SHORT", "cross")
    ]))
    .unwrap_err();
    assert_eq!(hedge, RefusalBinanceLeverage::HedgeRows { count: 2, symbol: "BTCUSDT".into() });
    assert_eq!(
        read(json!([row("BTCUSDT", "10", "0", "LONG", "cross")])),
        Err(RefusalBinanceLeverage::HedgeSide)
    );
    // Isolated, or no margin word at all.
    let isolated = read(json!([row("BTCUSDT", "10", "0", "BOTH", "isolated")])).unwrap_err();
    assert_eq!(isolated, RefusalBinanceLeverage::NotCross { mode: "isolated".into() });
    assert_eq!(
        read(json!([{"symbol": "BTCUSDT", "leverage": "10", "positionAmt": "0"}])),
        Err(RefusalBinanceLeverage::NoMarginType)
    );
    // A leverage that is no figure.
    for bad in ["", "abc", "0", "0.5"] {
        assert_eq!(
            read(json!([row("BTCUSDT", bad, "0", "BOTH", "cross")])),
            Err(RefusalBinanceLeverage::NoLeverage),
            "{bad:?}"
        );
    }
    assert_eq!(
        read(json!({"code": -2015, "msg": "Invalid API-key"})),
        Err(RefusalBinanceLeverage::NoArray),
        "an object is no array"
    );
    // An amount that is missing or no figure is NOT read as flat: the open-position guard fails closed.
    let no_amount = json!([{"symbol": "BTCUSDT", "leverage": "10", "marginType": "cross"}]);
    assert_eq!(read(no_amount), Err(RefusalBinanceLeverage::NoPositionAmt));
}

#[test]
fn the_bracket_maximum_is_optional_and_never_refuses() {
    assert_eq!(parse_bracket_max(&bracket(125), "BTCUSDT"), Some(125.0), "tier 0 is the highest");
    // The single-object shape older docs show.
    let single = bracket(50)[0].clone();
    assert_eq!(parse_bracket_max(&single, "BTCUSDT"), Some(50.0));
    // Anything else is "unknown".
    assert_eq!(parse_bracket_max(&bracket(125), "ETHUSDT"), None);
    assert_eq!(parse_bracket_max(&json!([]), "BTCUSDT"), None);
    assert_eq!(parse_bracket_max(&json!({"code": -2014}), "BTCUSDT"), None);
    assert_eq!(parse_bracket_max(&json!("x"), "BTCUSDT"), None);
    // The reader: an unreadable bracket is `Ok(None)`, not an error.
    let unreadable = scripted().says(RISK, flat("2"));
    assert_eq!(reader(unreadable).venue_max(), Ok(None));
    assert_eq!(probe(&reader(scripted().says(RISK, flat("2"))), 125.0), Ok(()));
}

#[test]
fn a_spot_symbol_has_no_leverage_to_read() {
    crate::instrument::names::kept_list_for_tests();
    use vike_secrets::account_credentials::{AccountCredentials, CredentialFields};
    let fields = CredentialFields::from_pairs([("API_KEY", "k"), ("API_SECRET", "s")]);
    let creds = AccountCredentials::new(Some(1), Some(&fields), None);
    let urls = vike_venues::venue_urls::VenueUrls::seed("binance");
    let spot = leverage_reader(&creds, &urls, AccountTier::Demo, "BTCUSDT").err().expect("refused");
    assert_eq!(spot, RefusalBinanceLeverage::SpotSymbol { symbol: "BTCUSDT".into() }.to_string());
    assert!(leverage_reader(&creds, &urls, AccountTier::Demo, "BTCUSDT.P").is_ok());
    let none = AccountCredentials::none();
    let why = leverage_reader(&none, &urls, AccountTier::Demo, "BTCUSDT.P").err().expect("refused");
    assert_eq!(why, RefusalBinanceAccount::NoKeyPair.to_string());
    // No address row: refused in the lookup's words, nothing built.
    let empty = vike_venues::venue_urls::VenueUrls::default();
    let why =
        leverage_reader(&creds, &empty, AccountTier::Demo, "BTCUSDT.P").err().expect("no row");
    assert!(why.contains("no address row"), "{why}");
}

/// **The reader confirms on the network the write went to**: `live` is the MAINNET futures origin and
/// `demo` the demo one, never the reverse (the owner opened binance's `live` tier, 2026-10-19). Both come
/// from the order clients' own lookup (`crate::execution`'s `BinanceUrls::resolve`), so a leverage that was
/// posted to one network can never be "confirmed" by reading the other.
#[test]
fn the_reader_reads_the_network_of_its_tier() {
    crate::instrument::names::kept_list_for_tests();
    use vike_secrets::account_credentials::{AccountCredentials, CredentialFields};
    let fields = CredentialFields::from_pairs([("API_KEY", "k"), ("API_SECRET", "s")]);
    let creds = AccountCredentials::new(Some(1), Some(&fields), None);
    let urls = vike_venues::venue_urls::VenueUrls::seed("binance");
    let base = |tier| leverage_reader(&creds, &urls, tier, "BTCUSDT.P").expect("built").base_url;
    let own = |tier| BinanceUrls::resolve(&urls, tier).expect("the seed").fapi_rest;
    assert_eq!(base(AccountTier::Live), own(AccountTier::Live));
    assert_eq!(base(AccountTier::Demo), own(AccountTier::Demo));
    assert_eq!(base(AccountTier::Paper), own(AccountTier::Demo), "only `live` is mainnet");
    assert_ne!(base(AccountTier::Live), base(AccountTier::Demo));
}

#[test]
fn a_clean_account_passes_the_probe_with_reads_only() {
    let wire = clean("2");
    let log = Rc::clone(&wire.log);
    assert_eq!(probe(&reader(wire), 10.0), Ok(()));
    let log = log.borrow();
    assert!(log.iter().all(|c| c.method == "GET"), "the probe wrote: {log:?}");
    assert!(
        log.iter().all(|c| !c.path.contains("/leverage") || c.path.contains("Bracket")),
        "{log:?}"
    );
    let paths: Vec<&str> = log.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, [RISK, RISK, BRACKET], "mode, held, then the optional maximum");
    assert!(
        log.iter().all(|c| c.params == [("symbol".to_string(), "BTCUSDT".to_string())]),
        "every read names the exchange symbol: {log:?}"
    );
}

#[test]
fn each_refusal_reason_is_said_and_nothing_is_written() {
    // The account's own refusals, which the probe hands on as they are.
    let refused: Vec<(&str, RestTransportScript, RefusalBinanceLeverage)> = vec![
        (
            "isolated margin",
            scripted().says(RISK, json!([row("BTCUSDT", "10", "0", "BOTH", "isolated")])),
            RefusalBinanceLeverage::NotCross { mode: "isolated".into() },
        ),
        (
            "hedge mode",
            scripted().says(
                RISK,
                json!([
                    row("BTCUSDT", "10", "0", "LONG", "cross"),
                    row("BTCUSDT", "10", "0", "SHORT", "cross")
                ]),
            ),
            RefusalBinanceLeverage::HedgeRows { count: 2, symbol: "BTCUSDT".into() },
        ),
        (
            "an empty answer",
            scripted().says(RISK, json!([])),
            RefusalBinanceLeverage::NoRow { symbol: "BTCUSDT".into() },
        ),
    ];
    for (what, wire, refusal) in refused {
        let log = Rc::clone(&wire.log);
        assert_eq!(probe(&reader(wire), 10.0), Err(refusal.to_string()), "{what}");
        assert!(log.borrow().iter().all(|c| c.method == "GET"), "{what}: wrote");
    }
    // The probe's own refusals (`vike_bridge_core::leverage_read`'s words).
    let cases: Vec<(&str, RestTransportScript, f64, &str)> = vec![
        (
            "a figure above the bracket's maximum",
            clean("2"),
            126.0,
            "above the venue's maximum of 125x",
        ),
        (
            "an open position at another leverage",
            scripted()
                .says(RISK, json!([row("BTCUSDT", "3", "0.5", "BOTH", "cross")]))
                .says(BRACKET, bracket(125)),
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
    // The same open position, already at the figure: a no-op, not a refusal.
    let wire = scripted()
        .says(RISK, json!([row("BTCUSDT", "10", "0.5", "BOTH", "cross")]))
        .says(BRACKET, bracket(125));
    assert_eq!(probe(&reader(wire), 10.0), Ok(()));
}

#[test]
fn held_equal_to_the_figure_is_a_no_op_with_no_sleep() {
    let wire = clean("10");
    let log = Rc::clone(&wire.log);
    let mut slept = Vec::new();
    assert_eq!(confirm(&reader(wire), 10.0, |d| slept.push(d)), Ok(10.0));
    assert!(slept.is_empty(), "stated equals current: nothing to wait for");
    assert!(log.borrow().iter().all(|c| c.method == "GET"), "no write from the lane");
}

#[test]
fn the_poll_converges_when_the_write_lands_and_never_assumes_when_it_does_not() {
    // mode read, held read and the first poll see 2x; the next poll sees the write.
    let wire = scripted()
        .says(RISK, flat("2"))
        .says(RISK, flat("2"))
        .says(RISK, flat("2"))
        .says(RISK, flat("10"))
        .says(BRACKET, bracket(125));
    let mut slept: Vec<Duration> = Vec::new();
    assert_eq!(confirm(&reader(wire), 10.0, |d| slept.push(d)), Ok(10.0));
    assert_eq!(slept, [Duration::from_millis(250)]);

    // No bracket is readable and the venue rejected an over-maximum figure at the start (the exec
    // thread only warns): the account keeps 2x and the poll says so after its whole schedule.
    let mut slept: Vec<Duration> = Vec::new();
    let unbracketed = scripted().says(RISK, flat("2"));
    let why = confirm(&reader(unbracketed), 126.0, |d| slept.push(d)).unwrap_err();
    assert!(why.contains("still holds 2x") && why.contains("126x"), "{why}");
    assert_eq!(slept.iter().sum::<Duration>(), Duration::from_millis(5000));
}

#[test]
fn an_unreadable_venue_confirms_nothing() {
    // A portfolio-margin account answers /fapi with an error.
    let pm = VenueApiError {
        code: -2015,
        msg: "Invalid API-key, IP, or permissions for action".to_string(),
        http_status: None,
    };
    let why = probe(&reader(scripted().then(RISK, Err(pm.clone()))), 10.0).unwrap_err();
    assert_eq!(why, RefusalBinanceLeverage::Unread { what: "positionRisk", why: pm }.to_string());
    // An unscripted path (the bracket) is `-2014` and does not stop a clean probe.
    assert_eq!(probe(&reader(scripted().says(RISK, flat("2"))), 10.0), Ok(()));
}
