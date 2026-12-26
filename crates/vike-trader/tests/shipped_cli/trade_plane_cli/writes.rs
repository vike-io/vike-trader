//! A book on a WRITE verb, over the shipped binary and a real node: where each write is refused.

use super::*;

// -------------------------------------------------------------------------------------------
// A book on a WRITE verb, over the SHIPPED BINARY and a REAL node — after stage 5.
//
// ⚠ This section held ONE test, `order_submit_refuses_a_labelled_book_before_anything_is_sent`, and
// it pinned the CLI's own local refusal of a labelled book (a selector function,
// `refuse_an_unroutable_account`, which refused before a key resolved or a socket opened, naming
// the node's then-missing `OrderRequest::account` as the cause). Stage 5 of
// `docs/superpowers/specs/2026-09-22-the-order-payload-names-its-account-design.md` DELETED that
// refusal on 2026-09-26, once this branch carried main's node half. Deleting a refusal is only safe
// if every case it covered is still refused SOMEWHERE, and "the refusal moved" is a claim about a
// process boundary — so each case below is measured against a genuine paper `vike-tradehub`, never
// a mock that would have to invent the refusal it asserts.
// -------------------------------------------------------------------------------------------

/// Run one one-shot write against the fixture node, with the device key the fixture's settings
/// directory holds. `--yes` skips the confirm prompt (a child process has no terminal).
fn write_against(addr: &str, settings: &str, verb: &[&str]) -> Output {
    let mut args = vec!["trade"];
    args.extend_from_slice(verb);
    args.extend_from_slice(&["--node", addr, "--yes"]);
    run(&args, &[("VIKE_SETTINGS_DIR", settings)])
}

/// One order on the fixture's book, seen on a fresh observe connection: the node has now published its accounts,
/// which is what a door counting them needs.
fn warm_up(addr: std::net::SocketAddr, address_str: &str, settings_str: &str) {
    let observer = vike_tradehub_client::TradehubCoreHandle::connect(
        addr,
        json_read_fixture::OBSERVE_KEY.as_bytes(),
    )
    .expect("observe connect");
    let warm = write_against(
        address_str,
        settings_str,
        &[
            "order",
            "submit",
            json_read_fixture::VENUE,
            json_read_fixture::TOKEN,
            "buy",
            "1",
            "@market",
        ],
    );
    assert_eq!(
        warm.status.code(),
        Some(0),
        "the warm-up order must be accepted, or the fixture is wrong; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&warm.stdout),
        String::from_utf8_lossy(&warm.stderr)
    );
    assert!(
        wait_until(Duration::from_secs(10), || !observer.snapshot().orders.is_empty()),
        "the warm-up order never reached the node's snapshot"
    );
}

