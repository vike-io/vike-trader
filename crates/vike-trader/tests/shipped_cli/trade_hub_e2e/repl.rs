//! The REPL over a pipe: a submit reaches the node, one mint per order, refusals name their cause.

use super::*;

/// **BOTH defects, end to end, through the shipped binary.**
///
/// The device key only in the settings database; an order typed at the REPL; the order read back off the
/// node's own pushed snapshot with the order client id the REPL printed.
#[test]
fn repl_submit_places_an_order_end_to_end() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);

    let run = run_trade(addr, settings.path(), &[SUBMIT_LINE], Liveness::ReadsEveryLine);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);

    // DEFECT 2: the device key resolved from the store, so both halves connected.
    assert!(run.ok, "the session must exit cleanly\n{transcript}");
    assert!(
        run.stdout.contains("connected: CONTROL (write)"),
        "the device key must resolve from the settings database\n{transcript}"
    );
    assert!(
        run.stdout.contains("[key from the device key]"),
        "the connection line must say WHERE the key came from\n{transcript}"
    );

    // DEFECT 1: the node ACCEPTED the submit, which it cannot do without a pre-minted order client id.
    assert!(
        run.stdout.contains("accepted by the node"),
        "the node must accept the submit\n{transcript}"
    );
    assert!(
        !run.stdout.contains("requires a pre-minted order_client_id"),
        "the server's empty-order-client-id refusal must not appear\n{transcript}"
    );

    // …and the order client id the operator was shown is a real, venue-valid id — not a placeholder.
    let order_client_id = order_client_id_from_preview(&run.stdout)
        .unwrap_or_else(|| panic!("the preview must print order_client_id=<id>\n{transcript}"));
    assert!(
        vike_model::is_valid_crypto_order_client_id(&order_client_id),
        "the printed order client id must be venue-valid: {order_client_id:?}\n{transcript}"
    );

    // THE proof: an order actually exists at the node, under exactly that id. A printed line is
    // not an order.
    let observer =
        TradehubCoreHandle::connect(addr, OBSERVE_KEY.as_bytes()).expect("observe connect");
    assert!(
        wait_until(Duration::from_secs(10), || observer
            .snapshot()
            .orders
            .iter()
            .any(|o| Some(o.order_client_id)
                == vike_tradehub_client::observe_decode::reader_sessions()
                    .lookup(&order_client_id))),
        "the submitted order never reached the node's snapshot under order client id {order_client_id}\n{transcript}"
    );
    let snap = observer.snapshot();
    let order = snap
        .orders
        .iter()
        .find(|o| {
            Some(o.order_client_id)
                == vike_tradehub_client::observe_decode::reader_sessions().lookup(&order_client_id)
        })
        .expect("order present");
    assert_eq!(order.symbol, TOKEN, "routed to the mount symbol");
    assert_eq!(order.side, 1, "side survived the REPL -> wire -> lower round-trip");
    assert_eq!(order.qty, 20.0);
}

/// The REPL's `--reason` takes the rest of the line too, so its bookless panic verb previews the same
/// note, and the command is still sent. Its pre-stage-5 words (`market-exit`, `panic`) are refused
/// naming `close-all`, and send nothing.
/// **A REPL line typed at the default `trace` file level leaves no keystroke in the log file**
/// (decision 0306, verdict 8: the file goes into a support bundle; `vike_log::INPUT_BEARING_TARGETS`).
/// Over a pipe rustyline reads the line without its key decoder, but it still logs a `debug` line on
/// every read (`stdin is not a tty` / `unsupported terminal`), so a file with NO rustyline record at
/// all is the proof the target is capped; the typed probe must not be in it either.
#[test]
fn a_typed_repl_line_leaves_no_keystroke_in_the_log_file() {
    const PROBE: &str = "zqxkeystrokeprobe";
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let run = run_trade(addr, settings.path(), &[PROBE], Liveness::ReadsEveryLine);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    let logs = settings.path().join("state").join("logs");
    let text: String = std::fs::read_dir(&logs)
        .unwrap_or_else(|e| panic!("no log directory {}: {e}\n{transcript}", logs.display()))
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect();
    assert!(text.contains("vike-trader: run"), "the run was logged: {text}\n{transcript}");
    assert!(!text.contains("rustyline"), "⚠ the line editor reached the file: {text}");
    assert!(!text.contains(PROBE), "⚠ the typed line reached the file: {text}");
}

