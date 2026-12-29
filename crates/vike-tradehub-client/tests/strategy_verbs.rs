//! Feature negotiation for the STRATEGY verbs (split-plane B4) and their later shapes (mount verbs,
//! addressed params, the params read, the bracket): the client REFUSES CLIENT-SIDE, with nothing on
//! the wire after the handshake, against a node whose `Welcome.features` does not advertise the
//! verb's capability, and works normally against one that does.
//!
//! Why a feature string instead of a `NODE_PROTO_VERSION` bump: the version is folded into the
//! signed auth MAC, so a bump breaks the handshake against every running node. These tests drive the
//! REAL client paths ([`strategy_status`], [`TradehubControlHandle`], [`preview_command`]) against
//! `src/test_support/strategy_node.rs`'s scripted node, so the refusal assertion is "the node saw NOTHING",
//! not merely "the call errored". The account-scoped shapes live in `account_negotiation.rs`.

use vike_hub_protocol::call::HubCallError;
use vike_tradehub_client::proto::{
    FEATURE_MOUNT_VERBS, FEATURE_PARAMS_BY_MOUNT, FEATURE_STRATEGY_PARAMS, FEATURE_STRATEGY_VERBS,
    Response,
};
use vike_tradehub_client::test_support::strategy_node::{
    KEY, canned_status, mount_strategy, old_node_features, scripted_node, scripted_node_answering,
    todays_node_features,
};
use vike_tradehub_client::tradehub_handle::strategy_params;
use vike_tradehub_client::{
    CommandOutcome, CommandRefusal, ControlRejected, TradehubControlHandle, preview_command,
    strategy_status, wire::CommandWire,
};

/// A `CommandWire::UpdateParams` for the scripted exchanges.
fn update_params() -> CommandWire {
    CommandWire::UpdateParams {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        mount_id: None,
        params: serde_json::json!({"SpreadMaker": {"qty": 2.0}}),
    }
}

