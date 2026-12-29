//! Offline pins for `crate::account::modes`: every branch of the start probe over a scripted OKX that
//! RECORDS each request. The recording is the point: "no write when the account is not flat" and "one
//! write, then a read back" are claims about the request list, and only the list can check them.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};
use vike_bridge_core::transport::VenueApiError;

use super::*;
use crate::test_support::signer;
use vike_bridge_core::signer::SignerJson;
use vike_bridge_core::transport::json::RestTransportJson;

const CONFIG: &str = "GET /api/v5/account/config";
const POSITIONS: &str = "GET /api/v5/account/positions";
const ORDERS: &str = "GET /api/v5/trade/orders-pending";
const STOPS: &str = "GET /api/v5/trade/orders-algo-pending";
const WRITE: &str = "POST /api/v5/account/set-position-mode";

type Answer = Result<Value, VenueApiError>;

/// Answers per `"METHOD path"`, in order; the last answer repeats. A request nobody scripted panics:
/// the probe must not make a call the test did not expect.
struct Venue {
    script: HashMap<&'static str, Vec<Answer>>,
    seen: Mutex<HashMap<&'static str, usize>>,
    calls: Mutex<Vec<(String, Value)>>,
    /// Whether this venue plays the SIMULATED network (the `x-simulated-trading` header): `true` for every
    /// test but the ones that play the real one.
    simulated: bool,
}

fn envelope(rows: Value) -> Answer {
    Ok(json!({"code": "0", "msg": "", "data": rows}))
}

fn refusal(code: &str, msg: &str) -> Answer {
    Ok(json!({"code": code, "msg": msg, "data": []}))
}

fn config(pos_mode: &str, level: &str) -> Answer {
    envelope(json!([{"posMode": pos_mode, "acctLv": level, "uid": "1", "mainUid": "1"}]))
}

impl Venue {
    fn new(script: Vec<(&'static str, Vec<Answer>)>) -> Self {
        Venue {
            script: script.into_iter().collect(),
            seen: Mutex::new(HashMap::new()),
            calls: Mutex::new(Vec::new()),
            simulated: true,
        }
    }

    /// This venue as the REAL network (no simulated-trading header).
    fn real(mut self) -> Self {
        self.simulated = false;
        self
    }

    /// A flat net account: the answers every read gives when nothing is open.
    fn flat(config_answers: Vec<Answer>) -> Vec<(&'static str, Vec<Answer>)> {
        vec![
            (CONFIG, config_answers),
            (POSITIONS, vec![envelope(json!([]))]),
            (ORDERS, vec![envelope(json!([]))]),
            (STOPS, vec![envelope(json!([]))]),
        ]
    }

    fn answer(&self, method: &str, path: &str, params: &[(&str, Value)]) -> Answer {
        let key = format!("{method} {path}");
        let params: serde_json::Map<String, Value> =
            params.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
        self.calls.lock().unwrap().push((key.clone(), Value::Object(params)));
        let (name, answers) = self
            .script
            .get_key_value(key.as_str())
            .unwrap_or_else(|| panic!("the probe made a request nobody scripted: {key}"));
        let mut seen = self.seen.lock().unwrap();
        let n = seen.entry(*name).or_insert(0);
        let answer = answers[(*n).min(answers.len() - 1)].clone();
        *n += 1;
        answer
    }

    fn requests(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|(k, _)| k.clone()).collect()
    }

    fn params_of(&self, key: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, p)| p.clone())
            .collect()
    }

    fn count(&self, key: &str) -> usize {
        self.requests().iter().filter(|k| *k == key).count()
    }
}

impl RestTransportJson for Venue {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        _signer: &dyn SignerJson,
    ) -> Answer {
        self.answer(method, path, params)
    }

    fn public(&self, _base: &str, path: &str, _params: &[(&str, String)]) -> Answer {
        panic!("the modes probe is SIGNED only: a public call to {path} is a wrong endpoint");
    }

    fn network(&self) -> VenueNetwork {
        if self.simulated { VenueNetwork::Testnet } else { VenueNetwork::Mainnet }
    }
}