#[test]
fn the_repl_notes_a_venue_in_the_reason_of_a_bookless_panic_verb() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let run = run_trade(
        addr,
        settings.path(),
        &["close-all --reason why binance", "market-exit --reason why binance", "panic"],
        Liveness::ReadsEveryLine,
    );
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("`binance` is in the --reason text"), "{transcript}");
    assert_eq!(
        run.stdout.matches("accepted by the node").count(),
        1,
        "the close-all alone is sent\n{transcript}"
    );
    for was in ["market-exit", "panic"] {
        assert!(
            run.stdout.contains(&format!(
                "error [cli.trade.renamed]: `{was}` is now `close-all`: use the new spelling"
            )),
            "{was}\n{transcript}"
        );
    }
    // A typed refusal prints once, as rendered: never under the prompt's own `error:` too.
    assert!(!run.stdout.contains("error: error ["), "{transcript}");
}

/// **A `modify` or `mount` flag typed after `--reason` never reaches the prompt's preview.** Each line is
/// refused with the flag named, and nothing was previewed or sent.
#[test]
fn the_repl_refuses_a_modify_or_mount_flag_after_reason() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let run = run_trade(
        addr,
        settings.path(),
        &[
            "modify C --qty 5 --reason why --price 100",
            "mount polymarket X 1m --strategy grid.rs --reason why --params {}",
        ],
        Liveness::ReadsEveryLine,
    );
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("Put `--price` BEFORE --reason"), "{transcript}");
    assert!(run.stdout.contains("Put `--params` BEFORE --reason"), "{transcript}");
    assert!(!run.stdout.contains("preview:"), "nothing was previewed\n{transcript}");
    assert!(!run.stdout.contains("accepted by the node"), "{transcript}");
}

/// The mint is per ORDER. Two submits sharing an id would book ONE order (the node refuses the
/// second; it used to drop it silently) — counting at the node is the only way to see it.
#[test]
fn two_submits_in_one_session_book_two_distinct_orders() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);

    let run =
        run_trade(addr, settings.path(), &[SUBMIT_LINE, SUBMIT_LINE], Liveness::ReadsEveryLine);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.stdout.matches("accepted by the node").count(),
        2,
        "both submits must be accepted\n{transcript}"
    );

    let observer =
        TradehubCoreHandle::connect(addr, OBSERVE_KEY.as_bytes()).expect("observe connect");
    assert!(
        wait_until(Duration::from_secs(10), || observer.snapshot().orders.len() >= 2),
        "two submits must book TWO orders (a repeated order client id books one)\n{transcript}"
    );
    let snap = observer.snapshot();
    let sessions = vike_tradehub_client::observe_decode::reader_sessions();
    let ids: std::collections::BTreeSet<String> = snap
        .orders
        .iter()
        .map(|o| sessions.render(o.order_client_id).as_str().to_owned())
        .collect();
    assert_eq!(
        ids.len(),
        snap.orders.len(),
        "every booked order has its own order client id: {ids:?}"
    );
}

