//! `evaluation_indicator_rule` and `evaluation_event_rule`: indicator thresholds, fills, rejects, denials.

use super::*;
use crate::delivery::AlertError;
use crate::rule::{AlertRule, Compare, RuleTrigger};

// ---- Indicator threshold ----------------------------------------------------------------

#[test]
fn indicator_rule_matches_instrument_and_output_then_crosses() {
    let rule = AlertRule::new(
        "i",
        RuleTrigger::Indicator {
            venue: "binance".into(),
            symbol: "ETHUSDT".into(),
            indicator: "rsi".into(),
            output: 0,
            params: vec![14.0],
            comparison: Compare::Below,
            threshold: 30.0,
        },
    );
    let mut st = RuleState::default();
    let s = |v: f64| IndicatorSample {
        venue: "binance".into(),
        symbol: "ETHUSDT".into(),
        indicator: "rsi".into(),
        output: 0,
        value: v,
    };
    // Wrong indicator / output / symbol never fire and never touch state.
    let wrong = IndicatorSample {
        venue: "binance".into(),
        symbol: "ETHUSDT".into(),
        indicator: "macd".into(),
        output: 0,
        value: 5.0,
    };
    assert!(evaluation_indicator_rule(&rule, &mut st, &wrong, 1).is_none());
    assert_eq!(st.last_value, None);
    // 40 (seed, no prior) then 25: crosses below 30 → fires.
    assert!(evaluation_indicator_rule(&rule, &mut st, &s(40.0), 2).is_none());
    assert!(evaluation_indicator_rule(&rule, &mut st, &s(25.0), 3).is_some());
    // still below → no re-fire.
    assert!(evaluation_indicator_rule(&rule, &mut st, &s(20.0), 4).is_none());
}

// ---- Fill / OrderRejected events --------------------------------------------------------

#[test]
fn fill_rule_scoping_fires_only_for_the_matching_instrument() {
    let mut st = RuleState::default();
    let scoped = AlertRule::new(
        "f",
        RuleTrigger::Fill { venue: Some("binance".into()), symbol: Some("BTCUSDT".into()) },
    );
    assert!(
        evaluation_event_rule(&scoped, &mut st, &fill_event("binance", "BTCUSDT"), 1).is_some()
    );
    assert!(
        fire_event(&scoped, &fill_event("okx", "BTCUSDT"), 2).is_none(),
        "wrong venue must not fire"
    );
    assert!(
        fire_event(&scoped, &fill_event("binance", "ETHUSDT"), 3).is_none(),
        "wrong symbol must not fire"
    );
    // Unscoped fires for any fill.
    let any = AlertRule::new("f2", RuleTrigger::Fill { venue: None, symbol: None });
    assert!(fire_event(&any, &fill_event("okx", "SOLUSDT"), 4).is_some());
    // A non-fill event never fires a fill rule.
    let reject = AlertEvent::OrderRejected { order_client_id: "c1", venue: "okx", error: None };
    assert!(fire_event(&any, &reject, 5).is_none());
}

/// The body names the order and its venue (an event carries no words, SPEC_NO_TEXT §5); the event's typed error
/// rides the alert to the send.
#[test]
fn order_rejected_rule_fires_on_both_reject_and_deny() {
    let rule = AlertRule::new("r", RuleTrigger::OrderRejected);
    let reject = AlertEvent::OrderRejected { order_client_id: "c1", venue: "bybit", error: None };
    let den = AlertEvent::OrderDenied { order_client_id: "c2", venue: "okx", error: None };
    let fired = fire_event(&rule, &reject, 1).unwrap();
    assert_eq!(fired.body, "order c1 on bybit rejected");
    assert_eq!(fired.error, None, "no error on the event, none on the alert");
    assert_eq!(fire_event(&rule, &den, 2).unwrap().body, "order c2 on okx denied");
    // the event's typed error rides the alert to the send, after the body's head
    let code = vike_errors::ErrorCode::new(vike_errors::ErrorId(7), &[]).expect("no params");
    let den = AlertEvent::OrderDenied { order_client_id: "c5", venue: "okx", error: Some(&code) };
    let fired = fire_event(&rule, &den, 6).unwrap();
    assert_eq!(fired.body, "order c5 on okx denied");
    assert_eq!(
        fired.error,
        Some(AlertError { head: "order c5 on okx denied".into(), code: code.into() })
    );
    // an accepted fill never fires an order-rejected rule.
    assert!(fire_event(&rule, &fill_event("binance", "BTCUSDT"), 4).is_none());
}