/// ⚠ THE REFUSAL: `strategy_status` against a node that does not advertise the feature errors
/// [`HubCallError::NotOffered`] naming the capability — and the node received NOTHING after
/// the handshake (no frame went on the wire).
#[test]
fn strategy_status_is_refused_client_side_against_an_old_node() {
    let (addr, report) = scripted_node(old_node_features());
    let err = strategy_status(addr, KEY).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(FEATURE_STRATEGY_VERBS),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// …and against a node that DOES advertise it, the same call round-trips the canned status.
#[test]
fn strategy_status_round_trips_when_advertised() {
    let mut features = old_node_features();
    features.push(FEATURE_STRATEGY_VERBS.into());
    let (addr, report) = scripted_node(features);
    let status = strategy_status(addr, KEY).expect("advertised ⇒ served");
    assert_eq!(status, canned_status());
    assert_eq!(report.recv().expect("report"), vec!["StrategyStatus".to_string()]);
}

/// …and the answer crosses IN NUMBERS (protocol 6: `Response::StrategyStatus` is self-contained, its tree beside its own
/// names), read back as the very canned status; the structured params read is the same exchange.
#[test]
fn strategy_status_round_trips_in_numbers() {
    let mut features = old_node_features();
    features.push(FEATURE_STRATEGY_PARAMS.into());
    let (addr, report) = scripted_node(features);
    assert_eq!(strategy_params(addr, KEY).expect("served"), canned_status());
    assert_eq!(report.recv().expect("report"), vec!["StrategyStatus".to_string()]);
    let wire = serde_json::to_value(Response::StrategyStatus(Box::new(canned_status())))
        .expect("the reply as it crosses");
    assert!(wire["StrategyStatus"]["names"]["process"].is_u64(), "its own names: {wire}");
    assert!(wire["StrategyStatus"]["status"]["mounts"][0]["venue"].is_u64(), "in numbers: {wire}");
}

/// ⚠ THE WRITE-SIDE REFUSAL: `UpdateParams` through a [`TradehubControlHandle`] connected to an old
/// node is [`ControlRejected::UnsupportedByHub`] — refused before the queue, so the node receives
/// NOTHING after the handshake.
#[test]
fn update_params_is_refused_client_side_against_an_old_node() {
    let (addr, report) = scripted_node(old_node_features());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    let refused = handle.try_command(update_params());
    assert_eq!(refused, Err(ControlRejected::UnsupportedByHub));
    drop(handle); // hang up so the scripted node reports
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// The gate is VERB-specific, not connection-wide: on that same old node a pre-B4 command (Cancel)
/// still sends and acks — `required_feature`'s `None` arm.
#[test]
fn pre_b4_verbs_still_flow_to_an_old_node() {
    let (addr, report) = scripted_node(old_node_features());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let ticket = handle.try_command(CommandWire::Cancel("c-1".into())).expect("not feature-gated");
    let outcome = handle.await_outcome(ticket, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// The per-call preview path enforces the SAME gate: previewing an `UpdateParams` against an old
/// node is refused client-side (the node could only answer "undecodable request", not a verdict).
#[test]
fn preview_of_update_params_is_refused_client_side_against_an_old_node() {
    let (addr, report) = scripted_node(old_node_features());
    let err = preview_command(addr, KEY, &update_params()).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// The same update NAMING a mount (`maker-b`): the shape that needs [`FEATURE_PARAMS_BY_MOUNT`].
fn addressed_update_params() -> CommandWire {
    let CommandWire::UpdateParams { venue, symbol, interval, params, .. } = update_params() else {
        unreachable!("update_params() builds an UpdateParams");
    };
    CommandWire::UpdateParams { venue, symbol, interval, mount_id: Some("maker-b".into()), params }
}

/// A node that serves the strategy verbs but PREDATES the mount id: it decodes an addressed
/// `UpdateParams`, drops the `mount_id` and retunes the FIRST mount on the series.
fn strategy_verbs_node_without_mount_ids() -> Vec<String> {
    let mut features = old_node_features();
    features.push(FEATURE_STRATEGY_VERBS.into());
    features
}

/// ⚠ THE WRITE-SIDE REFUSAL FOR THE MOUNT ID: an `UpdateParams` that NAMES a mount, against a node
/// advertising `strategy-verbs` but not `strategy-params-mount`, is
/// [`ControlRejected::UnsupportedByHub`] before the queue, and the node receives NOTHING: that
/// node would quietly retune the wrong mount behind a normal Ack.
#[test]
fn an_addressed_update_params_is_refused_client_side_without_the_mount_capability() {
    let (addr, report) = scripted_node(strategy_verbs_node_without_mount_ids());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(
        handle.try_command(addressed_update_params()),
        Err(ControlRejected::UnsupportedByHub)
    );
    drop(handle); // hang up so the scripted node reports
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// The per-call preview path enforces the SAME gate for the addressed shape.
#[test]
fn preview_of_an_addressed_update_params_is_refused_client_side_without_the_mount_capability() {
    let (addr, report) = scripted_node(strategy_verbs_node_without_mount_ids());
    let err = preview_command(addr, KEY, &addressed_update_params())
        .expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(FEATURE_PARAMS_BY_MOUNT),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// The gate is SHAPE-specific: on that same node an UNADDRESSED update (the pre-field frame, which
/// carries no `mount_id` key) still sends and acks - `required_feature`'s plain `UpdateParams` arm -
/// and an addressed one flows once the node advertises the capability.
#[test]
fn only_the_addressed_shape_needs_the_mount_capability() {
    let (addr, report) = scripted_node(strategy_verbs_node_without_mount_ids());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let ticket = handle.try_command(update_params()).expect("unaddressed: strategy-verbs suffices");
    assert_eq!(
        handle.await_outcome(ticket, std::time::Duration::from_secs(5)),
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);

    let mut features = strategy_verbs_node_without_mount_ids();
    features.push(FEATURE_PARAMS_BY_MOUNT.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let ticket =
        handle.try_command(addressed_update_params()).expect("advertised: addressed flows");
    assert_eq!(
        handle.await_outcome(ticket, std::time::Duration::from_secs(5)),
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// ⚠ THE B5 GATE IS ITS OWN CAPABILITY: against a B4-era node (`strategy-verbs` but not
/// `strategy-mount-verbs`) the mount verbs are refused client-side, nothing on the wire; riding the
/// B4 string would send a variant that node cannot decode.
#[test]
fn mount_verbs_are_refused_client_side_against_a_b4_node() {
    let mut features = old_node_features();
    features.push(FEATURE_STRATEGY_VERBS.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(handle.try_command(mount_strategy()), Err(ControlRejected::UnsupportedByHub));
    assert_eq!(
        handle.try_command(CommandWire::UnmountStrategy {
            controller_id: "grid-a".into(),
            position: vike_model::UnmountPosition::Keep
        }),
        Err(ControlRejected::UnsupportedByHub)
    );
    drop(handle);
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// …and against a node advertising [`FEATURE_MOUNT_VERBS`], both mount verbs send and ack.
#[test]
fn mount_verbs_flow_when_advertised() {
    let mut features = old_node_features();
    features.push(FEATURE_STRATEGY_VERBS.into());
    features.push(FEATURE_MOUNT_VERBS.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t1 = handle.try_command(mount_strategy()).expect("advertised ⇒ sent");
    let outcome = handle.await_outcome(t1, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    let t2 = handle
        .try_command(CommandWire::UnmountStrategy {
            controller_id: "grid-a".into(),
            position: vike_model::UnmountPosition::Keep,
        })
        .expect("advertised ⇒ sent");
    let outcome = handle.await_outcome(t2, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string(), "Command".to_string()]);
}

/// ⚠ THE PARAMS-READ GATE IS ITS OWN CAPABILITY. A node advertising `strategy-verbs` but not
/// `strategy-params` ANSWERS a `StrategyStatus` with rows whose new fields `#[serde(default)]` fills
/// in as empty, indistinguishable from "these mounts publish no typed params": a plausible wrong
/// answer, not an undecodable frame. Same refusal shape: `Unsupported`, naming the capability, and
/// **the node saw NOTHING after the handshake**.
#[test]
fn the_params_read_is_refused_client_side_against_a_node_without_the_capability() {
    let mut features = old_node_features();
    features.push(FEATURE_STRATEGY_VERBS.into()); // the node CAN answer StrategyStatus...
    let (addr, report) = scripted_node(features); // ...but does not advertise strategy-params
    let err = strategy_params(addr, KEY).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(FEATURE_STRATEGY_PARAMS),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// …and against a node that DOES advertise it, the same call round-trips the canned status,
/// carrying both new halves: the addressing key a `CommandWire::UpdateParams` targets, and the
/// typed bag it takes back.
#[test]
fn the_params_read_round_trips_when_advertised() {
    let mut features = old_node_features();
    features.push(FEATURE_STRATEGY_VERBS.into());
    features.push(FEATURE_STRATEGY_PARAMS.into());
    let (addr, report) = scripted_node(features);
    let status = strategy_params(addr, KEY).expect("advertised ⇒ served");
    assert_eq!(status, canned_status());
    let row = status.mounts.first().expect("one mounted strategy");
    assert_eq!(
        (row.venue, row.symbol, row.interval),
        (Some("binance".into()), Some("BTCUSDT".into()), Some("1m".into()))
    );
    assert_eq!(row.typed_params, Some(serde_json::json!({"SpreadMaker": {"qty": 1.0}})));
    // The verb rides the EXISTING request — no new `Request` variant, so an old node's decoder is
    // never handed a frame it cannot parse; the negotiation alone is what stops the send.
    assert_eq!(report.recv().expect("report"), vec!["StrategyStatus".to_string()]);
}

// ---------------------------------------------------------------------------------------------
// The TP/SL BRACKET — a DECODE capability, the `strategy-mount-verbs` argument
// ---------------------------------------------------------------------------------------------

/// A bracket every test below sends: a limit entry with its stop-loss and take-profit.
fn bracket() -> CommandWire {
    vike_tradehub_client::test_support::commands::bracket("BTCUSDT", 95.0)
}

/// ⚠ **Against today's node minus `bracket`, the verb is refused client-side and NOTHING is sent.**
/// That node cannot decode the variant, so it would only answer "undecodable request"; the
/// refusal here is what names the missing capability instead.
#[test]
fn a_bracket_is_refused_client_side_against_a_node_without_the_bracket_capability() {
    let (addr, report) = scripted_node(todays_node_features());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(handle.try_command(bracket()), Err(ControlRejected::UnsupportedByHub));
    drop(handle);
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// The per-call dry-run applies the same gate, and its error names the word.
#[test]
fn a_bracket_preview_is_refused_client_side_against_a_node_without_the_bracket_capability() {
    let (addr, report) = scripted_node(todays_node_features());
    let err = preview_command(addr, KEY, &bracket()).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_BRACKET),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// ⚠ **The release, without which the tests above are satisfied by a client that refuses every
/// bracket for ever.** A node advertising `bracket` receives the frame.
#[test]
fn a_bracket_flies_to_a_node_advertising_the_bracket_capability() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_BRACKET.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(bracket()).expect("advertised: the frame flies");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// [`bracket`] naming `account`.
fn bracket_on(account: &str) -> CommandWire {
    match bracket() {
        CommandWire::Bracket(b) => {
            CommandWire::Bracket(vike_tradehub_client::wire::OrderBracketWire {
                account: Some(account.to_string()),
                ..b
            })
        }
        other => unreachable!("{other:?}"),
    }
}

/// ⚠ **A bracket NAMING an account is refused client-side against a node that advertises only
/// `bracket`**, `DEFAULT` included, and NOTHING is sent. Such a node (every release before the field)
/// refuses the unknown key at decode, which is loud but is a decode error, not the missing capability
/// the operator needs named; and no node may be told "bracket" is enough to name a book.
#[test]
fn a_labelled_bracket_is_refused_client_side_against_a_node_without_the_account_word() {
    for account in ["PERP", "DEFAULT"] {
        let mut features = todays_node_features();
        features.push(vike_tradehub_client::proto::FEATURE_BRACKET.into());
        let (addr, report) = scripted_node(features);
        let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
        assert_eq!(
            handle.try_command(bracket_on(account)),
            Err(ControlRejected::UnsupportedByHub),
            "{account}"
        );
        drop(handle);
        let seen = report.recv().expect("scripted node reports");
        assert!(seen.is_empty(), "{account}: NOTHING may be sent, saw: {seen:?}");
    }
}

/// The complement, without which the test above is satisfied by refusing every bracket: on that SAME
/// node an ACCOUNT-LESS bracket still flies (its frame is byte-identical to the pre-field one).
#[test]
fn an_account_less_bracket_still_flows_against_a_node_without_the_account_word() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_BRACKET.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(bracket()).expect("account-less ⇒ owes only `bracket`");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// …and a node advertising the account word receives the labelled bracket, and its preview names
/// the word against a node that does not.
#[test]
fn a_labelled_bracket_flows_when_the_account_word_is_advertised() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_BRACKET.into());
    features.push(vike_tradehub_client::proto::FEATURE_BRACKET_ACCOUNT.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(bracket_on("PERP")).expect("advertised ⇒ sent");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);

    let mut only_bracket = todays_node_features();
    only_bracket.push(vike_tradehub_client::proto::FEATURE_BRACKET.into());
    let (addr, report) = scripted_node(only_bracket);
    let err = preview_command(addr, KEY, &bracket_on("PERP")).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_BRACKET_ACCOUNT),
        "the refusal names the missing word: {err}"
    );
    assert!(report.recv().expect("scripted node reports").is_empty(), "nothing sent");
}

/// [`bracket`] naming its group stem (decision 0270), and `account` when one is given.
fn bracket_with_stem(account: Option<&str>) -> CommandWire {
    match bracket() {
        CommandWire::Bracket(b) => {
            CommandWire::Bracket(vike_tradehub_client::wire::OrderBracketWire {
                account: account.map(str::to_string),
                order_client_id: Some("C000007k3x9q2m7d1p4".into()),
                ..b
            })
        }
        other => unreachable!("{other:?}"),
    }
}

/// ⚠ **A bracket naming its group STEM is refused client-side against a node without `bracket-stem`**, with or
/// without an account and against a node that serves `bracket-account`, and NOTHING is sent (such a node refuses
/// the key at decode); the preview names the word. A node advertising it receives the frame.
#[test]
fn a_stem_bracket_is_refused_client_side_without_its_word_and_flies_with_it() {
    let mut without = todays_node_features();
    without.push(vike_tradehub_client::proto::FEATURE_BRACKET.into());
    without.push(vike_tradehub_client::proto::FEATURE_BRACKET_ACCOUNT.into());
    for account in [None, Some("PERP")] {
        let (addr, report) = scripted_node(without.clone());
        let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
        assert_eq!(
            handle.try_command(bracket_with_stem(account)),
            Err(ControlRejected::UnsupportedByHub),
            "{account:?}"
        );
        drop(handle);
        assert!(report.recv().expect("report").is_empty(), "{account:?}: nothing sent");
    }
    let (addr, report) = scripted_node(without.clone());
    let err =
        preview_command(addr, KEY, &bracket_with_stem(None)).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_BRACKET_STEM),
        "the refusal names the missing word: {err}"
    );
    assert!(report.recv().expect("scripted node reports").is_empty(), "nothing sent");

    let mut with = without;
    with.push(vike_tradehub_client::proto::FEATURE_BRACKET_STEM.into());
    let (addr, report) = scripted_node(with);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(bracket_with_stem(Some("PERP"))).expect("advertised ⇒ sent");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// The operator's per-venue resume (decision 0180), `venue-resume`: a node that predates the verb
/// cannot decode the variant, so the client refuses it locally, names the word in a preview, and
/// sends NOTHING; a node advertising the word receives the frame.
fn resume_venue() -> CommandWire {
    CommandWire::ResumeVenue { venue: "bybit".into(), force: false }
}

#[test]
fn a_resume_venue_is_refused_client_side_against_a_node_without_the_capability() {
    let (addr, report) = scripted_node(todays_node_features());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(handle.try_command(resume_venue()), Err(ControlRejected::UnsupportedByHub));
    drop(handle);
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");

    let (addr, report) = scripted_node(todays_node_features());
    let err = preview_command(addr, KEY, &resume_venue()).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_VENUE_RESUME),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// The release, without which the test above is satisfied by a client that refuses the verb for ever.
#[test]
fn a_resume_venue_flies_to_a_node_advertising_the_capability() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_VENUE_RESUME.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(resume_venue()).expect("advertised: the frame flies");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// The account-scoped trading state, `account-trading-state`: a node that predates it cannot decode the
/// variant, so the client refuses locally, names the word, and sends NOTHING (never the node-wide
/// `SetTradingState` as a stand-in); a node advertising the word receives the frame.
fn account_state() -> CommandWire {
    CommandWire::SetAccountTradingState {
        venue: "binance".into(),
        account: Some("ALT".into()),
        state: vike_model::TradingState::Active,
    }
}

#[test]
fn an_account_state_is_refused_client_side_against_a_node_without_the_capability() {
    let (addr, report) = scripted_node(todays_node_features());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(handle.try_command(account_state()), Err(ControlRejected::UnsupportedByHub));
    drop(handle);
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");

    let (addr, report) = scripted_node(todays_node_features());
    let err = preview_command(addr, KEY, &account_state()).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_ACCOUNT_TRADING_STATE),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

#[test]
fn an_account_state_flies_to_a_node_advertising_the_capability() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_ACCOUNT_TRADING_STATE.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(account_state()).expect("advertised: the frame flies");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// The give-back of an admitted symbol, `unadmit-symbol` (decision 0205): a node that predates it cannot decode
/// the variant, so the client refuses locally, names the word, and sends NOTHING; a node advertising the word
/// receives the frame.
fn unadmit_symbol() -> CommandWire {
    CommandWire::UnadmitSymbol {
        venue: "binance".into(),
        account: Some("ALT".into()),
        symbol: "ETHUSDT.P".into(),
    }
}

#[test]
fn an_unadmit_is_refused_client_side_against_a_node_without_the_capability() {
    let (addr, report) = scripted_node(todays_node_features());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(handle.try_command(unadmit_symbol()), Err(ControlRejected::UnsupportedByHub));
    drop(handle);
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");

    let (addr, report) = scripted_node(todays_node_features());
    let err = preview_command(addr, KEY, &unadmit_symbol()).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_UNADMIT_SYMBOL),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

#[test]
fn an_unadmit_flies_to_a_node_advertising_the_capability() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_UNADMIT_SYMBOL.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(unadmit_symbol()).expect("advertised: the frame flies");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// The un-latch of one mount's budget, `mount-unlatch` (decision 0239): a node that predates it cannot decode the
/// variant, so the client refuses locally, names the word, and sends NOTHING; a node advertising the word
/// receives the frame.
fn unlatch_mount() -> CommandWire {
    CommandWire::UnlatchMount { mount_id: "binance__BTCUSDT__1m".into() }
}

#[test]
fn an_unlatch_is_refused_client_side_against_a_node_without_the_capability() {
    let (addr, report) = scripted_node(todays_node_features());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(handle.try_command(unlatch_mount()), Err(ControlRejected::UnsupportedByHub));
    drop(handle);
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");

    let (addr, report) = scripted_node(todays_node_features());
    let err = preview_command(addr, KEY, &unlatch_mount()).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_MOUNT_UNLATCH),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// **A stop-and-close is refused client-side against a node without `mount-close`**: such a node decodes the frame,
/// drops the `position` key it does not know and unmounts KEEPING the position behind a normal Ack, so nothing is sent.
/// A plain unmount writes no key and still flies on `strategy-mount-verbs` alone.
#[test]
fn an_unmount_close_is_refused_client_side_against_a_node_without_the_capability() {
    use vike_model::UnmountPosition::{Close, Keep};
    let unmount =
        |position| CommandWire::UnmountStrategy { controller_id: "grid-a".into(), position };
    let mut features = todays_node_features();
    features.push(FEATURE_MOUNT_VERBS.into());

    let (addr, report) = scripted_node(features.clone());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(handle.try_command(unmount(Close)), Err(ControlRejected::UnsupportedByHub));
    drop(handle);
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");

    let (addr, report) = scripted_node(features.clone());
    let err = preview_command(addr, KEY, &unmount(Close)).expect_err("must refuse client-side");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_MOUNT_CLOSE),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");

    let (addr, report) = scripted_node(features.clone());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(unmount(Keep)).expect("a plain unmount owes no new word");
    assert!(handle.await_outcome(t, std::time::Duration::from_secs(5)).is_some());
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);

    features.push(vike_tradehub_client::proto::FEATURE_MOUNT_CLOSE.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(unmount(Close)).expect("advertised: the close flies");
    assert!(handle.await_outcome(t, std::time::Duration::from_secs(5)).is_some());
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

#[test]
fn an_unlatch_flies_to_a_node_advertising_the_capability() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_MOUNT_UNLATCH.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(unlatch_mount()).expect("advertised: the frame flies");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// The operator's cancel of one held `UnknownOrder` row (decision 0196 rule (b)), `recon-cancel`: a
/// node that predates the verb cannot decode the variant, so the client refuses it locally (even
/// from a node that advertises `recon-verbs`), names the word in a preview, and sends NOTHING; a
/// node advertising the word receives the frame.
fn reconcile_cancel() -> CommandWire {
    CommandWire::ReconcileCancel { id: 9 }
}

#[test]
fn a_reconcile_cancel_is_refused_client_side_against_a_node_without_the_capability() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_RECONCILE_VERBS.into());
    let (addr, report) = scripted_node(features.clone());
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake still succeeds");
    assert_eq!(handle.try_command(reconcile_cancel()), Err(ControlRejected::UnsupportedByHub));
    drop(handle);
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");

    let (addr, report) = scripted_node(features);
    let err = preview_command(addr, KEY, &reconcile_cancel()).expect_err("must refuse client-side");
    assert!(matches!(err, HubCallError::NotOffered { .. }), "{err:?}");
    assert!(
        err.to_string().contains(vike_tradehub_client::proto::FEATURE_RECONCILE_CANCEL),
        "the refusal names the missing capability: {err}"
    );
    let seen = report.recv().expect("scripted node reports");
    assert!(seen.is_empty(), "NOTHING may be sent after auth on a refusal, saw: {seen:?}");
}

/// The release, without which the test above is satisfied by a client that refuses the verb for ever.
#[test]
fn a_reconcile_cancel_flies_to_a_node_advertising_the_capability() {
    let mut features = todays_node_features();
    features.push(vike_tradehub_client::proto::FEATURE_RECONCILE_CANCEL.into());
    let (addr, report) = scripted_node(features);
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let t = handle.try_command(reconcile_cancel()).expect("advertised: the frame flies");
    let outcome = handle.await_outcome(t, std::time::Duration::from_secs(5));
    assert_eq!(
        outcome,
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    drop(handle);
    assert_eq!(report.recv().expect("report"), vec!["Command".to_string()]);
}

/// ⚠ **A CLIENT-side refusal reaches the status strip's latch, and stays there until dismissed.**
/// `try_command`'s refusal latches nothing by itself (the worker never sees the command) and the
/// desktop's status line is rewritten every frame, so `latch_client_refusal` writes the one channel
/// that persists, under a node refusal's rules: an ACCEPTED command does not clear it, a later
/// refusal replaces it, and only `clear_last_error` empties it.
#[test]
fn a_client_side_refusal_latches_until_dismissed_and_a_node_refusal_replaces_it() {
    let (addr, report) = scripted_node_answering(todays_node_features(), |n| match n {
        0 => Response::Ack { order_client_id: String::new(), notes: Vec::new(), emulated: None },
        _ => Response::Error("the node refused this one".into()),
    });
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let wait = std::time::Duration::from_secs(5);

    assert_eq!(handle.try_command(bracket()), Err(ControlRejected::UnsupportedByHub));
    assert_eq!(handle.last_error(), None, "the refusal alone latches nothing: the I-1 trap");
    handle.latch_client_refusal("TP/SL bracket NOT sent".into());
    assert_eq!(handle.last_error().as_deref(), Some("TP/SL bracket NOT sent"));

    let accepted = handle.try_command(CommandWire::Cancel("c-1".into())).expect("not gated");
    assert_eq!(
        handle.await_outcome(accepted, wait),
        Some(vike_tradehub_client::CommandOutcome::Accepted {
            order_client_id: String::new(),
            notes: Vec::new()
        })
    );
    assert_eq!(
        handle.last_error().as_deref(),
        Some("TP/SL bracket NOT sent"),
        "an accepted command does not clear the latch: only the operator's dismissal does"
    );

    let refused = handle.try_command(CommandWire::Cancel("c-2".into())).expect("not gated");
    assert_eq!(
        handle.await_outcome(refused, wait),
        Some(vike_tradehub_client::CommandOutcome::Refused(CommandRefusal::Text(
            "the node refused this one".into()
        )))
    );
    assert_eq!(
        handle.last_error().as_deref(),
        Some("the node refused this one"),
        "a later refusal of either kind replaces the latch"
    );

    handle.clear_last_error();
    assert_eq!(handle.last_error(), None);
    drop(handle);
    assert_eq!(
        report.recv().expect("report"),
        vec!["Command".to_string(), "Command".to_string()],
        "the refused bracket never reached the node"
    );
}

/// **A command's refusal keeps the node's frame, and the worker decides NOT NOW once**: a busy core's frame (by its
/// id) and an older node's busy words are both [`CommandOutcome::NotNow`], a refusal in words alone is
/// [`CommandOutcome::Refused`], and the latch holds the one wording.
#[test]
fn a_busy_frame_is_kept_whole_and_reads_not_now() {
    use vike_tradehub_client::proto::BUSY_ERROR;
    use vike_tradehub_client::refusals::RefusalTradehub;
    let (addr, _report) = scripted_node_answering(todays_node_features(), |n| match n {
        0 => Response::Refused(RefusalTradehub::Busy.into()),
        1 => Response::Error(BUSY_ERROR.into()),
        _ => Response::Error("the node refused this one".into()),
    });
    let handle = TradehubControlHandle::connect(addr, KEY).expect("handshake");
    let wait = std::time::Duration::from_secs(5);
    let next_outcome = || {
        let ticket = handle.try_command(CommandWire::Cancel("c-1".into())).expect("not gated");
        handle.await_outcome(ticket, wait)
    };
    // The frame as it crossed (SPEC_NO_TEXT §4): its id and its error, its words rendered from that error.
    let busy = CommandRefusal::Frame(vike_hub_protocol::refusal::HubRefusal {
        text: String::new(),
        ..RefusalTradehub::Busy.into()
    });
    assert_eq!(next_outcome(), Some(CommandOutcome::NotNow(busy.clone())));
    assert_eq!(handle.last_error(), Some(busy.to_string()));
    assert_eq!(
        next_outcome(),
        Some(CommandOutcome::NotNow(CommandRefusal::Text(BUSY_ERROR.into())))
    );
    assert_eq!(
        next_outcome(),
        Some(CommandOutcome::Refused(CommandRefusal::Text("the node refused this one".into())))
    );
}
