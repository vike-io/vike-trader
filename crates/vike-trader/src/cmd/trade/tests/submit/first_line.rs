//! A bare venue on a session's first line waits for the node's frame (decision 0254).

use super::*;

// -- a bare venue on a session's first line (decision 0254) -----------------------------------------

const FIRST_LINE_KEY: &[u8] = b"DUMMY-observe-key-for-the-first-line-tests";

/// A node that answers the subscribe only after `delay`, with a frame listing two bybit accounts: the session's first
/// line beats it, which is what the CI box measured.
fn node_with_two_bybit_accounts_after(
    delay: std::time::Duration,
) -> (std::net::SocketAddr, std::sync::mpsc::Receiver<Vec<String>>) {
    use vike_tradehub_client::proto::Response;
    use vike_tradehub_client::test_support::fake_node::{features, scripted_node};
    let mut frame = CoreSnapshotWire::empty();
    frame.sequence = 7;
    for account in ["DEMO", "LIVE"] {
        frame.not_running.push(
            serde_json::from_value(serde_json::json!({
                "venue": "bybit", "account": account, "route_key": format!("bybit#{account}"), "reason": "stopped",
            }))
            .expect("a row"),
        );
    }
    scripted_node(FIRST_LINE_KEY, features(&["observe"]), move |_request| {
        std::thread::sleep(delay);
        ("subscribe".to_string(), Response::SnapshotFrame(Box::new(frame.clone())))
    })
}

/// **The first line of a REPL session got `preview:` and the guardrail's REFUSED line instead of the plain refusal**:
/// the frame in hand was the client's placeholder, which shows no accounts. The write path waits for the node's first
/// frame, and the one order gate refuses on it.
#[test]
fn a_bare_venue_on_the_first_line_waits_for_the_frame_and_gets_the_plain_refusal() {
    let (node, _names) = node_with_two_bybit_accounts_after(std::time::Duration::from_millis(300));
    let observe = TradehubCoreHandle::connect(node, FIRST_LINE_KEY).expect("the real handshake");
    let cmd = parse_line("submit bybit BTCUSDT buy 1 @market").unwrap().to_wire_command().unwrap();
    let frame = crate::cmd::trade::write::write_frame(Some(&observe), &cmd).expect("a frame");
    let link = vike_client::order_gate::NodeLink::default();
    let refusal = vike_client::order_gate::judge(&cmd, Default::default(), Ok(&frame), link)
        .expect_err("two accounts of bybit, once the frame is in");
    let why = crate::cmd::trade::write::gate_refusal_line(&refusal);
    assert!(why.starts_with("error [order.edge.bare_venue_of_several_accounts]: "), "{why}");
    assert!(why.contains("bybit/DEMO") && why.contains("bybit/LIVE"), "{why}");
}

/// Only a command that names a venue or states a size waits for the frame: `halt` and a cancel ask nothing of it.
/// (A named book waits too since 2026-11-24: the gate refuses a venue or an account the frame shows the node does not
/// run.)
#[test]
fn a_command_that_names_no_venue_does_not_wait_for_the_frame() {
    let (node, _names) = node_with_two_bybit_accounts_after(std::time::Duration::from_secs(4));
    let observe = TradehubCoreHandle::connect(node, FIRST_LINE_KEY).expect("the real handshake");
    let started = std::time::Instant::now();
    for line in ["halt", "cancel c-9"] {
        let cmd = parse_line(line).unwrap().to_wire_command().unwrap();
        assert!(crate::cmd::trade::write::write_frame(Some(&observe), &cmd).is_err(), "{line}");
    }
    // The first-frame wait's own 2 s, not 1 s: a line that waited spends at least that (the frame is
    // 4 s away), and every second of bound is a second a loaded box may spend.
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
}