/// The probe with okx's row CLOSED for `trailing` (stated, so a flip of the row moves none of these pins):
/// exactly the reads it made before the trailing order existed. [`settle_trailing`] is the open side.
fn settle(venue: &Venue) -> ModesReport {
    settle_modes_with(venue, &signer(), "https://example.invalid", false)
}

/// The probe with okx's row listing `trailing`: the flat check reads the resting trailing orders too.
fn settle_trailing(venue: &Venue) -> ModesReport {
    settle_modes_with(venue, &signer(), "https://example.invalid", true)
}

/// Row open: a flat long/short account is read FOUR ways, the fourth the trailing orders
/// (`ordType=move_order_stop` on the stops' path), then switched as before.
#[test]
fn with_trailing_listed_the_flat_check_reads_the_trailing_orders_too() {
    let venue = Venue::new({
        let mut script = Venue::flat(vec![config("long_short_mode", "3"), config("net_mode", "3")]);
        script.push((WRITE, vec![envelope(json!([{"posMode": "net_mode"}]))]));
        script
    });
    assert_eq!(settle_trailing(&venue).position, ModeHealOutcome::Switched);
    assert_eq!(venue.requests(), vec![CONFIG, POSITIONS, ORDERS, STOPS, STOPS, WRITE, CONFIG]);
    assert_eq!(
        venue.params_of(STOPS),
        vec![json!({"ordType": "conditional"}), json!({"ordType": "move_order_stop"})]
    );
}

/// Row open: a resting trailing order blocks the switch and is named; a failed trailing read is not flat.
#[test]
fn with_trailing_listed_a_resting_or_unread_trailing_order_blocks_the_switch() {
    let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
    script[3] = (STOPS, vec![envelope(json!([])), envelope(json!([{"algoId": "7"}]))]);
    let venue = Venue::new(script);
    assert_eq!(settle_trailing(&venue).position, not_flat("1 resting trailing order(s)"));
    assert_eq!(venue.count(WRITE), 0);

    let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
    script[3] = (STOPS, vec![envelope(json!([])), refusal("51000", "Parameter ordType error")]);
    let venue = Venue::new(script);
    let why = unread(PATH_ORDERS_ALGO_PENDING, 51000, "Parameter ordType error");
    assert_eq!(
        settle_trailing(&venue).position,
        blocked_by(RefusalOkxModeSwitch::FlatUnread { why })
    );
    assert_eq!(venue.count(WRITE), 0, "nothing is written on an unproven flat");
}

/// The start probe's refusal of a long/short account that `blocker` kept from being switched.
fn blocked_by(blocker: RefusalOkxModeSwitch) -> ModeHealOutcome {
    ModeHealOutcome::Refused(RefusalOkxMode::LongShortBlocked { blocker }.to_string())
}

/// [`blocked_by`] an account that is not flat, holding `found`.
fn not_flat(found: &str) -> ModeHealOutcome {
    blocked_by(RefusalOkxModeSwitch::NotFlat { found: found.to_string() })
}

/// The read of `path` the venue refused with `code` and `msg`.
fn unread(path: &'static str, code: i64, msg: &str) -> Box<RefusalOkxMode> {
    let why = VenueApiError { code, msg: msg.to_string(), http_status: None }.to_string();
    Box::new(RefusalOkxMode::Unread { path, why })
}

/// `net_mode` already: ONE read, no flat check, no write.
#[test]
fn a_net_account_is_left_alone_and_costs_one_read() {
    let venue = Venue::new(Venue::flat(vec![config("net_mode", "3")]));
    assert_eq!(settle(&venue).position, ModeHealOutcome::Right);
    assert_eq!(venue.requests(), vec![CONFIG]);
}

/// The whole write: a long/short account, flat on all three reads, gets exactly ONE set-position-mode
/// carrying `net_mode`, and is read back before the word is `Healed`.
#[test]
fn a_flat_long_short_account_is_switched_to_net_and_read_back() {
    let venue = Venue::new({
        let mut script = Venue::flat(vec![config("long_short_mode", "3"), config("net_mode", "3")]);
        script.push((WRITE, vec![envelope(json!([{"posMode": "net_mode"}]))]));
        script
    });
    assert_eq!(settle(&venue).position, ModeHealOutcome::Switched);
    assert_eq!(venue.requests(), vec![CONFIG, POSITIONS, ORDERS, STOPS, WRITE, CONFIG]);
    assert_eq!(venue.params_of(WRITE), vec![json!({"posMode": "net_mode"})]);
    // the stop read carries the one parameter OKX requires of it
    assert_eq!(venue.params_of(STOPS), vec![json!({"ordType": "conditional"})]);
}

