use super::*;

use TradingState::{Active, Halted, Reducing};

/// The route `venue`'s default account.
fn route_of(venue: crate::Venue) -> Option<AccountRef> {
    Some(AccountRef::sole_account_of(venue))
}

/// Every cause, one per variant (the not-running one once per reason, an arming reason once per block the
/// account does not run under). The match below names every variant, so a new cause does not compile here
/// until it joins the list and the tables.
fn every_cause() -> Vec<TradingStatusCause> {
    use TradingStatusCause as C;
    let mut causes = vec![
        C::Operator,
        C::OperatorAccount,
        C::AccountHold,
        C::Restored,
        C::SilenceDeadman,
        C::LinkDeadman,
        C::Fault,
        C::JournalFence,
        C::DrawdownLatch,
        C::HaltFile,
        C::GatewayLinkDown,
        C::VenueLinkDown,
        C::OrdersHeld,
        C::AccountStopped,
        C::MountBudgetLatch,
        C::AwaitingFirstBalance,
        C::AwaitingReconcile,
        C::Unknown,
    ];
    causes.extend(every_reason().into_iter().map(C::AccountNotRunning));
    for cause in &causes {
        match cause {
            C::Operator
            | C::OperatorAccount
            | C::AccountHold
            | C::Restored
            | C::SilenceDeadman
            | C::LinkDeadman
            | C::Fault
            | C::JournalFence
            | C::DrawdownLatch
            | C::HaltFile
            | C::GatewayLinkDown
            | C::VenueLinkDown
            | C::AccountNotRunning(_)
            | C::OrdersHeld
            | C::AccountStopped
            | C::MountBudgetLatch
            | C::AwaitingFirstBalance
            | C::AwaitingReconcile
            | C::Unknown => {}
        }
    }
    causes
}

/// Every not-running reason: each arming block the account does not run under, and the node's own four.
fn every_reason() -> Vec<NotRunningReason> {
    let mut reasons: Vec<NotRunningReason> = ArmingBlock::ALL
        .into_iter()
        .filter_map(|b| NotRunningBlock::try_from(b).ok())
        .map(NotRunningReason::Arming)
        .collect();
    reasons.extend([
        NotRunningReason::RestartRequired,
        NotRunningReason::Restarting,
        NotRunningReason::LaneTwinGone,
        NotRunningReason::RestoredWithoutAccount,
        NotRunningReason::Unknown,
    ]);
    reasons
}

/// The status of `cause` at its fixed step (the operator's at `Halted`).
fn at_its_step(cause: TradingStatusCause, since_ms: i64) -> TradingStatus {
    TradingStatus::caused(route_of(crate::Venue::Bybit), cause, since_ms)
}