/// A labelled `submit` naming an account the node does NOT hold is refused by the ONE ORDER GATE on this side
/// (`vike_client::order_gate::judge`, D5 of 2026-11-24: the MCP's rule, and the CLI's since), once the node's frame
/// shows the accounts it runs: [`Exit::Refused`], `order.edge.account_not_mounted`, and nothing reaches the node's
/// book. Until that day the CLI sent it and the node's edge refused it (`crates/vike-tradehub/src/server/refusal.rs`'s
/// `account_refusal`, still the backstop for a frame this side could not read). The fixture node, built from this
/// tree, advertises `account-scoped-submit`; the test after this one is the node that does not.
///
/// ⚠ **The warm-up is load-bearing, not tidiness.** That edge gate treats an EMPTY engine roster
/// as UNKNOWN rather than refusing (a core publishes only when its state goes dirty, and a gate that
/// refused on an empty roster would refuse everything a feed-less node ever received). So the case
/// runs only after a real order on the DEFAULT book has been seen on a fresh observe connection —
/// the same discipline `tests/shipped_cli/exit_codes.rs`'s `a_node_rejection_is_five` measured the need for.
///
/// Replaces half of `order_submit_refuses_a_labelled_book_before_anything_is_sent` (this section's
/// header). A HELD labelled account is the other half of stage 3's promise — routed rather than
/// refused — and a single-account fixture has no second book to prove it on; that is pinned
/// node-side, over a real two-engine core, by
/// `crates/vike-core/src/runtime/tests/mount_account/account_field/payload_account.rs`'s
/// `a_labelled_order_reaches_the_named_engine_and_only_it`.
#[test]
fn a_labelled_submit_for_an_unheld_account_is_refused_by_the_one_order_gate() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let observer = vike_tradehub_client::TradehubCoreHandle::connect(
        addr,
        json_read_fixture::OBSERVE_KEY.as_bytes(),
    )
    .expect("observe connect");

    let warm = write_against(
        &address_str,
        settings_str,
        &[
            "order",
            "submit",
            json_read_fixture::VENUE,
            json_read_fixture::TOKEN,
            "buy",
            "1",
            "@market",
        ],
    );
    assert_eq!(
        warm.status.code(),
        Some(0),
        "the warm-up order on the DEFAULT book must be accepted, or the fixture is wrong rather \
         than the case under test; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&warm.stdout),
        String::from_utf8_lossy(&warm.stderr)
    );
    assert!(
        wait_until(Duration::from_secs(10), || !observer.snapshot().orders.is_empty()),
        "the warm-up order never reached the node's snapshot — the roster may still be empty, so \
         the case below would test the empty-roster window rather than the edge refusal"
    );

    let labelled = format!("{}/ALT", json_read_fixture::VENUE);
    let out = write_against(
        &address_str,
        settings_str,
        &["order", "submit", labelled.as_str(), json_read_fixture::TOKEN, "buy", "1", "@market"],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let transcript = format!("--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");

    assert_eq!(out.status.code(), Some(Exit::Refused as i32), "refused on this side\n{transcript}");
    assert!(stdout.contains("connected: CONTROL"), "{transcript}");
    assert!(
        !stdout.contains("accepted by the node"),
        "a refused command must never print acceptance\n{transcript}"
    );
    assert!(
        stderr.contains("error [order.edge.account_not_mounted]: ") && stderr.contains("`ALT`"),
        "the one order gate's refusal, naming the account the node does not run\n{transcript}"
    );
    assert_eq!(
        observer.snapshot().orders.len(),
        1,
        "only the warm-up reached the node\n{transcript}"
    );
}

/// ⚠ **A labelled `submit` to a node RELEASED before its `OrderRequest` could carry an account is
/// refused CLIENT-side — the case the stage-5 deletion first left with no refusal anywhere.** The
/// test above proves the node's edge gate over a node built from THIS tree. A review of the deletion
/// measured the fleet instead: every `vike-tradehub` from `v0.1.27` through `v0.1.32` advertises
/// `account-routing`, which the client gate then trusted, while its `lower_command` discarded the
/// account and routed the order by venue alone — so a labelled submit reached whichever book that
/// venue's one engine was and printed `accepted by the node`. Before the deletion the CLI refused
/// every labelled submit locally, against any node.
///
/// The real server cannot be built to LACK a capability it serves, so this one needs a double —
/// `tests/shipped_cli/trade_status_cli.rs`'s reason for its own scripted node. It advertises exactly what those
/// releases advertised and nothing else, and the assertions are the capability refusal's usual
/// three: the CLI connected (`connected: CONTROL`), it refused on the rung that means LOCALLY
/// ([`Exit::Refused`]), naming the capability it needs, and the node received NO command frame.
#[test]
fn a_labelled_submit_to_a_released_node_that_drops_the_account_is_refused_client_side() {
    let (addr, frames) = account_dropping_node::spawn();
    let settings = json_read_fixture::settings_dir();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let labelled = format!("{}/ALT", json_read_fixture::VENUE);

    let out = write_against(
        &addr.to_string(),
        settings_str,
        &["order", "submit", labelled.as_str(), json_read_fixture::TOKEN, "buy", "1", "@market"],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let transcript = format!("--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");

    assert_eq!(
        out.status.code(),
        Some(Exit::Refused as i32),
        "refused LOCALLY: this node would discard the account\n{transcript}"
    );
    assert!(stdout.contains("connected: CONTROL"), "{transcript}");
    assert!(!stdout.contains("accepted by the node"), "{transcript}");
    assert!(stderr.contains("refused CLIENT-side"), "{transcript}");
    assert!(
        stderr.contains("account-scoped-submit"),
        "must name the capability the node would have to advertise\n{transcript}"
    );
    let seen = frames
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("the scripted node never reported ({e})\n{transcript}"));
    assert!(
        !seen.iter().any(|f| f.starts_with("Command")),
        "NOTHING may be sent to a node that would drop the account, saw: {seen:?}\n{transcript}"
    );
}