/// A second start after a heal finds net mode and writes nothing: the switch is idempotent.
#[test]
fn a_second_start_after_the_switch_writes_nothing() {
    let venue = Venue::new({
        let mut script = Venue::flat(vec![
            config("long_short_mode", "3"),
            config("net_mode", "3"),
            config("net_mode", "3"),
        ]);
        script.push((WRITE, vec![envelope(json!([{"posMode": "net_mode"}]))]));
        script
    });
    assert_eq!(settle(&venue).position, ModeHealOutcome::Switched);
    assert_eq!(settle(&venue).position, ModeHealOutcome::Right);
    assert_eq!(venue.count(WRITE), 1);
}

/// An open position blocks the switch, is NAMED, and nothing is written.
#[test]
fn an_open_position_blocks_the_switch_and_is_named() {
    let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
    script[1] = (POSITIONS, vec![envelope(json!([{"instId": "BTC-USDT-SWAP", "pos": "0.5"}]))]);
    let venue = Venue::new(script);
    assert_eq!(settle(&venue).position, not_flat("1 open position(s) (BTC-USDT-SWAP)"));
    assert_eq!(venue.count(WRITE), 0);
}

/// A row with `pos` 0 is a flat row, not a position: it does not block.
#[test]
fn a_zero_size_position_row_is_flat() {
    let mut script = Venue::flat(vec![config("long_short_mode", "3"), config("net_mode", "3")]);
    script[1] = (POSITIONS, vec![envelope(json!([{"instId": "BTC-USDT-SWAP", "pos": "0"}]))]);
    script.push((WRITE, vec![envelope(json!([{"posMode": "net_mode"}]))]));
    assert_eq!(settle(&Venue::new(script)).position, ModeHealOutcome::Switched);
}

/// An unreadable size must not read as flat: the row blocks.
#[test]
fn an_unreadable_position_size_is_not_flat() {
    let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
    script[1] = (POSITIONS, vec![envelope(json!([{"instId": "ETH-USDT-SWAP", "pos": ""}]))]);
    let venue = Venue::new(script);
    assert_eq!(settle(&venue).position, not_flat("1 open position(s) (ETH-USDT-SWAP)"));
    assert_eq!(venue.count(WRITE), 0);
}

/// A resting order blocks, is counted, and nothing is written.
#[test]
fn a_resting_order_blocks_the_switch() {
    let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
    script[2] = (ORDERS, vec![envelope(json!([{"ordId": "1"}, {"ordId": "2"}]))]);
    let venue = Venue::new(script);
    assert_eq!(settle(&venue).position, not_flat("2 resting order(s)"));
    assert_eq!(venue.count(WRITE), 0);
}

/// A resting conditional stop blocks too: the one algo kind this adapter places.
#[test]
fn a_resting_stop_blocks_the_switch() {
    let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
    script[3] = (STOPS, vec![envelope(json!([{"algoId": "9"}]))]);
    let venue = Venue::new(script);
    assert_eq!(settle(&venue).position, not_flat("1 resting stop(s)"));
    assert_eq!(venue.count(WRITE), 0);
}

/// Every blocker is listed in ONE sentence, not only the first.
#[test]
fn every_blocker_is_named_at_once() {
    let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
    script[1] = (POSITIONS, vec![envelope(json!([{"instId": "BTC-USDT-SWAP", "pos": "1"}]))]);
    script[2] = (ORDERS, vec![envelope(json!([{"ordId": "1"}]))]);
    assert_eq!(
        settle(&Venue::new(script)).position,
        not_flat("1 open position(s) (BTC-USDT-SWAP); 1 resting order(s)")
    );
}