/// Every cause's step, scope and lift, written out: decision 0305's table, the owner's rulings (the venue
/// path is per account, the hold is the watcher's release, a fact of the build lifts by the operator).
#[test]
fn every_cause_has_its_step_scope_and_lift() {
    use TradingStatusCause as C;
    use TradingStatusLift::{ByItself, ByOperator, ByRestart};
    use TradingStatusScope::{Account, Mount, Node, Venue};
    let table = [
        (C::Operator, None, Node, ByOperator),
        (C::OperatorAccount, None, Account, ByOperator),
        (C::AccountHold, Some(Reducing), Account, ByItself),
        (C::Restored, Some(Halted), Account, ByOperator),
        (C::SilenceDeadman, Some(Halted), Node, ByOperator),
        (C::LinkDeadman, Some(Halted), Venue, ByItself),
        (C::Fault, Some(Halted), Node, ByRestart),
        (C::JournalFence, Some(Halted), Node, ByRestart),
        (C::DrawdownLatch, Some(Reducing), Node, ByOperator),
        (C::HaltFile, Some(Halted), Node, ByOperator),
        (C::GatewayLinkDown, Some(Halted), Account, ByItself),
        (C::VenueLinkDown, Some(Halted), Account, ByItself),
        (C::OrdersHeld, Some(Halted), Account, ByOperator),
        (C::AccountStopped, Some(Halted), Account, ByOperator),
        (C::MountBudgetLatch, Some(Reducing), Mount, ByOperator),
        (C::AwaitingFirstBalance, Some(Reducing), Account, ByItself),
        (C::AwaitingReconcile, Some(Reducing), Account, ByItself),
        (C::Unknown, None, Account, ByOperator),
    ];
    for (cause, step, scope, lift) in table {
        assert_eq!(
            (cause.fixed_state(), cause.scope(), cause.lifts()),
            (step, scope, lift),
            "{cause:?}"
        );
    }
    let by_itself = [
        ArmingBlock::VenueUnreachable,
        ArmingBlock::GatewayUnavailable,
        ArmingBlock::FeedsUnavailable,
        ArmingBlock::FxMarketClosed,
        ArmingBlock::NoGrid,
    ];
    for reason in every_reason() {
        let lift = match reason {
            NotRunningReason::Arming(b) if by_itself.contains(&b.block()) => ByItself,
            NotRunningReason::Arming(b) if b.block() == ArmingBlock::PreflightFailed => ByRestart,
            NotRunningReason::Arming(_) => ByOperator,
            NotRunningReason::RestartRequired => ByRestart,
            NotRunningReason::Restarting => ByItself,
            NotRunningReason::LaneTwinGone
            | NotRunningReason::RestoredWithoutAccount
            | NotRunningReason::Unknown => ByOperator,
        };
        let cause = C::AccountNotRunning(reason);
        let row = (cause.fixed_state(), cause.scope(), cause.lifts());
        assert_eq!(row, (Some(Halted), Account, lift), "{reason:?}");
    }
    assert_eq!(every_cause().len(), table.len() + every_reason().len(), "every cause is pinned");
}

/// A block the account runs under is no reason it does not run, and a held account is its own cause.
#[test]
fn a_not_running_block_is_one_the_account_does_not_run_under() {
    for block in ArmingBlock::ALL {
        assert_eq!(NotRunningBlock::try_from(block).is_ok(), !block.runs(), "{block:?}");
    }
    assert_eq!(
        NotRunningBlock::try_from(ArmingBlock::PaperTier),
        Err(TradingStatusError::BlockRuns(ArmingBlock::PaperTier))
    );
    assert_eq!(
        NotRunningBlock::try_from(ArmingBlock::AccountInactive),
        Ok(NotRunningBlock::ACCOUNT_INACTIVE)
    );
    assert_eq!(
        TradingStatusCause::of_arming(ArmingBlock::OrdersHeld),
        Some(TradingStatusCause::OrdersHeld)
    );
    for running in [ArmingBlock::None, ArmingBlock::PaperTier] {
        assert_eq!(TradingStatusCause::of_arming(running), None, "{running:?}");
    }
    let no_keys = NotRunningBlock::try_from(ArmingBlock::NoCredentials).expect("does not run");
    assert_eq!(
        TradingStatusCause::of_arming(ArmingBlock::NoCredentials),
        Some(TradingStatusCause::AccountNotRunning(NotRunningReason::Arming(no_keys)))
    );
    assert_eq!(no_keys.block(), ArmingBlock::NoCredentials);
}

/// The status holds its two rules by construction: `Active` names no cause, a cause stands at its fixed step
/// (an operator's at the step it said), and nothing else builds.
#[test]
fn a_status_stands_only_at_its_causes_step() {
    let route = route_of(crate::Venue::Bybit);
    let active = TradingStatus::active(route, 7);
    assert_eq!(
        (active.state(), active.cause(), active.route(), active.since_ms()),
        (Active, None, route, 7)
    );
    for cause in every_cause() {
        for state in [Active, Reducing, Halted] {
            let built = TradingStatus::new(route, state, cause, 7);
            let stands = match cause.fixed_state() {
                Some(fixed) => fixed == state,
                None => state != Active,
            };
            assert_eq!(built.is_some(), stands, "{state:?} {cause:?}");
            if let Some(status) = built {
                assert_eq!((status.state(), status.cause()), (state, Some(cause)));
            }
        }
    }
    let unbuildable = TradingStatus::new(route, Halted, TradingStatusCause::AwaitingReconcile, 7);
    assert_eq!(unbuildable, None);
    // `caused` stands a cause at its fixed step, an operator's word at `Halted`, and is what `new` builds there.
    for cause in every_cause() {
        let caused = TradingStatus::caused(route, cause, 7);
        assert_eq!(caused.state(), cause.fixed_state().unwrap_or(Halted), "{cause:?}");
        assert_eq!(Some(caused), TradingStatus::new(route, caused.state(), cause, 7), "{cause:?}");
    }
}

