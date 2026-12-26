//! The one-shot kill switch: `trade halt` / `resume`, judged by the mode the node ends in.

use super::*;

// ── the one-shot kill switch ─────────────────────────────────────────────────────────────────────

/// **The one-shot's preview showed this box's estimate and hid the door's verdict**: an order the node refuses read as a
/// guardrail line and a question. The door's own sentence now comes ahead of the question, and nothing is sent on a no.
#[test]
fn a_one_shot_preview_prints_the_doors_refusal_ahead_of_the_question() {
    let (mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    const ORDER_CLIENT_ID: &str = "E2EHELDORDER1";
    let order = [
        "order",
        "submit",
        "polymarket",
        TOKEN,
        "buy",
        "20",
        "@0.40",
        "--order-client-id",
        ORDER_CLIENT_ID,
    ];
    let placed: Vec<&str> = order.iter().copied().chain(["--yes"]).collect();
    let run = run_trade_once(addr, settings.path(), &placed, "");
    assert!(run.ok, "the first order rests: {}\n{}", run.stdout, run.stderr);
    let holds_it = || mount.handle.snapshot_cell().load().order(ORDER_CLIENT_ID).is_some();
    assert!(wait_until(Duration::from_secs(10), holds_it), "the node holds it");

    let run = run_trade_once(addr, settings.path(), &order, "n\n");
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(!run.ok, "declined: {transcript}");
    let said = run.stdout.find("the node would refuse this").expect(&transcript);
    assert!(
        run.stdout[said..].contains(ORDER_CLIENT_ID),
        "the door's reason names the id: {transcript}"
    );
    let asked = run.stdout.find("confirm").or_else(|| run.stderr.find("confirm"));
    assert!(asked.is_some(), "the question is still asked: {transcript}");
    assert!(run.stderr.contains("aborted"), "{transcript}");
}

/// The node's OWN trading mode, off an independent observe connection — never a printed line.
///
/// ⚠ This is the whole point of these tests. `send_and_report` prints "accepted by the node" on the
/// node's ACK, which is the node saying it received a command, not the core saying it applied one;
/// and the mode is what a kill switch is FOR. Polling is required for the same reason the order
/// tests poll: the core folds on one thread and the publisher fans out on another.
///
/// `secs` is a parameter because the two directions are not the same question. Waiting for a mode
/// to ARRIVE wants a generous bound (a slow box, not a bug). Proving one NEVER arrives is a bound on
/// how long a command that should not exist is given to show up, and a generous one there is pure
/// wall clock in every passing run.
fn node_trading_state(observer: &TradehubCoreHandle, want: TradingState, secs: u64) -> bool {
    wait_until(Duration::from_secs(secs), || observer.snapshot().trading_state == want)
}

/// **The one-shot write path, end to end, in both directions.**
///
/// `vike-trader trade halt --yes` must leave the NODE Halted and exit 0; `resume` must put it back.
/// Nothing below this line trusts a message: the assertion is the mode the node itself publishes.
#[test]
fn the_one_shot_halt_and_resume_change_the_nodes_trading_mode() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let observer =
        TradehubCoreHandle::connect(addr, OBSERVE_KEY.as_bytes()).expect("observe connect");
    assert!(
        node_trading_state(&observer, TradingState::Active, MODE_ARRIVES),
        "a fresh paper core starts Active — the premise of both halves below"
    );

    let halt = run_trade_once(addr, settings.path(), &["halt", "--yes", "--reason", "e2e"], "");
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", halt.stdout, halt.stderr);
    assert!(halt.ok, "an ACCEPTED halt exits 0:\n{transcript}");
    assert!(halt.stdout.contains("connected: CONTROL (write)"), "{transcript}");
    assert!(halt.stdout.contains("accepted by the node"), "{transcript}");
    assert!(
        node_trading_state(&observer, TradingState::Halted, MODE_ARRIVES),
        "THE assertion: the node itself must be Halted, not merely told so\n{transcript}"
    );

    let resume = run_trade_once(addr, settings.path(), &["resume", "--yes"], "");
    let transcript =
        format!("--- stdout ---\n{}\n--- stderr ---\n{}", resume.stdout, resume.stderr);
    assert!(resume.ok, "an ACCEPTED resume exits 0:\n{transcript}");
    assert!(
        node_trading_state(&observer, TradingState::Active, MODE_ARRIVES),
        "a kill switch that cannot be released is a different failure\n{transcript}"
    );
}

