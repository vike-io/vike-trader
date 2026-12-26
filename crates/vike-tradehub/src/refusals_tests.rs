//! The carrier rule at the tradehub's one bridge-facing refusal: a refused symbol shows ONE id.

use vike_gatewayhub_client::proto::{SymbolPropertiesRefusal, SymbolPropertiesRefusalCode};
use vike_gatewayhub_client::trade::SymbolPropertiesRequestError;
use vike_hub_protocol::refusal::HubRefusal;
use vike_tradehub_client::refusals::RefusalTradehubId;

use super::{NotRunningWrapped, RefusalTradehubNotRunning, RefusalTradehubSymbol};

/// The gatewayhub's answer for `XYZ`, with the bridge's id (`W1`) or as free text.
fn daemon(refusal_id: Option<&str>) -> SymbolPropertiesRequestError {
    SymbolPropertiesRequestError::Daemon(SymbolPropertiesRefusal {
        code: SymbolPropertiesRefusalCode::Verdict,
        reason: "ibkr: no contract for `XYZ`".into(),
        refusal_id: refusal_id.map(str::to_owned),
    })
}

fn facts_refused(why: &SymbolPropertiesRequestError) -> RefusalTradehubSymbol {
    RefusalTradehubSymbol::FactsRefused {
        engine: "E".into(),
        symbol: "XYZ".into(),
        why: why.carried(),
    }
}

/// A bridge's refusal of a symbol reaches the person under the BRIDGE's id, once, in the frame and in its
/// rendered line; one without an id shows the node's own. A carried id is shown, never decided on: no client
/// reads it as one of its own ids.
#[test]
fn a_facts_refusal_shows_the_bridges_id_once_and_its_own_without_one() {
    let text = "submit: E: cannot admit `XYZ`: ibkr: no contract for `XYZ`. The order was REFUSED";
    let bridge = facts_refused(&daemon(Some("ibkr.symbol.no_contract")));
    assert_eq!(bridge.rendered(), format!("error [ibkr.symbol.no_contract]: {text}"));
    // the carrier renders back to its text (the gate), so its frame carries its code
    let code = bridge.error_code();
    assert_eq!(bridge.checked_error(), Some(code));
    let frame = HubRefusal::from(bridge);
    assert_eq!(frame, HubRefusal::new("ibkr.symbol.no_contract", text).with_error(Some(code)));
    assert_eq!(RefusalTradehubId::from_word(&frame.id), None);
    let free = facts_refused(&daemon(None));
    let code = free.checked_error();
    assert!(code.is_some(), "{free}");
    let free = HubRefusal::from(free);
    assert_eq!(free, HubRefusal::new("tradehub.symbol.facts_refused", text).with_error(code));
}

/// Every NOT RUNNING sentence says ONE fact (`RefusalTradehubNotRunning::reason`): a sentence of its own says its own, a row
/// that wraps other words says the fact it wraps, and the wrapped words are written byte for byte.
#[test]
fn a_not_running_sentence_says_one_reason_and_a_wrapping_row_the_one_it_wraps() {
    use vike_model::NotRunningReason as Reason;
    let venue = || "bybit".to_owned();
    let own = [
        (RefusalTradehubNotRunning::RestartRequired, Reason::RestartRequired),
        (RefusalTradehubNotRunning::Remount, Reason::Restarting),
        (RefusalTradehubNotRunning::OperatorRestart, Reason::Restarting),
        (
            RefusalTradehubNotRunning::TierChanged { to: vike_model::AccountTier::Live },
            Reason::Restarting,
        ),
        (RefusalTradehubNotRunning::PerpLaneTwoTiers { venue: venue() }, Reason::LaneTwinGone),
        (
            RefusalTradehubNotRunning::PerpLaneNoLeverage { venue: venue(), tier: "demo" },
            Reason::LaneTwinGone,
        ),
        (
            RefusalTradehubNotRunning::RestoredNoAccount { held: "BTCUSDT 1".into() },
            Reason::RestoredWithoutAccount,
        ),
    ];
    for (refusal, reason) in own {
        assert_eq!(refusal.reason(), reason, "{refusal}");
    }
    let inactive = vike_model::NotRunningBlock::try_from(vike_model::ArmingBlock::AccountInactive)
        .expect("an inactive account does not run");
    let wrapped = |reason| NotRunningWrapped { reason, words: "account inactive".into() };
    let open = RefusalTradehubNotRunning::PositionOpen {
        reason: wrapped(Reason::Arming(inactive)),
        held: "BTCUSDT 1".into(),
    };
    assert_eq!(open.reason(), Reason::Arming(inactive));
    assert_eq!(open.to_string(), "account inactive; position open at venue: BTCUSDT 1");
    let unmanaged = RefusalTradehubNotRunning::RestoredUnmanaged {
        reason: wrapped(Reason::LaneTwinGone),
        held: "1 order(s) resting".into(),
    };
    assert_eq!(unmanaged.reason(), Reason::LaneTwinGone);
    assert_eq!(
        unmanaged.to_string(),
        "account inactive; restored state is NOT managed: 1 order(s) resting"
    );
}