/// The fold: the stricter state wins whatever its cause; at equal strictness the cause harder to lift (by
/// restart over by operator over by itself); then the cause declared later, then the smaller route, so the
/// fold is the same in either order.
#[test]
fn the_stricter_state_wins_then_the_cause_harder_to_lift() {
    use TradingStatusCause as C;
    let route = route_of(crate::Venue::Bybit);
    let active = TradingStatus::active(route, 1);
    let reducing_by_operator = at_its_step(C::DrawdownLatch, 2);
    let halted_by_itself = at_its_step(C::LinkDeadman, 3);
    assert_eq!(active.fold(reducing_by_operator), reducing_by_operator);
    assert_eq!(reducing_by_operator.fold(active), reducing_by_operator);
    assert_eq!(reducing_by_operator.fold(halted_by_itself), halted_by_itself, "strictness first");
    assert_eq!(halted_by_itself.fold(reducing_by_operator), halted_by_itself);

    let (itself, operator, restart) =
        (at_its_step(C::VenueLinkDown, 4), at_its_step(C::HaltFile, 5), at_its_step(C::Fault, 6));
    for (weaker, harder) in [(itself, operator), (operator, restart), (itself, restart)] {
        assert_eq!(weaker.fold(harder), harder, "{weaker:?} under {harder:?}");
        assert_eq!(harder.fold(weaker), harder, "{harder:?} over {weaker:?}");
    }

    // A tie on step and lift: the cause declared later, in either order.
    let (restored, stopped) = (at_its_step(C::Restored, 8), at_its_step(C::AccountStopped, 9));
    assert_eq!(restored.fold(stopped), stopped);
    assert_eq!(stopped.fold(restored), stopped);
    // A tie on the cause too: the smaller route, in either order.
    let okx = TradingStatus::new(route_of(crate::Venue::Okx), Halted, C::HaltFile, 9)
        .expect("at its step");
    let bybit = at_its_step(C::HaltFile, 10);
    assert_eq!(okx.fold(bybit), bybit);
    assert_eq!(bybit.fold(okx), bybit);
    // Every pair folds alike in either order, but a pair equal on all of it (then `self` stands).
    let statuses: Vec<TradingStatus> =
        every_cause().into_iter().map(|c| at_its_step(c, 0)).chain([active]).collect();
    for a in &statuses {
        for b in &statuses {
            if a.rank() != b.rank() || a.route() != b.route() {
                assert_eq!(a.fold(*b), b.fold(*a), "{a:?} with {b:?}");
            }
        }
    }
}