/// **The confirm gate, proven by the node's mode rather than by the printed word.**
///
/// No `--yes`, and stdin closes with nothing on it: an EOF is a NO, the run exits non-zero, and the
/// node is STILL ACTIVE. The last clause is the one that matters — a build that sent the command
/// and then printed "aborted" would satisfy every other assertion here.
#[test]
fn a_one_shot_halt_with_a_closed_stdin_aborts_and_halts_nothing() {
    let (_mount, observer, run, transcript) = halt_without_yes("");
    assert!(!run.ok, "an aborted confirm is a FAILURE — nothing was sent\n{transcript}");
    assert!(run.stdout.contains("aborted — nothing was sent"), "{transcript}");
    assert!(
        !run.stdout.contains("accepted by the node"),
        "nothing may have reached the node\n{transcript}"
    );
    // And the node agrees. `MODE_STAYS_AWAY` is a WINDOW, not a sleep: the mode is re-read until
    // the deadline, so a command that arrived late would still be caught here.
    assert!(
        !node_trading_state(&observer, TradingState::Halted, MODE_STAYS_AWAY),
        "the node must NOT be halted by a refused confirm\n{transcript}"
    );
}

/// **What a non-terminal stdin actually does — the claim the docs got wrong.**
///
/// The shipped `--help` and `docs/ops/kill-switches.md` both said a piped stdin reads as NO, which
/// would make an unattended `halt` without `--yes` a guaranteed no-op. It is a plain `read_line`:
/// a `y` on the pipe CONFIRMS, and the node halts. Both documents now say so, and this test is what
/// holds them honest — if a future change really does make a pipe a refusal, this fails, and the
/// words have to move back with it.
#[test]
fn a_piped_confirmation_halts_the_node_without_yes() {
    let (_mount, observer, run, transcript) = halt_without_yes("y\n");
    assert!(run.ok, "a confirmed halt exits 0:\n{transcript}");
    assert!(
        node_trading_state(&observer, TradingState::Halted, MODE_ARRIVES),
        "a `y` on a pipe CONFIRMS — a pipe is not a refusal\n{transcript}"
    );
}

/// **`--json` without `--yes` hid the preview and printed the prompt on stdout**, so a `y` confirmed unseen
/// and stdout stopped being one JSON document. The preview and the prompt go to stderr; stdout is the JSON
/// answer or, for a `no`, empty. `--json --yes` reads nothing, so it stays as it was: nothing on stderr.
#[test]
fn json_without_yes_previews_on_stderr_and_keeps_stdout_one_document() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let never = never_held_id_of_a_known_row(addr, settings.path());
    let cancel = ["order", "cancel", never.as_str(), "--json", "--no-wait"];

    let no = run_trade_once(addr, settings.path(), &cancel, "n\n");
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", no.stdout, no.stderr);
    assert!(!no.ok, "a declined confirm sends nothing\n{transcript}");
    assert!(no.stdout.is_empty(), "stdout carries nothing but the JSON answer\n{transcript}");
    assert!(no.stderr.contains("preview: "), "{transcript}");
    assert!(no.stderr.contains(never.as_str()), "the prompt is for what was shown\n{transcript}");
    assert!(no.stderr.contains("confirm? [y/N]"), "{transcript}");
    assert!(no.stderr.contains("nothing was sent"), "{transcript}");

    let yes = run_trade_once(addr, settings.path(), &cancel, "y\n");
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", yes.stdout, yes.stderr);
    assert!(yes.ok, "{transcript}");
    let doc: serde_json::Value = serde_json::from_str(yes.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is one JSON object ({e}):\n{transcript}"));
    assert_eq!(doc["outcome"], "accepted", "{transcript}");
    assert!(yes.stderr.contains("confirm? [y/N]"), "{transcript}");

    let mut unattended = cancel.to_vec();
    unattended.push("--yes");
    let run = run_trade_once(addr, settings.path(), &unattended, "");
    assert!(run.ok && run.stderr.is_empty(), "{}", run.stderr);
    assert!(serde_json::from_str::<serde_json::Value>(run.stdout.trim()).is_ok(), "{}", run.stdout);
}

/// A fresh paper node proven Active (the premise), then `vike-trader trade halt` run ONCE against it
/// WITHOUT `--yes`, with `stdin` on the pipe. Returns the mount (hold it for the case), the
/// observer that reads the node's own mode, the run and its transcript.
fn halt_without_yes(stdin: &str) -> (StrategyCorePaper, TradehubCoreHandle, Run, String) {
    let (mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let observer =
        TradehubCoreHandle::connect(addr, OBSERVE_KEY.as_bytes()).expect("observe connect");
    assert!(
        node_trading_state(&observer, TradingState::Active, MODE_ARRIVES),
        "premise: the node is Active"
    );

    let run = run_trade_once(addr, settings.path(), &["halt"], stdin);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    (mount, observer, run, transcript)
}

/// The removed `state` verb, at the one-shot spelling: it must refuse AND name what replaced it.
/// A runbook line is what gets pasted at 3am, and `vike-trader trade state halted` was one.
#[test]
fn the_removed_state_verb_names_its_replacements_instead_of_being_an_unknown_argument() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);

    let run = run_trade_once(addr, settings.path(), &["state", "halted"], "");
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(!run.ok, "the removed verb must fail\n{transcript}");
    assert!(run.stderr.contains("REMOVED"), "{transcript}");
    assert!(run.stderr.contains("`halt`"), "it must name the WRITE that replaced it\n{transcript}");
    assert!(run.stderr.contains("`status`"), "…and the READ\n{transcript}");
}