/// A refused or unanswered CANCEL is told by the order-rejected rule: the body names the order and its account, the
/// cancel's typed error riding to the send; a fill rule never fires on it.
#[test]
fn order_rejected_rule_fires_on_a_refused_cancel_naming_its_account() {
    let rule = AlertRule::new("r", RuleTrigger::OrderRejected);
    let code = vike_errors::ErrorCode::new(vike_errors::ErrorId(9), &[]).expect("no params");
    let cancel = AlertEvent::CancelRefused {
        order_client_id: "c7",
        account: "bybit#ALT",
        error: Some(&code),
    };
    let fired = fire_event(&rule, &cancel, 1).unwrap();
    let head = "cancel of order c7 on bybit#ALT refused or unanswered: the order still rests";
    assert_eq!(fired.body, head);
    assert_eq!(fired.error, Some(AlertError { head: head.into(), code: code.into() }));
    let any_fill = AlertRule::new("f", RuleTrigger::Fill { venue: None, symbol: None });
    assert!(fire_event(&any_fill, &cancel, 2).is_none());
}

/// **A fired alert's error keeps its words until its send**: the alert waits in a target's queue (and its retries)
/// before the send renders it, so after `TEXT_SLOTS` × 2 newer texts dropped the refusal's own text from this
/// process's table, what the send reads (`AlertError::code`) still says the venue's words, never `<evicted>`.
#[test]
fn a_fired_alerts_error_keeps_its_words_after_the_text_table_dropped_them() {
    use vike_errors::{ErrorCode, ErrorId, ParamValue, TEXT_SLOTS, TextId};
    let words = "the venue said: -2010 account has insufficient balance";
    let rule = AlertRule::new("r", RuleTrigger::OrderRejected);
    let code = ErrorCode::of(ErrorId(1), [ParamValue::text(words)]);
    let reject =
        AlertEvent::OrderRejected { order_client_id: "c1", venue: "bybit", error: Some(&code) };
    let fired = fire_event(&rule, &reject, 1).unwrap();
    for n in 0..TEXT_SLOTS * 2 + 1 {
        let _ = TextId::new(&format!("a newer text {n}"));
    }
    assert!(
        serde_json::to_string(&vike_errors::code_serde::Bare(&code)).unwrap().contains("<evicted>"),
        "the code's text is gone"
    );
    let error = fired.error.expect("the event's error rides along");
    let sent = error.code.code();
    assert_eq!(
        serde_json::to_string(&vike_errors::code_serde::Bare(&sent)).unwrap(),
        format!(r#"{{"id":1,"params":[{{"text":"{words}"}}]}}"#),
        "the send reads the words"
    );
}

/// **A `journal_growth` rule fires on the journal's crossing and on nothing else**, and its body states the size, the
/// segments and the rate, or that the rate is not measured yet; no other rule fires on it.
#[test]
fn journal_growth_rule_fires_on_the_journal_event_alone() {
    let rule = AlertRule::new("j", RuleTrigger::JournalGrowth);
    let flood = AlertEvent::JournalGrowth {
        total_bytes: 2_200 * 1024 * 1024,
        segments: 34,
        bytes_per_hour: Some(400 * 1024 * 1024),
    };
    assert_eq!(
        fire_event(&rule, &flood, 1).unwrap().body,
        "journal at 2200.0 MiB in 34 segment(s), growing 400.0 MiB an hour"
    );
    let early = AlertEvent::JournalGrowth {
        total_bytes: 3 * 1024 * 1024 * 1024,
        segments: 48,
        bytes_per_hour: None,
    };
    assert_eq!(
        fire_event(&rule, &early, 2).unwrap().body,
        "journal at 3072.0 MiB in 48 segment(s), its growth not measured yet"
    );
    assert!(fire_event(&rule, &fill_event("binance", "BTCUSDT"), 3).is_none());
    assert!(fire_event(&AlertRule::new("r", RuleTrigger::OrderRejected), &flood, 4).is_none());
}

/// **A `journal_fence_halt` rule fires on the node's halt and on nothing else**, its body the node's own words.
#[test]
fn journal_fence_halt_rule_fires_on_the_halt_event_alone() {
    let rule = AlertRule::new("halt", RuleTrigger::JournalFenceHalt);
    let halt =
        AlertEvent::JournalFenceHalt { fault: "the journal wrote nothing; restart the node" };
    assert_eq!(
        fire_event(&rule, &halt, 1).unwrap().body,
        "trading HALTED: the journal wrote nothing; restart the node"
    );
    let growth = AlertEvent::JournalGrowth { total_bytes: 1, segments: 1, bytes_per_hour: None };
    assert!(fire_event(&rule, &growth, 2).is_none());
    assert!(fire_event(&AlertRule::new("j", RuleTrigger::JournalGrowth), &halt, 3).is_none());
    // A stall's halt that lifted itself is told by the same rule (decision 0279's amendment of 2026-11-25).
    let lifted = AlertEvent::JournalFenceLifted { words: "halted at T, lifted at T2" };
    assert_eq!(
        fire_event(&rule, &lifted, 4).unwrap().body,
        "trading RESUMED: halted at T, lifted at T2"
    );
    assert!(fire_event(&AlertRule::new("j", RuleTrigger::JournalGrowth), &lifted, 5).is_none());
}

/// **A `mounts_halted` rule fires on the node's halted mounts and on nothing else**, its body the node's own words.
#[test]
fn mounts_halted_rule_fires_on_the_halted_mounts_event_alone() {
    let rule = AlertRule::new("halted", RuleTrigger::MountsHalted);
    let halted =
        AlertEvent::MountsHalted { words: "1 strategy mount(s) HALTED: bybit (no credentials)" };
    assert_eq!(
        fire_event(&rule, &halted, 1).unwrap().body,
        "1 strategy mount(s) HALTED: bybit (no credentials)"
    );
    let fence = AlertEvent::JournalFenceHalt { fault: "restart the node" };
    assert!(fire_event(&rule, &fence, 2).is_none());
    assert!(fire_event(&AlertRule::new("h", RuleTrigger::JournalFenceHalt), &halted, 3).is_none());
}

/// **A `mount_sandbox` rule fires on a stopped sandbox always, and on a crash count over its `restarts`** (decision
/// 0281), its body the caller's words; a rule with no `restarts` tells the stops only, and no other event fires it.
#[test]
fn mount_sandbox_rule_fires_on_a_stop_and_on_crashes_over_its_limit() {
    let stops_only = AlertRule::new("sandbox", RuleTrigger::MountSandbox { restarts: None });
    let over_two = AlertRule::new("sandbox", RuleTrigger::MountSandbox { restarts: Some(2) });
    let event =
        |stopped, crashes| AlertEvent::MountSandbox { stopped, crashes, words: "m: sandbox" };
    assert_eq!(fire_event(&stops_only, &event(true, 5), 1).unwrap().body, "m: sandbox");
    assert!(fire_event(&stops_only, &event(false, 4), 2).is_none(), "no limit: stops only");
    assert!(fire_event(&over_two, &event(false, 2), 3).is_none(), "at the limit, not over it");
    assert!(fire_event(&over_two, &event(false, 3), 4).is_some(), "over it");
    assert!(fire_event(&over_two, &event(true, 1), 5).is_some(), "a stop, whatever the count");
    let halted = AlertEvent::MountsHalted { words: "x" };
    assert!(fire_event(&over_two, &halted, 6).is_none());
}