/// **An order over this box's `policy.order_value_max` is NOT SENT** (the owner's ruling of 2026-11-17: the CLI
/// refuses it, as the desktop does; it used to print OVER LIMIT and send it), over the SHIPPED binary and a REAL paper
/// node: the guardrail measures the order on the node's frame, the order over the cap exits on the rung that means
/// refused LOCALLY and never reaches the node, and the same order under the cap goes out. The warm-up puts the venue's
/// block on the frame: without it the order is not priced, so not checked.
#[test]
fn an_order_over_this_boxs_notional_cap_is_refused_before_the_wire() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let cap = run(
        &["config", "set", "policy.order_value_max", "1"],
        &[("VIKE_SETTINGS_DIR", settings_str)],
    );
    assert!(cap.status.success(), "the cap row: {}", String::from_utf8_lossy(&cap.stderr));
    warm_up(addr, &address_str, settings_str);

    let submit = |qty: &str| {
        let argv = ["order", "submit", json_read_fixture::VENUE, json_read_fixture::TOKEN, "buy"];
        let mut argv = argv.to_vec();
        argv.extend([qty, "@0.5", "--no-wait"]);
        let out = write_against(&address_str, settings_str, &argv);
        let transcript = format!(
            "--- stdout ---\n{}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out, transcript)
    };
    let (over, transcript) = submit("10");
    assert_eq!(over.status.code(), Some(Exit::Refused as i32), "{transcript}");
    assert!(
        transcript.contains("error [order.edge.over_max_notional]: not sent: notional 5 is over")
            && transcript.contains("policy.order_value_max"),
        "the refusal names the cap it is over\n{transcript}"
    );
    assert!(!transcript.contains("accepted by the node"), "{transcript}");

    let (under, transcript) = submit("1");
    assert_eq!(under.status.code(), Some(0), "an order under the cap is sent\n{transcript}");
    let observer = vike_tradehub_client::TradehubCoreHandle::connect(
        addr,
        json_read_fixture::OBSERVE_KEY.as_bytes(),
    )
    .expect("observe connect");
    // The warm-up is a market order (no price), so the one priced order is the order under the cap.
    assert!(
        wait_until(Duration::from_secs(10), || {
            observer.snapshot().orders.iter().any(|o| o.price.is_some())
        }),
        "the order under the cap never reached the node's snapshot"
    );
    assert!(
        !observer.snapshot().orders.iter().any(|o| o.qty > 5.0),
        "the order over the cap reached the node: {:?}",
        observer.snapshot().orders
    );
}

/// The node's NOTE on an order it accepted and sent (placed into a closed market, decision 0236) is printed
/// next to the acceptance by `trade order submit`, and in the JSON document under `notes`; an acceptance
/// with no note prints no note line and no `notes` key. The order is not held back by the CLI either way.
#[test]
fn the_nodes_note_on_an_accepted_order_is_printed_beside_the_acceptance() {
    let note = "EURUSD: the FX market is closed until Sunday 22:00 UTC: the venue may hold, refuse or queue this order";
    let settings = json_read_fixture::settings_dir();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let submit = [
        "order",
        "submit",
        json_read_fixture::VENUE,
        json_read_fixture::TOKEN,
        "buy",
        "1",
        "@market",
        "--no-wait",
    ];

    let (addr, _frames) = account_dropping_node::spawn_answering(vec![note.to_string()]);
    let out = write_against(&addr.to_string(), settings_str, &submit);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let transcript = format!(
        "--- stdout ---\n{stdout}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{transcript}");
    assert!(stdout.contains("accepted by the node"), "{transcript}");
    assert!(stdout.contains(&format!("note: {note}")), "{transcript}");

    let (addr, _frames) = account_dropping_node::spawn_answering(vec![note.to_string()]);
    let mut json = submit.to_vec();
    json.push("--json");
    let out = write_against(&addr.to_string(), settings_str, &json);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!("stdout is one JSON document: {e}\n{}", String::from_utf8_lossy(&out.stdout))
    });
    assert_eq!(doc["outcome"], "accepted");
    assert_eq!(doc["notes"], serde_json::json!([note]));

    let (addr, _frames) = account_dropping_node::spawn_answering(Vec::new());
    let out = write_against(&addr.to_string(), settings_str, &submit);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("accepted by the node"), "{stdout}");
    assert!(
        !stdout.contains("note:"),
        "an acceptance with nothing to say prints no note: {stdout}"
    );
}

