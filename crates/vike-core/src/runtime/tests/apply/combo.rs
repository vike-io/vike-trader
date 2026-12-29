//! Combo orders: the capability refusal, the risk gate across legs, margin, exposure, leg fills, the
//! combo's account, the leg limits (paper only), the option exercise's per-venue refusal, a commanded rebalance's, and a
//! resting combo in a moment of several members (`combo/moments.rs`).

use super::*;
use std::assert_matches;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::PositionSide;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

#[path = "combo/risk_gate.rs"]
#[cfg(test)]
mod risk_gate;

#[path = "combo/lowering.rs"]
#[cfg(test)]
mod lowering;

#[path = "combo/moments.rs"]
#[cfg(test)]
mod moments;

/// The two-leg call spread every combo test below is built from. `venue`/`symbol`s match the
/// `test_core` engine ("sim") so the per-leg mark/position lookups actually resolve.
fn combo_spec(qty: f64) -> vike_model::OrderCombo {
    vike_model::OrderCombo {
        venue: vike_model::Venue::Sim,
        side: 1,
        qty,
        legs: vec![
            vike_model::OrderComboLeg {
                symbol: "BTC-27MAR26-100000-C".into(),
                ratio: 1,
                limit: None,
            },
            vike_model::OrderComboLeg {
                symbol: "BTC-27MAR26-120000-C".into(),
                ratio: -1,
                limit: None,
            },
        ],
        net_limit: Some(-0.0125), // a CREDIT combo, the awkward case
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    }
}

/// Give both legs of [`combo_spec`] a real mark on the primary engine. `check_combo` DENIES a
/// leg with no mark (`leg <sym>: no-mark`), so every admitted-path test needs this. The combo
/// gate's per-leg reference is resolver-priced, so feed BOTH the `Account.marks` scalar and the
/// price board — the same pair every live mark write-site writes; a fresh board price equal to
/// the scalar keeps every admitted-path verdict byte-identical.
/// A combo the RiskGate DENIED names the order it refused (`lower_submit`'s shape), so the mount that
/// built it is attributed the `OrderDenied`; the order was never registered and reached no venue.
fn assert_denied_combo(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    order_client_ids: &[OrderClientId],
    why: &str,
) {
    assert_eq!(order_client_ids.len(), 1, "{why}: a denied combo names the order it refused");
    assert!(
        !c.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_ids[0].as_str())),
        "{why}: a denied combo is never registered"
    );
}

fn mark_combo_legs<C: ExecutionClient>(c: &mut CoreThread<C>, px: f64) {
    for i in 0..=c.hot.extra_engines.len() {
        let engine = c.engine_mut(i);
        for leg in combo_spec(1.0).legs {
            engine.account.set_mark_from(
                vike_model::Venue::Sim,
                &leg.symbol,
                px,
                MarkSource::VenueMark,
                0,
            );
            engine.price_board.set_mark(
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, &leg.symbol),
                px,
                0,
            );
        }
    }
}

/// The leg a combo's denial names and that leg's own refusal, off its `OrderDenied` twin's error
/// (`vike_risk::RefusalExecutionRisk::Leg`): what the deleted `combo DENIED` line said, typed.
fn denied_leg(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
) -> (String, vike_errors::ErrorCode) {
    let error = twin_of(c, vike_model::events::EventKind::OrderDenied)
        .expect("a denied combo's OrderDenied carries its refusal");
    let leg = vike_risk::RefusalExecutionRisk::Leg {
        symbol: vike_marketdata::Symbol::default(),
        refusal: Box::new(lane(vike_model::RefusalOrderDenial::Unstated)),
    };
    assert_eq!(error.id, leg.code().id, "a leg's refusal: {error:?}");
    match error.params() {
        [vike_errors::ParamValue::Symbol(symbol), vike_errors::ParamValue::Error(refusal)] => (
            symbol.get().map(|s| s.to_string()).unwrap_or_default(),
            refusal.get().expect("the leg's own refusal"),
        ),
        other => panic!("a leg's refusal names its symbol and its own refusal, not {other:?}"),
    }
}

/// The error the newest `kind` twin of `c`'s ring carries, the delivered events drained in first as `handle` does:
/// where a combo's refusal says why (its `OrderDenied`'s, its `OrderRejected`'s), its line naming only the order.
fn twin_of(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    kind: vike_model::events::EventKind,
) -> Option<vike_errors::ErrorCode> {
    c.drain_delivered();
    twin_errors(c, kind).pop().flatten()
}

/// A gate lane that names no figure, as a leg's refusal carries it.
fn lane(denial: vike_model::RefusalOrderDenial) -> vike_risk::RefusalExecutionRisk {
    vike_risk::RefusalExecutionRisk::Plain { denial }
}

fn alt() -> AccountLabel {
    AccountLabel::parse("ALT").expect("a legal label")
}