/// A read that FAILS reads as not flat: no write, and the sentence says which read.
#[test]
fn a_failed_flat_read_blocks_the_switch() {
    for (broken, path) in [
        (POSITIONS, PATH_POSITIONS),
        (ORDERS, PATH_ORDERS_PENDING),
        (STOPS, PATH_ORDERS_ALGO_PENDING),
    ] {
        let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
        script.retain(|(key, _)| *key != broken);
        script.push((broken, vec![refusal("50011", "Too many requests")]));
        let venue = Venue::new(script);
        let why = unread(path, 50011, "Too many requests");
        assert_eq!(settle(&venue).position, blocked_by(RefusalOkxModeSwitch::FlatUnread { why }));
        assert_eq!(venue.count(WRITE), 0, "{broken}: nothing is written on an unproven flat");
    }
}

/// The venue's own refusal of the write (59000 is its "close positions and orders first") is worded with
/// its code and its message, and no read-back follows a refusal.
#[test]
fn a_refused_write_is_named_with_the_venues_words() {
    let mut script = Venue::flat(vec![config("long_short_mode", "3")]);
    script.push((
        WRITE,
        vec![refusal(
            "59000",
            "Settings failed. Close any open positions or orders before modifying settings.",
        )],
    ));
    let venue = Venue::new(script);
    assert_eq!(
        settle(&venue).position,
        blocked_by(RefusalOkxModeSwitch::WriteRefused {
            code: 59000,
            msg: "Settings failed. Close any open positions or orders before modifying settings."
                .to_string(),
        })
    );
    assert_eq!(venue.count(CONFIG), 2, "the account is read back after a refusal too");
}

/// A write whose answer was lost (a timeout is ambiguous: the switch may have landed) is judged by the
/// read-back alone: net is a heal, and a mode still long/short is the venue's refusal.
#[test]
fn a_write_whose_answer_was_lost_is_judged_by_the_read_back() {
    let lost = || Err(VenueApiError { code: 0, msg: "timed out".to_string(), http_status: None });
    for (second_read, healed) in
        [(config("net_mode", "3"), true), (config("long_short_mode", "3"), false)]
    {
        let mut script = Venue::flat(vec![config("long_short_mode", "3"), second_read]);
        script.push((WRITE, vec![lost()]));
        let report = settle(&Venue::new(script));
        if healed {
            assert_eq!(report.position, ModeHealOutcome::Switched);
        } else {
            let blocker =
                RefusalOkxModeSwitch::WriteRefused { code: 0, msg: "timed out".to_string() };
            assert_eq!(report.position, blocked_by(blocker));
        }
    }
}

/// A write answered with success whose read-back still says long/short is NOT a heal.
#[test]
fn a_write_that_the_read_back_does_not_confirm_is_not_a_heal() {
    let mut script =
        Venue::flat(vec![config("long_short_mode", "3"), config("long_short_mode", "3")]);
    script.push((WRITE, vec![envelope(json!([{"posMode": "net_mode"}]))]));
    let report = settle(&Venue::new(script));
    let blocker = RefusalOkxModeSwitch::NotSwitched { mode: "long_short_mode".to_string() };
    assert_eq!(report.position, blocked_by(blocker));
}

/// An unreadable config writes nothing and asks nothing more.
#[test]
fn an_unreadable_config_is_unknown_and_touches_nothing() {
    let venue = Venue::new(vec![(CONFIG, vec![refusal("50113", "Invalid Sign")])]);
    let report = settle(&venue);
    let why = unread(PATH_ACCOUNT_CONFIG, 50113, "Invalid Sign");
    assert_eq!(report.position, ModeHealOutcome::Unread(why.to_string()));
    assert_eq!(venue.requests(), vec![CONFIG]);
}

/// A posMode word that is neither of the two documented ones is not guessed at; nor is an absent one.
#[test]
fn an_unknown_or_absent_position_mode_is_not_written() {
    for answer in [config("hedge", "3"), envelope(json!([{"acctLv": "3"}]))] {
        let venue = Venue::new(vec![(CONFIG, vec![answer])]);
        assert!(matches!(settle(&venue).position, ModeHealOutcome::Unread(_)));
        assert_eq!(venue.requests(), vec![CONFIG]);
    }
    let venue = Venue::new(vec![(CONFIG, vec![envelope(json!([]))])]);
    assert!(matches!(settle(&venue).position, ModeHealOutcome::Unread(_)));
}