/// **A `--json --yes` write waits at most `MINT_FRAME_WAIT` for the frame it mints from**
/// (`crates/vike-trader/src/cmd/trade/oneshot.rs`'s `frame_read`). This double serves ONE connection, the control one, so
/// the observe handshake is never answered: the order still goes out, under a full-shape CLI id with account `00`, and
/// stderr says why, well inside the handshake's own 10 s deadline the unbounded read sat out.
#[test]
fn a_json_yes_write_mints_without_a_frame_when_the_node_does_not_answer_observe() {
    let settings = json_read_fixture::settings_dir();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let submit = [
        "order",
        "submit",
        json_read_fixture::VENUE,
        json_read_fixture::TOKEN,
        "buy",
        "1",
        "@market",
        "--no-wait",
        "--json",
    ];
    let (addr, frames) = account_dropping_node::spawn_answering(Vec::new());
    let started = std::time::Instant::now();
    let out = write_against(&addr.to_string(), settings_str, &submit);
    let took = started.elapsed();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("full shape and account 00"), "{stderr}");
    assert!(took < Duration::from_secs(8), "the mint's read is bounded: {took:?}\n{stderr}");
    let seen = frames.recv_timeout(Duration::from_secs(10)).expect("the report");
    let sent = seen.iter().find(|f| f.starts_with("Command")).expect("the order was sent");
    assert!(sent.contains("order_client_id: \"C000000"), "{sent}");
}