/// Serde: the derive's names (a not-running block as its wire word), a status reads back as itself, and a
/// shape that breaks either rule is refused on the way in.
#[test]
fn a_status_round_trips_and_a_broken_shape_is_refused() {
    let away =
        TradingStatusCause::of_arming(ArmingBlock::GatewayUnavailable).expect("does not run");
    let status =
        TradingStatus::new(route_of(crate::Venue::Bybit), Halted, away, 42).expect("at its step");
    let json = serde_json::to_string(&status).expect("serializes");
    assert_eq!(
        json,
        r#"{"route":"bybit","state":"Halted","cause":{"AccountNotRunning":{"Arming":"gateway_unavailable"}},"since_ms":42}"#
    );
    assert_eq!(serde_json::from_str::<TradingStatus>(&json).expect("reads back"), status);
    let active = TradingStatus::active(route_of(crate::Venue::Bybit), 0);
    let json = serde_json::to_string(&active).expect("serializes");
    assert_eq!(json, r#"{"route":"bybit","state":"Active","cause":null,"since_ms":0}"#);
    assert_eq!(serde_json::from_str::<TradingStatus>(&json).expect("reads back"), active);
    for cause in every_cause() {
        let json = serde_json::to_string(&cause).expect("serializes");
        assert_eq!(serde_json::from_str::<TradingStatusCause>(&json).expect("reads back"), cause);
        let status = at_its_step(cause, 1);
        let json = serde_json::to_string(&status).expect("serializes");
        assert_eq!(serde_json::from_str::<TradingStatus>(&json).expect("reads back"), status);
    }
    for broken in [
        r#"{"route":"bybit","state":"Active","cause":"Fault","since_ms":0}"#,
        r#"{"route":"bybit","state":"Halted","cause":null,"since_ms":0}"#,
        r#"{"route":"bybit","state":"Halted","cause":"AwaitingReconcile","since_ms":0}"#,
        r#"{"route":"bybit","state":"Active","cause":"ANewerCause","since_ms":0}"#,
    ] {
        assert!(serde_json::from_str::<TradingStatus>(broken).is_err(), "{broken}");
    }
    // A cause this build cannot read (a newer node's cause, or a newer reason inside one; a block it runs under named
    // as why it does not) keeps its state. A newer block WORD reads as `ArmingBlock::AdapterFailed`, the block's rule.
    for (newer, state) in [
        (r#"{"route":"bybit","state":"Halted","cause":"ANewerCause","since_ms":5}"#, Halted),
        (
            r#"{"route":"bybit","state":"Reducing","cause":{"ANewer":{"x":1}},"since_ms":5}"#,
            Reducing,
        ),
        (
            r#"{"route":"bybit","state":"Halted","cause":{"AccountNotRunning":"ANewerReason"},"since_ms":5}"#,
            Halted,
        ),
        (
            r#"{"route":"bybit","state":"Halted","cause":{"AccountNotRunning":{"Arming":"orders_held"}},"since_ms":5}"#,
            Halted,
        ),
    ] {
        let status = serde_json::from_str::<TradingStatus>(newer).expect(newer);
        assert_eq!((status.state(), status.cause()), (state, Some(TradingStatusCause::Unknown)));
        assert_eq!(status.since_ms(), 5);
    }
}

/// The route is the account key's word on the wire, `""` for none, so the observe wire keeps its bytes; a labelled
/// account's word reads back as itself, and a word this build does not read (a newer node's venue) as no route.
#[test]
fn a_route_is_its_account_keys_word_or_empty() {
    let none = TradingStatus::default();
    let json = serde_json::to_string(&none).expect("serializes");
    assert_eq!(json, r#"{"route":"","state":"Active","cause":null,"since_ms":0}"#);
    assert_eq!(serde_json::from_str::<TradingStatus>(&json).expect("reads back"), none);
    let demo = AccountRef::from_word("bybit#DEMO").expect("an account key");
    let labelled = TradingStatus::active(Some(demo), 3);
    let json = serde_json::to_string(&labelled).expect("serializes");
    assert_eq!(json, r#"{"route":"bybit#DEMO","state":"Active","cause":null,"since_ms":3}"#);
    assert_eq!(serde_json::from_str::<TradingStatus>(&json).expect("reads back"), labelled);
    let newer = r#"{"route":"anewervenue","state":"Active","cause":null,"since_ms":3}"#;
    assert_eq!(serde_json::from_str::<TradingStatus>(newer).expect(newer).route(), None);
}

/// The policy's default is `Pause`, and its one spelling is the sibling policies' `snake_case`.
#[test]
fn the_not_active_policy_defaults_to_pause() {
    assert_eq!(NotActivePolicy::default(), NotActivePolicy::Pause);
    for (policy, word) in [
        (NotActivePolicy::Pause, "pause"),
        (NotActivePolicy::Stop, "stop"),
        (NotActivePolicy::KeepRunning, "keep_running"),
    ] {
        let json = serde_json::to_string(&policy).expect("serializes");
        assert_eq!(json, format!("\"{word}\""));
        assert_eq!(serde_json::from_str::<NotActivePolicy>(&json).expect("reads back"), policy);
    }
    assert!(serde_json::from_str::<NotActivePolicy>("\"Pause\"").is_err(), "one spelling");
}