/// The account level is NAMED when it is Simple mode, and never written: the report carries a note
/// beside whatever the position mode said, and no `set-account-level` is ever requested.
#[test]
fn a_simple_mode_account_is_named_and_never_written() {
    let venue = Venue::new(Venue::flat(vec![config("net_mode", "1")]));
    let report = settle(&venue);
    assert_eq!(report.position, ModeHealOutcome::Right);
    assert_eq!(report.level, Some(RefusalOkxMode::SimpleModeLevel.to_string()));
    assert!(venue.requests().iter().all(|r| !r.contains("set-account-level")));
}

/// OKX answers a net order on a long/short account `Parameter posSide error` (measured on the demo
/// host): the refusal then names the account's mode, and every other message is byte for byte the
/// venue's own.
#[test]
fn a_pos_side_refusal_names_the_account_mode_and_other_refusals_pass_through() {
    use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
    let venue = |msg: &str| VenueApiError { code: 51000, msg: msg.to_string(), http_status: None };
    for other in ["Parameter instId error", "Order price is not within the price limit", ""] {
        let said = RefusalBridgeCoreOrder::Said { words: other.to_string() }.checked_error();
        // a call that never left this host (code `0`): the same words, NOT SENT
        let unsent = RefusalBridgeCoreOrder::Unreached { words: other.to_string() }.checked_error();
        for network in [VenueNetwork::Testnet, VenueNetwork::Mainnet] {
            let why = explain_refusal(&venue(other), None, network);
            assert_eq!(why.to_string(), other);
            assert_eq!(why.checked_error(), said, "the venue's words are labelled the venue's");
            let why = explain_refusal(&VenueApiError { code: 0, ..venue(other) }, None, network);
            assert_eq!((why.to_string().as_str(), why.checked_error()), (other, unsent));
        }
    }
    let said = explain_refusal(&venue("Parameter posSide error "), None, VenueNetwork::Testnet);
    let own = crate::refusals::RefusalOkxOrder::PosSideTestnet {
        msg: "Parameter posSide error".to_string(),
    };
    assert_eq!(said.checked_error(), own.checked_error(), "the bridge's sentence is its own");
    let said = said.to_string();
    assert!(
        said.starts_with("Parameter posSide error (usually the account is in long/short"),
        "{said}"
    );
    assert!(said.contains("switch this account off and on"), "{said}");
    // The real network: the bridge changes no account mode there, so the words name the hand fix.
    let live = explain_refusal(&venue("Parameter posSide error "), None, VenueNetwork::Mainnet)
        .to_string();
    assert!(
        live.starts_with("Parameter posSide error (usually the account is in long/short"),
        "{live}"
    );
    assert!(live.contains("changes no LIVE account's mode"), "{live}");
    assert!(live.contains("switch the account to Net mode in OKX's trading settings"), "{live}");
    assert!(!live.contains("switches the account to net mode when its engine starts"), "{live}");
    // A spot order's second try as cash: both answers in the bridge's sentence, never labelled the venue's.
    let retried = explain_refusal(
        &venue("Parameter tdMode error "),
        Some("Parameter tdMode error"),
        VenueNetwork::Testnet,
    );
    assert_eq!(
        retried.to_string(),
        "Parameter tdMode error (the same order as tdMode cross: Parameter tdMode error)"
    );
    let own = crate::refusals::RefusalOkxOrder::CashRetryRefused {
        again: "Parameter tdMode error".to_string(),
        first: "Parameter tdMode error".to_string(),
    };
    assert_eq!(retried.checked_error(), own.checked_error());
    // the second try never left this host: the same words, NOT SENT
    let unsent =
        VenueApiError { code: 0, msg: "network error: dns failed".to_string(), http_status: None };
    let retried = explain_refusal(&unsent, Some("Parameter tdMode error"), VenueNetwork::Testnet);
    let own = crate::refusals::RefusalOkxOrder::CashRetryRefusedNotSent {
        again: "network error: dns failed".to_string(),
        first: "Parameter tdMode error".to_string(),
    };
    assert_eq!(
        (retried.to_string(), retried.checked_error()),
        (own.to_string(), own.checked_error())
    );
    assert_eq!(
        retried.to_string(),
        "network error: dns failed (the same order as tdMode cross: Parameter tdMode error)"
    );
}

