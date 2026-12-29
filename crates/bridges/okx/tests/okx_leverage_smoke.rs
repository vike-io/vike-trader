//! LIVE DEMO smokes for okx's per-account leverage (decision 0182): the READ half
//! (`crates/bridges/okx/src/account/leverage.rs`'s `leverage_reader`) and the WRITE-AND-READ-BACK round trip
//! through the bridge's one existing writer (`crates/bridges/okx/src/execution/rest/mod.rs`'s `VenueRestOkx`, whose
//! `set_leverage` posts `mgnMode: cross` and which the exec thread fires at every start). Neither places
//! an order.
//!
//!     cargo test -p vike-okx --test integration -- --ignored --nocapture okx_leverage_smoke::
//!
//! HAND-RUN ONLY: no workflow lists this file. Only `account/config`'s `uid`, `mainUid`, `perm` and
//! `posMode` had ever been measured on the demo host; `acctLv`, `leverage-info` and a flat symbol's
//! `positions` answer were the venue's documented shapes. These are the drill that was owed.
//!
//! * `okx_leverage_read_smoke` — READ-ONLY. Asks the four GETs the reader makes (`account/config`,
//!   `leverage-info`, `positions`, the public `instruments`) and PRINTS each answer through
//!   `vike_bridge_core::capture::capture_frame` (identity keys redacted, structure verbatim: the form a
//!   committed fixture takes; the key's `label` and `ip` are blanked here too), then the verdicts of the
//!   pure parsers, then asserts the production reader answers exactly what the parsers do and that the
//!   account is one the feature accepts (`acctLv` 2 or 3, net positions, cross, a published maximum).
//!   READ THE PRINTED BODY BEFORE PASTING IT ANYWHERE: the sanitizer is an enumeration of keys.
//! * `okx_leverage_write_read_back_smoke` — WRITES the demo account's cross leverage for `SYMBOL`, once,
//!   and puts it back. It reads the prior figure, writes a small different one through
//!   `VenueRestOkx::set_leverage`, polls the reader until the venue holds it (`confirm`, the lane's own
//!   poll), then writes the PRIOR figure and reads that back. The restore is armed BEFORE the write and
//!   also runs from a drop guard, so a panic in between still puts the figure back. It refuses
//!   (self-skips) while the account holds an open position on `SYMBOL`. ⚠ If a daemon runs this account,
//!   `SYMBOL`'s cross leverage is the smoke's for a few seconds; the daemon's exec thread writes only at
//!   its own start.
//!
//! Double-gated like every `*_smoke.rs` here: the store's default DEMO account (`TIER`, resolved through
//! `vike_secrets::smoke_directory`, self-skipping with a `SKIP:` warn when its key trio is absent) and the
//! `x-simulated-trading: 1` header, which is the ONLY thing separating demo from mainnet on this venue
//! (one host); `demo_transport` asserts it on every transport this file builds.
//!
//! The production reader is asked by the USER name [`SYMBOL`] (decision 0290, over the held kept list); the raw GETs,
//! the pure parsers and the writer sign the instId [`INST_ID`].

use serde_json::{Value, json};
use vike_bridge_core::capture::capture_frame;
use vike_bridge_core::leverage_read::{HeldLeverage, LeverageReader};
use vike_bridge_core::smoke::leverage_write_read_back;
use vike_bridge_core::transport::json::{RestTransportJson, RestTransportJsonUreq};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{AccountTier, SymbolProperties, now_ms};
use vike_okx::account::identity::PATH_ACCOUNT_CONFIG;
use vike_okx::account::leverage::{
    PATH_LEVERAGE_INFO, check_account_config, leverage_reader, parse_leverage_info,
    parse_max_leverage, parse_open_position,
};
use vike_okx::execution::rest::{PATH_INSTRUMENTS, PATH_POSITIONS, VenueRestOkx};
use vike_okx::refusals::RefusalOkxLeverage;
use vike_okx::signer::OkxV5Signer;
use vike_okx::test_support::demo_net;
use vike_okx::transport::client::rest_transport;
use vike_okx::transport::client::unwrap_okx;
use vike_secrets::credentials::{Credentials, api_credentials};
use vike_venues::venue_urls::VenueUrls;