/// **`--reason` takes the rest of the line, so a book typed after it names nothing**:
/// `close-all --node H --yes --reason why binance` is the panic button over the whole node. It is sent,
/// never refused, and the preview says the venue word is only rationale.
#[test]
fn a_venue_in_the_reason_of_a_bookless_panic_verb_is_noted_and_never_refused() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    for verb in ["position close-all", "order mass-cancel"] {
        let mut args = vec!["trade"];
        args.extend(verb.split(' '));
        args.extend(["--node", address_str.as_str(), "--yes", "--no-wait"]);
        args.extend(["--reason", "why", "binance", "BTCUSDT"]);
        let out = run(&args, &[("VIKE_SETTINGS_DIR", settings_str)]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let transcript = format!(
            "--- stdout ---\n{stdout}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(0), "the panic button is never refused\n{transcript}");
        assert!(stdout.contains("accepted by the node"), "{transcript}");
        assert!(stdout.contains("`binance` is in the --reason text"), "{verb}\n{transcript}");
        assert!(stdout.contains("EVERY venue"), "{verb}\n{transcript}");
    }
}

/// **`mass-cancel <account> --reason why BTCUSDT` cancels the whole book**, the symbol being rationale. It is
/// sent, never refused, and the preview says the symbol word is only rationale.
#[test]
fn a_symbol_in_the_reason_of_a_mass_cancel_of_a_book_is_noted_and_never_refused() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    warm_up(addr, &address_str, settings_str);
    let args = [
        "trade",
        "order",
        "mass-cancel",
        json_read_fixture::VENUE,
        "--node",
        address_str.as_str(),
        "--yes",
        "--no-wait",
        "--reason",
        "why",
        "BTCUSDT",
    ];
    let out = run(&args, &[("VIKE_SETTINGS_DIR", settings_str)]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let transcript = format!(
        "--- stdout ---\n{stdout}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "never refused\n{transcript}");
    assert!(stdout.contains("accepted by the node"), "{transcript}");
    assert!(stdout.contains("`BTCUSDT` is in the --reason text"), "{transcript}");
    assert!(stdout.contains("EVERY symbol of the book"), "{transcript}");
}

/// **`reconcile cancel` on a live row, `reconcile confirm` of an id not held and `venue resume` with a link down are
/// refused only in a note of the core's, after the Ack, and they used to print `accepted by the node`
/// (`"outcome":"accepted"`).** Against a real node, whose core refuses all three here (it holds no such id
/// and arms no link switch): each says `sent` and where the verdict is read, exits 0, keeps `order_client_id` in its
/// `--json`, and never says accepted.
#[test]
fn a_verb_the_core_decides_after_the_ack_says_sent_never_accepted() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    for verb in [
        &["reconcile", "confirm", "424242"][..],
        &["reconcile", "cancel", "424242"][..],
        &["venue", "resume", json_read_fixture::VENUE][..],
    ] {
        let out = write_against(&address_str, settings_str, verb);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let transcript = format!(
            "{verb:?}\n--- stdout ---\n{stdout}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(0), "the node took the command\n{transcript}");
        assert!(stdout.contains("sent: the node queued"), "{transcript}");
        assert!(!stdout.contains("accepted by the node"), "{transcript}");

        let mut json = verb.to_vec();
        json.push("--json");
        let out = write_against(&address_str, settings_str, &json);
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!("stdout is one JSON document: {e}\n{}", String::from_utf8_lossy(&out.stdout))
        });
        assert_eq!(doc["outcome"], "sent", "{doc}");
        assert_eq!(doc["order_client_id"], "", "the key a script read stays: {doc}");
        assert_eq!(doc["verify"], "recent", "{doc}");
    }
}