/// No key in the store (the only source): still a clean failure, but one that names the store it
/// looked in.
///
/// This is the one case whose child is expected to be GONE before the harness writes `quit` — see
/// [`Liveness::ExitsBeforeReading`]. The assertions below are what bound that tolerance: they still
/// demand a non-zero exit AND the store path in the message, so a child that closed the pipe for
/// any other reason fails here, on the transcript.
#[test]
fn repl_with_no_key_anywhere_names_the_store_it_looked_in() {
    let (_mount, addr) = spawn_hub();
    // A store that EXISTS but holds no device key: the unrelated key is a deployment row.
    let settings = tempfile::tempdir().expect("tempdir");
    common::seed_store(settings.path(), &[("SOME_OTHER_VENUE_API_KEY", "DUMMY-unrelated")]);

    let run = run_trade(addr, settings.path(), &[], Liveness::ExitsBeforeReading);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(!run.ok, "no key anywhere is still a failure\n{transcript}");
    assert!(
        run.stderr.contains("device key"),
        "the message must name the key it looked for, not the environment\n{transcript}"
    );
    assert!(
        run.stderr.contains(vike_secrets::SETTINGS_DB_FILE),
        "…and name the STORE it read (the settings database)\n{transcript}"
    );
    assert!(run.stderr.contains("backend mint-missing"), "…and how to get one\n{transcript}");
    // Decision 0288 item 8: no shared pair is offered as the cure.
    assert!(!run.stderr.contains("VIKE_TRADEHUB_OBSERVE_KEY"), "{transcript}");
    assert!(!run.stderr.contains("VIKE_TRADEHUB_CONTROL_KEY"), "{transcript}");
}

/// **A node with CONTROL OFF and a valid key must not be reported as a missing key.**
///
/// The configuration that met it: `tradehub_control` off at the node (a clean install's until
/// decision 0280 made it default ON; a `false` row since), a perfectly good key on the client
/// (then the shared control key, since decision 0288 this box's device key). Every write printed
/// that the control key was missing and nothing was sent, which was FALSE in every part except the
/// last three words: the key resolved, authenticated, and was refused for its SCOPE. The true
/// reason had already been printed once at connect and thrown away.
///
/// It has to be an end-to-end test through the shipped binary, not a unit test on the message: what
/// broke was the WIRING — `run_write` branched on `control.is_none()`, which all three causes
/// produce — so only a real refused handshake proves the right one is now reported.
#[test]
fn a_node_with_control_disabled_says_so_instead_of_blaming_the_key() {
    let (_mount, addr) = spawn_hub_with_control(false);
    let settings = common::device_settings_dir(CONTROL_KEY);

    // The observe half still connects, so the session lives and reads every line.
    let run = run_trade(addr, settings.path(), &[SUBMIT_LINE], Liveness::ReadsEveryLine);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);

    // The premise: the key WAS there and the node refused the scope.
    assert!(
        run.stdout.contains("connected: OBSERVE (read)"),
        "the same device key still reads — this is not a broken store\n{transcript}"
    );
    assert!(
        run.stderr.contains("control auth denied"),
        "the node must have refused the CONTROL scope for this case to mean anything\n{transcript}"
    );

    // The defect: the write refusal blamed a missing key (its old words named the retired variable).
    assert!(
        !run.stdout.contains("no VIKE_TRADEHUB_CONTROL_KEY"),
        "the write refusal must not claim the key is missing — it is present and it \
         authenticated\n{transcript}"
    );
    // The fix: it names what actually happened, and what to do about it.
    assert!(
        run.stdout.contains("REFUSED the control scope"),
        "the write refusal must name the real cause\n{transcript}"
    );
    assert!(
        run.stdout.contains("tradehub_control"),
        "…and the flag that fixes it, at the node\n{transcript}"
    );
    assert!(
        run.stdout.contains("nothing was sent"),
        "…while still stating the outcome that matters\n{transcript}"
    );
}