/// The venue's instId: what the raw GETs, the pure parsers and the writer sign.
const INST_ID: &str = "BTC-USDT-SWAP";
/// The USER name of [`INST_ID`] (decision 0290): what the production reader is asked by.
const SYMBOL: &str = "BTCUSDT.P";
/// The only tier this file resolves an account at.
const TIER: AccountTier = AccountTier::Demo;

/// The guard's first key, checked before any request; the second is [`demo_transport`].
fn assert_demo_only() {
    assert_eq!(TIER, AccountTier::Demo, "a leverage smoke resolves the DEMO account only");
}

/// A transport that sends `x-simulated-trading: 1` (demo), rate-gated like the neighbouring smokes. The
/// header is the demo switch on this venue, so its absence is refused here.
fn demo_transport() -> RestTransportJsonUreq {
    let transport =
        rest_transport(true).with_rate_gate(vike_okx::transport::ratelimit::rest_rate_gate());
    assert_eq!(
        transport.network(),
        vike_model::VenueNetwork::Testnet,
        "the demo header is not set: this would be MAINNET"
    );
    transport
}

/// Print one answer the way a fixture would hold it: sanitized, and with what was redacted listed.
/// `extra` names further keys to blank (a key's label and whitelisted ip identify the box, not the
/// account).
fn show(what: &str, raw: &Value, extra: &[&str]) {
    let mut s = capture_frame("okx", what, raw);
    blank(&mut s.frame, extra);
    println!(
        "\n=== {what}: sanitized answer (read it before pasting: an unrecognised key prints in the clear) ===\nredacted: {:?} + blanked {extra:?}\n{}",
        s.redacted_paths,
        serde_json::to_string_pretty(&s.frame).unwrap_or_default()
    );
}