/// The explanation is decided by the FAILED CALL's own answer, the venue's parameter error `51000` naming
/// `posSide`: the one answer the old `contains("posSide")` over the rendered words was written for (measured
/// on the demo host: `sCode` `51000`, `sMsg` `Parameter posSide error `). It still gets the same explanation,
/// an unrelated refusal still gets none, and the same words anywhere else (another code, a cash retry's FIRST
/// answer) decide nothing.
#[test]
fn the_pos_side_explanation_is_decided_by_the_failed_calls_code_and_parameter() {
    let answer =
        |code: i64, msg: &str| VenueApiError { code, msg: msg.to_string(), http_status: None };
    let same = |why: Box<dyn vike_errors::ErrorEnum>, want: &dyn vike_errors::ErrorEnum| {
        assert_eq!(
            (why.to_string(), why.checked_error()),
            (want.to_string(), want.checked_error())
        );
    };
    let measured = answer(51000, "Parameter posSide error ");
    let msg = "Parameter posSide error".to_string();
    same(
        explain_refusal(&measured, None, VenueNetwork::Testnet),
        &RefusalOkxOrder::PosSideTestnet { msg: msg.clone() },
    );
    same(
        explain_refusal(&measured, None, VenueNetwork::Mainnet),
        &RefusalOkxOrder::PosSideLive { msg },
    );
    // A cash retry whose SECOND answer is that refusal: explained with both answers in the sentence, as before.
    same(
        explain_refusal(&measured, Some("Parameter tdMode error"), VenueNetwork::Mainnet),
        &RefusalOkxOrder::PosSideLive {
            msg: "Parameter posSide error (the same order as tdMode cross: Parameter tdMode error)"
                .to_string(),
        },
    );
    // Unrelated refusals get no explanation: another parameter of the same code, and another code.
    for other in [
        answer(51000, "Parameter sz error "),
        answer(51008, "Order failed. Insufficient USDT margin in account"),
    ] {
        same(
            explain_refusal(&other, None, VenueNetwork::Mainnet),
            &RefusalBridgeCoreOrder::Said { words: other.msg.clone() },
        );
    }
    // The code is read before the words: the same words from a call that never left this host stay NOT SENT,
    let unsent = answer(0, "Parameter posSide error ");
    same(
        explain_refusal(&unsent, None, VenueNetwork::Mainnet),
        &RefusalBridgeCoreOrder::Unreached { words: unsent.msg.clone() },
    );
    // and a cash retry whose FIRST answer named posSide while the second is about the balance is the cash
    // retry's refusal (its rendered sentence holds "posSide", which decides nothing).
    let balance = answer(51008, "Order failed. Insufficient USDT balance in account");
    same(
        explain_refusal(&balance, Some("Parameter posSide error"), VenueNetwork::Mainnet),
        &RefusalOkxOrder::CashRetryRefused {
            again: balance.msg.clone(),
            first: "Parameter posSide error".to_string(),
        },
    );
}

/// OWNER RULING 2026-10-26: no exchange write on a live account. A transport that does not send the
/// simulated-trading header (the real network, which is also what a transport that does not say is) is never
/// read and never written: a long/short account whose every write the venue would accept gets NO request.
#[test]
fn the_real_network_is_never_read_or_written() {
    let script = || {
        let mut script = Venue::flat(vec![config("long_short_mode", "1"), config("net_mode", "1")]);
        script.push((WRITE, vec![envelope(json!([{"posMode": "net_mode"}]))]));
        script
    };
    let live = Venue::new(script()).real();
    let report = settle(&live);
    assert_eq!(report, ModesReport { position: ModeHealOutcome::LeftAlone, level: None });
    assert!(live.requests().is_empty(), "{:?}", live.requests());
    // The same account on the simulated network IS healed: the gate is the only difference.
    let demo = Venue::new(script());
    assert_eq!(settle(&demo).position, ModeHealOutcome::Switched);
    assert_eq!(demo.count(WRITE), 1);
    // A transport that does not say (`NoWire` overrides nothing but its refusals) defaults to the
    // real network, and the probe sends it nothing.
    assert_eq!(crate::test_support::NoWire.network(), VenueNetwork::Mainnet);
    let silent = settle_modes(&crate::test_support::NoWire, &signer(), "x");
    assert_eq!(silent.position, ModeHealOutcome::LeftAlone);
}