/// **`cancel` and `submit` no longer teach different rules about the same field.**
///
/// `submit --order-client-id MYPINNED-001` was rejected with a good message; `cancel MYPINNED-001`, for an
/// order that never existed, answered `accepted by the node (order client id MYPINNED-001)`. Both surfaces
/// speak about the charset now — and they speak with deliberately different force, which this pins:
/// `submit` REFUSES (it is minting an id, so nothing is lost by insisting) while `cancel` WARNS AND
/// STILL SENDS. Refusing a cancel would make an order placed through another surface — the `mcp`
/// tools pass an agent-supplied `order_client_id` through unvalidated — uncancellable from the
/// operator's console to enforce a client-side convention.
#[test]
fn submit_refuses_an_unmintable_order_client_id_while_cancel_warns_and_still_sends() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);

    let run = run_trade(
        addr,
        settings.path(),
        &[
            "submit polymarket CLI_TRADE_E2E_TOKEN buy 20 @0.40 --order-client-id MYPINNED-001",
            "cancel MYPINNED-001",
        ],
        Liveness::ReadsEveryLine,
    );
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.ok, "the session must exit cleanly\n{transcript}");

    // submit: refused, client-side, with the charset stated.
    assert!(
        run.stdout.contains("is not a usable order_client_id"),
        "submit must still refuse an id no venue would take\n{transcript}"
    );
    assert!(run.stdout.contains("alphanumeric"), "…and say what the charset is\n{transcript}");

    // cancel: warned, then SENT — the node's answer is what the operator sees.
    assert!(
        run.stdout.contains("not an order_client_id this node could have minted"),
        "cancel must say the id could not have been minted here\n{transcript}"
    );
    assert!(
        run.stdout.contains("sending it anyway"),
        "…and be explicit that it is still sent — cancel is fire-and-forget\n{transcript}"
    );
    // The node holds no `MYPINNED-001`, so ITS door refuses the cancel, naming it (an id of no row the
    // node knows is looked up, never entered in its table); an order another surface placed under such an id is one
    // the node knows, and its cancel goes through.
    assert!(
        run.stdout.contains("node rejected the command")
            && run.stdout.contains("`MYPINNED-001` is not in this node's order registry"),
        "…which means the node still gets it and answers: refusing locally would make an order placed by \
         another surface uncancellable from here\n{transcript}"
    );
}

/// The preview's numbers carry no floating-point tail, through the shipped binary.
///
/// `0.4 * 3` is `1.2000000000000002`, and the guardrail line printed all seventeen digits. The unit
/// tests in `vike_client::verbs` pin the renderer; this pins that the renderer is what the REPL actually
/// uses, on BOTH lines of the preview — a `qty` formatted one way above a `qty` formatted another
/// would leave the operator choosing which of the tool's own lines to believe.
#[test]
fn the_preview_prints_typed_numbers_without_a_float_tail() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    // The guardrail prices an order off the node's frame, and an idle paper node publishes no engine
    // until its first order folds. So one order first, and the preview under test reads that frame.
    let observer =
        TradehubCoreHandle::connect(addr, OBSERVE_KEY.as_bytes()).expect("observe connect");
    let warm = run_trade(addr, settings.path(), &[SUBMIT_LINE], Liveness::ReadsEveryLine);
    assert!(warm.ok, "the warm-up order\n{}\n{}", warm.stdout, warm.stderr);
    assert!(
        wait_until(Duration::from_secs(10), || !observer.snapshot().venues.is_empty()),
        "the warm-up order never folded into a published engine"
    );

    let run = run_trade(
        addr,
        settings.path(),
        &["submit polymarket CLI_TRADE_E2E_TOKEN buy 3 @0.4"],
        Liveness::ReadsEveryLine,
    );
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.ok, "the session must exit cleanly\n{transcript}");

    assert!(
        run.stdout.contains("notional=1.2 "),
        "the guardrail must print the notional as typed\n{transcript}"
    );
    assert!(
        !run.stdout.contains("1.2000000000000002"),
        "no float tail may reach the preview\n{transcript}"
    );
    // Both preview lines agree on the same quantity.
    assert!(run.stdout.contains("qty=3 "), "the SUBMIT line's qty\n{transcript}");
    assert!(run.stdout.contains("guardrail: qty=3 "), "…and the guardrail's\n{transcript}");
    assert!(run.stdout.contains("@ 0.4"), "the price too\n{transcript}");
}

/// Pull `order_client_id=<id>` out of the REPL's `preview:` line — the id the operator sees and types back.
fn order_client_id_from_preview(stdout: &str) -> Option<String> {
    let line = stdout.lines().find(|l| l.starts_with("preview: SUBMIT"))?;
    let at = line.rfind("order_client_id=")? + "order_client_id=".len();
    Some(line[at..].split_whitespace().next()?.to_string())
}