/// What the node's Preview says the order will go out as is printed BEFORE the confirm it answers. A closed stdin
/// is a NO, so nothing is sent.
#[test]
fn the_nodes_preview_note_is_printed_before_the_confirm() {
    let note = "qty 15 goes out as 20, the venue's step is 10";
    let settings = json_read_fixture::settings_dir();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let addr = account_dropping_node::spawn_previewing(vec![note.to_string()]).to_string();
    let out = run(
        &[
            "trade",
            "order",
            "submit",
            json_read_fixture::VENUE,
            json_read_fixture::TOKEN,
            "buy",
            "15",
            "@market",
            "--no-wait",
            "--node",
            &addr,
        ],
        &[("VIKE_SETTINGS_DIR", settings_str)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let transcript = format!(
        "--- stdout ---\n{stdout}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains(&format!("note: {note}")), "{transcript}");
    assert!(!out.status.success(), "a closed stdin is a NO\n{transcript}");
    assert!(!stdout.contains("accepted by the node"), "nothing was sent\n{transcript}");
}

/// The same gap for a BRACKET: `vike-trader trade order bracket` always names a book, and a node that
/// predates `bracket-account` refuses the frame's `account` key (`deny_unknown_fields`) or, from before
/// the verb, cannot decode it at all - so the client refuses LOCALLY, naming the string it needs, and
/// the node receives no command frame. The scripted double advertises neither `bracket` nor
/// `bracket-account`, the assertions are the capability refusal's usual three.
#[test]
fn a_bracket_to_a_node_without_bracket_account_is_refused_client_side() {
    let (addr, frames) = account_dropping_node::spawn();
    let settings = json_read_fixture::settings_dir();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");

    let out = write_against(
        &addr.to_string(),
        settings_str,
        &[
            "order",
            "bracket",
            json_read_fixture::VENUE,
            json_read_fixture::TOKEN,
            "buy",
            "1",
            "@market",
            "--stop-loss",
            "0.2",
            "--take-profit",
            "0.8",
        ],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let transcript = format!("--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");

    assert_eq!(
        out.status.code(),
        Some(Exit::Refused as i32),
        "refused LOCALLY: this node cannot route a bracket to an account\n{transcript}"
    );
    assert!(stdout.contains("connected: CONTROL"), "{transcript}");
    assert!(stdout.contains("preview: BRACKET buy"), "{transcript}");
    assert!(!stdout.contains("accepted by the node"), "{transcript}");
    assert!(stderr.contains("refused CLIENT-side"), "{transcript}");
    assert!(stderr.contains("bracket-account"), "must name the capability needed\n{transcript}");
    let seen = frames
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("the scripted node never reported ({e})\n{transcript}"));
    assert!(
        !seen.iter().any(|f| f.starts_with("Command")),
        "NOTHING may be sent to a node that cannot route the bracket, saw: {seen:?}\n{transcript}"
    );
}

/// ⚠ **Since 2026-11-24 (D5) an unheld account is refused on THIS side by the one order gate**, for the reducing
/// verbs as for `submit`, once the frame shows the node's accounts: [`Exit::Refused`],
/// `order.edge.account_not_mounted`, nothing sent. What follows is how the test came to be.
///
/// ⚠ **RED BY DESIGN, and rewritten rather than deleted, on 2026-09-26 when the trade-CLI plane
/// merged `main`.** This was `a_labelled_risk_reducing_verb_is_refused_client_side_before_anything_is_sent`,
/// asserting every node built from this tree lacked `account-scoped-reduce`. Owner ruling "B" made
/// that false: `served_features` now advertises it because `vike_core`'s reducing arms genuinely
/// narrow to the named account. So a labelled `mass-cancel` / `flatten` / `close-all` now flies past
/// the client gate, and an UNHELD account is exactly the node-edge refusal
/// `a_labelled_submit_for_an_unheld_account_is_refused_by_the_one_order_gate` proves for `submit`
/// — this is that test's reduce-plane twin, over the same warm-up discipline for the same reason
/// (an empty roster reads UNKNOWN, not refused, so the case must run after a real order has been
/// seen).
///
/// The scripted-node CLIENT-side refusal this test used to prove did not vanish; it moved to
/// [`a_labelled_reducing_verb_to_a_released_node_that_drops_the_account_is_refused_client_side`],
/// reduce's twin of the submit-plane's own release-fleet test, because the real server built from
/// this tree cannot be made to lack a capability it serves.
#[test]
fn a_labelled_reducing_verb_for_an_unheld_account_is_refused_by_the_one_order_gate() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let observer = vike_tradehub_client::TradehubCoreHandle::connect(
        addr,
        json_read_fixture::OBSERVE_KEY.as_bytes(),
    )
    .expect("observe connect");

    let warm = write_against(
        &address_str,
        settings_str,
        &[
            "order",
            "submit",
            json_read_fixture::VENUE,
            json_read_fixture::TOKEN,
            "buy",
            "1",
            "@market",
        ],
    );
    assert_eq!(
        warm.status.code(),
        Some(0),
        "the warm-up order on the DEFAULT book must be accepted, or the fixture is wrong rather \
         than the case under test; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&warm.stdout),
        String::from_utf8_lossy(&warm.stderr)
    );
    assert!(
        wait_until(Duration::from_secs(10), || !observer.snapshot().orders.is_empty()),
        "the warm-up order never reached the node's snapshot — the roster may still be empty, so \
         the case below would test the empty-roster window rather than the edge refusal"
    );

    let labelled = format!("{}/ALT", json_read_fixture::VENUE);
    let cases: [(&[&str], &str); 3] = [
        (&["order", "mass-cancel", labelled.as_str()], "The mass-cancel"),
        (&["position", "flatten", labelled.as_str(), json_read_fixture::TOKEN], "The flatten"),
        (&["position", "close-all", labelled.as_str()], "The market exit"),
    ];
    for (verb, subject) in cases {
        let out = write_against(&address_str, settings_str, verb);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let transcript = format!("{verb:?}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");

        assert_eq!(
            out.status.code(),
            Some(Exit::Refused as i32),
            "refused on this side ({subject})\n{transcript}"
        );
        assert!(stdout.contains("connected: CONTROL"), "{transcript}");
        assert!(
            !stdout.contains("accepted by the node"),
            "a refused command must never print acceptance\n{transcript}"
        );
        assert!(
            stderr.contains("error [order.edge.account_not_mounted]: ") && stderr.contains("`ALT`"),
            "the one order gate's refusal, naming the account the node does not run\n{transcript}"
        );
    }
}

/// The CLIENT-side half of the same gap the submit-plane's own
/// `a_labelled_submit_to_a_released_node_that_drops_the_account_is_refused_client_side` closes:
/// every `vike-tradehub` released before this tree's reducing arms learned to narrow advertises
/// `account-routing` and `mount-account` and NOT `account-scoped-reduce` (the same
/// `account_dropping_node` double proves both gaps, since it never advertised either submit's or
/// reduce's scoped string). A labelled reduce sent to that node would be decoded fine and fanned
/// out over every account of the venue — the exact harm owner ruling "B" closed — so the client
/// must refuse locally rather than trust a node this old.
#[test]
fn a_labelled_reducing_verb_to_a_released_node_that_drops_the_account_is_refused_client_side() {
    let settings = json_read_fixture::settings_dir();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let labelled = format!("{}/ALT", json_read_fixture::VENUE);

    let cases: [&[&str]; 3] = [
        &["order", "mass-cancel", labelled.as_str()],
        &["position", "flatten", labelled.as_str(), json_read_fixture::TOKEN],
        &["position", "close-all", labelled.as_str()],
    ];
    for verb in cases {
        // A fresh double per case: `account_dropping_node::spawn` accepts exactly ONE connection
        // (the shape the submit-plane's own single-command test needs), so three verbs sharing one
        // spawn would see "Connection refused" on the second and third.
        let (addr, frames) = account_dropping_node::spawn();
        let out = write_against(&addr.to_string(), settings_str, verb);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let transcript = format!("{verb:?}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");

        assert_eq!(
            out.status.code(),
            Some(Exit::Refused as i32),
            "refused LOCALLY: this node would discard the account\n{transcript}"
        );
        assert!(stdout.contains("connected: CONTROL"), "{transcript}");
        assert!(!stdout.contains("accepted by the node"), "{transcript}");
        assert!(stderr.contains("refused CLIENT-side"), "{transcript}");
        assert!(
            stderr.contains("account-scoped-reduce"),
            "must name the capability this node would have to advertise\n{transcript}"
        );
        let seen = frames
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|e| panic!("the scripted node never reported ({e})\n{transcript}"));
        assert!(
            !seen.iter().any(|f| f.starts_with("Command")),
            "NOTHING may be sent to a node that would drop the account, saw: {seen:?}\n{transcript}"
        );
    }
}

/// ⚠ **RED BY DESIGN, and rewritten on 2026-09-26 for the same reason as the test above.** This was
/// `a_bare_venue_flatten_meets_the_same_client_gate_today`, pinning a bare venue's `flatten` as
/// unsendable because the grammar names `DEFAULT` positively and no node advertised the capability
/// that positive name would need. A node built from this tree now does, and the fixture's mount
/// HOLDS `DEFAULT`, so the frame is sent and accepted — the reopener its own doc named ("the day a
/// node advertises the capability") is the day this merged.
#[test]
fn a_bare_venue_flatten_now_flows_to_a_node_that_honours_the_field() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    warm_up(addr, &address_str, settings_str);

    let out = write_against(
        &address_str,
        settings_str,
        &["position", "flatten", json_read_fixture::VENUE, json_read_fixture::TOKEN],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let transcript = format!("--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");

    assert_eq!(
        out.status.code(),
        Some(0),
        "the fixture's venue has ONE account, so a bare venue resolves to it\n{transcript}"
    );
    assert!(stdout.contains("connected: CONTROL"), "{transcript}");
    assert!(stdout.contains("accepted by the node"), "{transcript}");
    assert!(stderr.is_empty(), "{transcript}");
}

/// **A bare venue names no account, and before the node has published its accounts it cannot tell how many that
/// venue runs**, so a bare reducing verb on a fresh node is refused by the node, by name, and the same verb naming the
/// book goes. Decision 0254: the one-shot relies on the door, on the [`Exit::Venue`] rung, and sends no `DEFAULT`
/// of its own.
#[test]
fn a_bare_reducing_verb_before_the_first_publish_is_refused_by_the_node_and_the_named_book_goes() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");

    let out = write_against(&address_str, settings_str, &["position", "close-all", "polymarket"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let transcript = format!("--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");
    assert_eq!(out.status.code(), Some(Exit::Venue as i32), "{transcript}");
    assert!(stdout.contains("connected: CONTROL"), "{transcript}");
    assert!(stderr.contains("has not published its accounts"), "{transcript}");
    assert!(!stdout.contains("accepted by the node"), "{transcript}");

    let out =
        write_against(&address_str, settings_str, &["position", "close-all", "polymarket/DEFAULT"]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
}

/// **A node without the door would fan a bare venue over every account**, so the client sends it nothing and names
/// the word it would have to advertise (decision 0254). The node-wide panic button owes no word.
#[test]
fn a_bare_reducing_verb_to_a_node_without_the_door_is_refused_client_side() {
    let settings = json_read_fixture::settings_dir();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let cases: [&[&str]; 3] = [
        &["order", "mass-cancel", json_read_fixture::VENUE],
        &["position", "flatten", json_read_fixture::VENUE, json_read_fixture::TOKEN],
        &["position", "close-all", json_read_fixture::VENUE],
    ];
    for verb in cases {
        let (addr, frames) = account_dropping_node::spawn();
        let out = write_against(&addr.to_string(), settings_str, verb);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(Exit::Refused as i32), "{verb:?}: {stderr}");
        assert!(stderr.contains("one-account-venue"), "{verb:?}: {stderr}");
        assert!(stderr.contains("/DEFAULT"), "the spelling that works is named: {stderr}");
        let seen = frames.recv_timeout(std::time::Duration::from_secs(10)).expect("the report");
        assert!(!seen.iter().any(|f| f.starts_with("Command")), "{verb:?} sent: {seen:?}");
    }
    let (addr, frames) = account_dropping_node::spawn();
    let out = write_against(&addr.to_string(), settings_str, &["position", "close-all"]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let seen = frames.recv_timeout(std::time::Duration::from_secs(10)).expect("the report");
    assert!(seen.iter().any(|f| f.starts_with("Command")), "the button was not sent: {seen:?}");
}

/// **A bare `submit` to a node from before the door Acks and places nothing**: the node hands an account-less order
/// on a venue of several accounts to its core, whose ambiguity refusal is only a note, so the CLI printed `accepted`,
/// exit 0. It is refused here, nothing sent, naming the spelling that works there.
#[test]
fn a_bare_submit_to_a_node_without_the_door_is_refused_client_side() {
    let settings = json_read_fixture::settings_dir();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");
    let submit = [
        "order",
        "submit",
        json_read_fixture::VENUE,
        json_read_fixture::TOKEN,
        "buy",
        "1",
        "@market",
    ];

    let (addr, frames) = account_dropping_node::spawn_scoped_without_the_door();
    let out = write_against(&addr.to_string(), settings_str, &submit);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(Exit::Refused as i32), "{stderr}");
    assert!(stderr.contains("one-account-venue") && stderr.contains("/DEFAULT"), "{stderr}");
    let seen = frames.recv_timeout(std::time::Duration::from_secs(10)).expect("the report");
    assert!(!seen.iter().any(|f| f.starts_with("Command")), "sent: {seen:?}");

    let named = format!("{}/DEFAULT", json_read_fixture::VENUE);
    let (addr, frames) = account_dropping_node::spawn_scoped_without_the_door();
    let verb =
        ["order", "submit", &named, json_read_fixture::TOKEN, "buy", "1", "@market", "--no-wait"];
    let out = write_against(&addr.to_string(), settings_str, &verb);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let seen = frames.recv_timeout(std::time::Duration::from_secs(10)).expect("the report");
    assert!(seen.iter().any(|f| f.starts_with("Command")), "the named book goes: {seen:?}");
}