/// Replace the value under every key in `keys` (any depth) with a fixed placeholder.
fn blank(v: &mut Value, keys: &[&str]) {
    match v {
        Value::Object(map) => {
            for (k, child) in map.iter_mut() {
                if keys.contains(&k.as_str()) {
                    *child = json!("[blanked]");
                } else {
                    blank(child, keys);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|i| blank(i, keys)),
        _ => {}
    }
}

fn rest_at(creds: &Credentials, leverage: f64) -> VenueRestOkx<RestTransportJsonUreq> {
    VenueRestOkx {
        signer: OkxV5Signer::new(creds, now_ms),
        transport: demo_transport(),
        base_url: demo_net().rest,
        symbol: INST_ID.to_string(),
        properties: SymbolProperties::default(),
        ct_val: 1.0, // unused by set_leverage
        leverage,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

#[test]
#[ignore = "network + demo creds — run manually (see module doc)"]
fn okx_leverage_read_smoke() {
    vike_log::test_init();
    vike_okx::instrument::kept_list_for_tests();
    assert_demo_only();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("okx", &AccountLabel::Default, TIER);
    let Some(creds) = api_credentials(&account, "okx") else {
        tracing::warn!(target: "vike_okx", "SKIP: OKX_DEMO creds absent");
        return;
    };

    let transport = demo_transport();
    let signer = OkxV5Signer::new(&creds, now_ms);
    let base = demo_net().rest;
    let get = |what: &str, path: &str, params: &[(&str, Value)], extra: &[&str]| {
        let raw = transport
            .signed(&base, path, "GET", params, &signer)
            .unwrap_or_else(|e| panic!("GET {path} failed: {e}"));
        show(what, &raw, extra);
        unwrap_okx(raw).unwrap_or_else(|e| panic!("GET {path} answered an error: {e}"))
    };
    let config = get("account-config", PATH_ACCOUNT_CONFIG, &[], &["label", "ip"]);
    let leverage_info = get(
        "leverage-info",
        PATH_LEVERAGE_INFO,
        &[("mgnMode", json!("cross")), ("instId", json!(INST_ID))],
        &[],
    );
    let positions = get(
        "positions",
        PATH_POSITIONS,
        &[("instType", json!("SWAP")), ("instId", json!(INST_ID))],
        &[],
    );
    let instruments = {
        let raw = transport
            .public(
                &base,
                PATH_INSTRUMENTS,
                &[("instType", "SWAP".into()), ("instId", INST_ID.into())],
            )
            .expect("public instruments");
        show("instruments", &raw, &[]);
        unwrap_okx(raw).expect("instruments data")
    };

    let mode = config.get(0).ok_or(RefusalOkxLeverage::ConfigNoRow).and_then(check_account_config);
    let leverage = parse_leverage_info(&leverage_info, INST_ID);
    let open = parse_open_position(&positions, INST_ID);
    let max = parse_max_leverage(&instruments, INST_ID);
    println!(
        "\n=== VERDICTS ({SYMBOL}, DEMO) ===\naccount mode : {mode:?}\nlever (cross): {leverage:?}\nposition open: {open:?}\nvenue max    : {max:?}\n"
    );

    // The production reader, over its own transport, must answer what the parsers did over this one.
    let reader = leverage_reader(&account, &VenueUrls::seed("okx"), TIER, SYMBOL)
        .expect("an okx reader for the account");
    // The reader hands the lane the parsers' refusals as their text (`LeverageReader`'s `String`).
    assert_eq!(
        reader.check_account(),
        mode.clone().map_err(String::from),
        "reader and parser disagree on the account mode"
    );
    assert_eq!(
        reader.venue_max(),
        max.clone().map_err(String::from),
        "reader and parser disagree on the maximum"
    );
    let parsed = leverage
        .clone()
        .and_then(|held| open.clone().map(|position_open| HeldLeverage { held, position_open }));
    assert_eq!(
        reader.held(),
        parsed.map_err(String::from),
        "reader and parsers disagree on what is held"
    );

    assert_eq!(
        mode,
        Ok(()),
        "the demo account is not one this feature accepts (see the body above)"
    );
    let lever =
        leverage.expect("the leverage row is not one this reader accepts (see the body above)");
    assert!(lever >= 1.0);
    open.expect("the positions answer is not one this reader accepts (see the body above)");
    assert!(matches!(max, Ok(Some(m)) if m >= 1.0), "no usable instrument maximum: {max:?}");
    tracing::info!(target: "vike_okx", "okx leverage read smoke green: account mode, lever, positions and maximum all read live");
}

#[test]
#[ignore = "network + demo creds + WRITES the demo leverage, then restores it — run manually (see module doc)"]
fn okx_leverage_write_read_back_smoke() {
    vike_log::test_init();
    vike_okx::instrument::kept_list_for_tests();
    assert_demo_only();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("okx", &AccountLabel::Default, TIER);
    let Some(creds) = api_credentials(&account, "okx") else {
        tracing::warn!(target: "vike_okx", "SKIP: OKX_DEMO creds absent");
        return;
    };

    let reader = leverage_reader(&account, &VenueUrls::seed("okx"), TIER, SYMBOL)
        .expect("an okx reader for the account");
    let write = |figure| rest_at(&creds, figure).set_leverage();
    match leverage_write_read_back(&reader, SYMBOL, "DEMO, cross", "cross leverage", write) {
        Ok((prior, target)) => {
            tracing::info!(target: "vike_okx", "okx leverage write/read-back smoke green: {prior}x -> {target}x -> {prior}x")
        }
        Err(skip) => tracing::warn!(target: "vike_okx", "SKIP: {skip}"),
    }
}