/// The same words through the real submit path: a scripted venue refuses the net order the way the
/// demo host did (top-level code 1, the per-order sCode 51000), and the terminal `OrderRejected` the
/// operator reads carries the explanation.
#[test]
fn a_net_order_the_venue_refuses_for_its_pos_side_is_rejected_with_the_explanation() {
    use vike_bridge_core::rest::VenueRest;
    use vike_model::events::Event;
    use vike_model::{OrderRequest, SymbolProperties};

    let refusal = Ok(json!({
        "code": "1", "msg": "All operations failed",
        "data": [{"sCode": "51000", "sMsg": "Parameter posSide error ", "clOrdId": "c1"}]
    }));
    let venue = Venue::new(vec![("POST /api/v5/trade/order", vec![refusal])]);
    let rest = crate::execution::rest::VenueRestOkx {
        signer: signer(),
        transport: venue,
        base_url: "https://example.invalid".to_string(),
        symbol: "BTC-USDT-SWAP".to_string(),
        properties: SymbolProperties { step_size: 1.0, tick_size: 0.1, ..Default::default() },
        ct_val: 0.01,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    };
    let request: OrderRequest = vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            serde_json::from_value(json!({
                "order_client_id": "c1", "venue": "okx", "symbol": "BTC-USDT-SWAP", "side": 1,
                "qty": 0.01, "order_type": "limit", "price": 100.0, "ts": 1
            }))
            .unwrap()
        },
    );
    let events =
        VenueRest::submit_order(&rest, &request, &vike_order_sessions::test_support::table());
    let error = events
        .iter()
        .find_map(|e| match e {
            Event::OrderRejected(r) => Some(r.error.map(vike_errors::NestedError::written)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("a terminal OrderRejected is expected: {events:?}"));
    let want = RefusalOkxOrder::PosSideTestnet { msg: "Parameter posSide error".to_string() };
    let reason = want.to_string();
    assert!(reason.contains("Parameter posSide error"), "{reason}");
    assert!(reason.contains("long/short position mode"), "{reason}");
    assert!(reason.contains("switches the account to net mode when its engine starts"), "{reason}");
    assert_eq!(error, want.checked_error(), "the explanation is the record's error: {events:?}");
}

/// The same refusal on the REAL network, through the single and the stop paths (the batch path calls the
/// same `explain_refusal`, but rides `signed_json`, which this scripted venue does not play): the words
/// name the mismatch and the hand fix, and promise no switch by the bridge.
#[test]
fn a_live_pos_side_refusal_names_the_hand_fix_on_every_submit_path() {
    use vike_bridge_core::rest::VenueRest;
    use vike_model::events::Event;
    use vike_model::{OrderRequest, SymbolProperties};

    let refusal = || {
        Ok(json!({
            "code": "1", "msg": "All operations failed",
            "data": [{"sCode": "51000", "sMsg": "Parameter posSide error ", "clOrdId": "c1"}]
        }))
    };
    let request = |kind: &str| -> OrderRequest {
        vike_model::orders::client_id::with_order_table(
            &vike_order_sessions::test_support::table(),
            || {
                serde_json::from_value(json!({
                    "order_client_id": "c1", "venue": "okx", "symbol": "BTC-USDT-SWAP", "side": 1,
                    "qty": 0.01, "order_type": kind, "price": 100.0, "trigger_price": 90.0, "ts": 1
                }))
                .unwrap()
            },
        )
    };
    let client = |simulated: bool| {
        let mut venue = Venue::new(vec![
            ("POST /api/v5/trade/order", vec![refusal()]),
            ("POST /api/v5/trade/order-algo", vec![refusal()]),
        ]);
        venue.simulated = simulated;
        crate::execution::rest::VenueRestOkx {
            signer: signer(),
            transport: venue,
            base_url: "https://example.invalid".to_string(),
            symbol: "BTC-USDT-SWAP".to_string(),
            properties: SymbolProperties { step_size: 1.0, tick_size: 0.1, ..Default::default() },
            ct_val: 0.01,
            leverage: 2.0,
            broker_code: None,
            sessions: vike_order_sessions::test_support::table(),
        }
    };
    let error_of = |events: Vec<Event>| {
        events
            .iter()
            .find_map(|e| match e {
                Event::OrderRejected(r) => Some(r.error.map(vike_errors::NestedError::written)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("a terminal OrderRejected is expected: {events:?}"))
    };
    let live = RefusalOkxOrder::PosSideLive { msg: "Parameter posSide error".to_string() };
    let why = live.to_string();
    assert!(why.contains("changes no LIVE account's mode"), "{why}");
    assert!(why.contains("Net mode"), "{why}");
    for (path, events) in [
        (
            "single",
            VenueRest::submit_order(
                &client(false),
                &request("limit"),
                &vike_order_sessions::test_support::table(),
            ),
        ),
        ("stop", client(false).submit_stop_algo(&request("stop"))),
    ] {
        assert_eq!(error_of(events), live.checked_error(), "{path}");
    }
}

#[test]
fn only_level_one_is_noted() {
    for level in ["2", "3", "4"] {
        assert_eq!(level_note(&json!({"acctLv": level})), None, "acctLv {level}");
    }
    assert_eq!(level_note(&json!({})), None, "an absent level makes no claim");
    assert!(level_note(&json!({"acctLv": "1"})).is_some());
}

/// The mode watch speaks on a CHANGE only: long/short at the first read, or after a net read, is
/// `LongShort`; staying long/short is `Fine` (once, not once a pass); returning to net is `BackToNet`;
/// a net account that stays net, and a word outside the two, are `Fine` and leave the memory alone.
#[test]
fn the_watch_speaks_on_a_change_and_not_on_every_pass() {
    use WatchVerdict::{BackToNet, Fine, LongShort};
    let step = |was, word| watch_verdict(was, word);
    assert_eq!(step(None, "net_mode"), (Fine, Some(false)));
    assert_eq!(step(None, "long_short_mode"), (LongShort, Some(true)));
    assert_eq!(step(Some(false), "long_short_mode"), (LongShort, Some(true)));
    assert_eq!(step(Some(true), "long_short_mode"), (Fine, Some(true)));
    assert_eq!(step(Some(true), "net_mode"), (BackToNet, Some(false)));
    assert_eq!(step(Some(false), "net_mode"), (Fine, Some(false)));
    for was in [None, Some(false), Some(true)] {
        assert_eq!(step(was, "multi_currency"), (Fine, was), "an unknown word changes nothing");
    }
}

/// The watch's read is the start probe's gate: the simulated network is read (one request, the
/// `posMode` word comes back), the real one is not (no request at all, `Ok(None)`), and a failing read
/// is an `Err` the caller logs and goes on from.
#[test]
fn the_watch_reads_posmode_on_the_simulated_network_only() {
    let demo = Venue::new(vec![(CONFIG, vec![config("long_short_mode", "3")])]);
    assert_eq!(
        read_position_mode(&demo, &signer(), "https://example.invalid"),
        Ok(Some("long_short_mode".to_string()))
    );
    assert_eq!(demo.requests(), vec![CONFIG]);

    let real = Venue::new(vec![(CONFIG, vec![config("long_short_mode", "3")])]).real();
    assert_eq!(read_position_mode(&real, &signer(), "https://example.invalid"), Ok(None));
    assert!(real.requests().is_empty(), "a live account is never read for a mode");

    let down = Venue::new(vec![(CONFIG, vec![refusal("50113", "Invalid Sign")])]);
    assert!(read_position_mode(&down, &signer(), "https://example.invalid").is_err());
}
