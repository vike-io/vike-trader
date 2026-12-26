//! Why writes are disabled: four causes, four messages.

use super::*;
use std::assert_matches;

// -- why writes are disabled: four causes, four messages ---------------------------------------

/// **The reported defect.** With `tradehub_control` off at the node and a VALID key, a write
/// printed `writes disabled (OBSERVE-ONLY): no <key> — nothing was sent`. The key was
/// present and fine; the node had refused the SCOPE, and had said so — once, at connect time,
/// before scrolling away. The operator was sent hunting for a key that was never the problem.
#[test]
fn a_scope_refusal_never_reports_itself_as_a_missing_key() {
    let denied = HubCallError::AccessDenied(
        "tradehub control auth denied: control disabled on this node".into(),
    );
    let cause = NoControl::from_connect_error(&denied);
    assert_eq!(
        cause,
        NoControl::Refused(
            "error [hub.access.denied]: tradehub control auth denied: control disabled on this node"
                .into()
        )
    );

    let line = cause.refusal_line();
    assert_eq!(line.matches("error [hub.access.denied]: ").count(), 1, "{line}");
    assert_eq!(line.matches("error [").count(), 1, "ONE id: {line}");
    assert!(
        !line.contains(&format!("no {}", hubkeys::DEVICE_KEY_WORDS)),
        "the message must not say the key is absent when the key was presented: {line}"
    );
    assert!(
        line.contains("control disabled on this node"),
        "it must carry the node's own \
             reason, which is the actionable half: {line}"
    );
    assert!(line.contains("tradehub_control"), "…and name the flag that fixes it: {line}");
    assert!(line.contains("nothing was sent"), "every cause must state this: {line}");
}

/// The case the old message WAS right about keeps saying so — the fix must not make the honest
/// path vaguer to make the dishonest one honest.
#[test]
fn an_absent_key_still_says_the_key_is_absent() {
    let line = NoControl::NoKey.refusal_line();
    assert!(line.contains(hubkeys::DEVICE_KEY_WORDS), "{line}");
    assert!(line.contains("settings database"), "it must name the place we looked: {line}");
    assert!(!line.contains("environment"), "the environment is not a source: {line}");
    assert!(line.contains("nothing was sent"), "{line}");
}

/// A transport failure is neither of the above: nothing is known about the key or the node's
/// policy, so the message claims neither. Classified by VARIANT, not by message text — the
/// node is free to reword its reason, and `AccessDenied` is the one variant the handshake
/// maps `Response::AuthDenied` to.
#[test]
fn an_unreachable_node_blames_neither_the_key_nor_the_node_policy() {
    let refused = HubCallError::NotSent(std::io::Error::new(
        std::io::ErrorKind::ConnectionRefused,
        "Connection refused",
    ));
    let cause = NoControl::from_connect_error(&refused);
    assert_matches!(cause, NoControl::Unreachable(_), "{cause:?}");

    let line = cause.refusal_line();
    assert!(!line.contains(&format!("no {}", hubkeys::DEVICE_KEY_WORDS)), "{line}");
    assert!(!line.contains("tradehub_control"), "nothing is known about the node's flag: {line}");
    assert!(line.contains("Connection refused") && line.contains("nothing was sent"), "{line}");
}

/// **An older node or a version skew on the control connect is the node ANSWERING**: it is told to
/// upgrade a side, never to turn the node's flag on, and it exits 1 like a refused scope, where it used
/// to read as unreachable and exit 3, the rung a wrapper retries forever.
#[test]
fn an_older_node_or_a_skew_is_incompatible_and_exits_failed() {
    let older = HubCallError::NotOffered {
        feature: "person-auth".into(),
        text: "this hub does not advertise `person-auth` (an older hub)".into(),
    };
    let skew = HubCallError::Protocol(
        "tradehub protocol version mismatch: client speaks 5, server speaks 4".into(),
    );
    for e in [older, skew] {
        let cause = NoControl::from_connect_error(&e);
        assert_eq!(cause, NoControl::Incompatible(e.to_string()));
        assert_eq!(cause.exit(), crate::exit::Exit::Failed, "{e:?}");
        assert_eq!(
            cause.refusal_line(),
            format!(
                "writes disabled: the node answered the control connect, but this build cannot \
                 use it ({e}) — upgrade the node or this box, whichever is older — nothing was sent"
            )
        );
    }
    let denied = NoControl::from_connect_error(&HubCallError::AccessDenied("no".into()));
    assert_eq!(denied.exit(), crate::exit::Exit::Failed);
    let dial = HubCallError::NotSent(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
    assert_eq!(NoControl::from_connect_error(&dial).exit(), crate::exit::Exit::Connect);
}

/// The four are genuinely different ACTIONS — put a key in the store / turn the node's flag on /
/// upgrade a side / fix the network — so no two may print the same line.
#[test]
fn the_four_causes_print_four_different_lines() {
    let lines = [
        NoControl::NoKey.refusal_line(),
        NoControl::Refused("control disabled on this node".into()).refusal_line(),
        NoControl::Incompatible("version mismatch".into()).refusal_line(),
        NoControl::Unreachable("Connection refused".into()).refusal_line(),
    ];
    for (i, a) in lines.iter().enumerate() {
        for b in lines.iter().skip(i + 1) {
            assert_ne!(a, b, "two distinct causes print the same message");
        }
    }
}
