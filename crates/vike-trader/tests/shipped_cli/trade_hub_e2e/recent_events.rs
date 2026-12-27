//! The look at the node's recent events after an acknowledged write: `--json`, outcomes, brackets.

use super::*;

// ── the look at the node's recent events after an acknowledged write ─────────────────────────────

/// `vike-trader trade order <args> --yes --json` against a fresh paper node, as the one JSON object it
/// prints (a `--json` answer prints nothing else on stdout).
fn one_shot_json(args: &[&str]) -> (serde_json::Value, String) {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let argv: Vec<&str> = ["order"].into_iter().chain(args.iter().copied()).collect();
    let run = run_trade_once(addr, settings.path(), &argv, "");
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.ok, "an ACCEPTED write exits 0:\n{transcript}");
    let doc = serde_json::from_str(run.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is one JSON object ({e}):\n{transcript}"));
    (doc, transcript)
}

/// **A write the node ACKNOWLEDGED and its core then REFUSED says so in its `--json` answer.** A
/// cancel of an id the node never held is Acked, and the core rings an `OrderCancelRejected` line in
/// its recent events a moment later: the answer carries it as `node_event` and `waited_ms`, and keeps
/// the `outcome` and `order_client_id` keys scripts already read.
#[test]
fn a_cancel_the_core_refuses_reports_the_rejection_in_the_json() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let never = never_held_id_of_a_known_row(addr, settings.path());
    let run = run_trade_once(
        addr,
        settings.path(),
        &["order", "cancel", never.as_str(), "--yes", "--json"],
        "",
    );
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.ok, "an ACCEPTED write exits 0:\n{transcript}");
    let doc: serde_json::Value = serde_json::from_str(run.stdout.trim()).expect(&transcript);
    assert_eq!(doc["outcome"], "accepted", "{transcript}");
    assert_eq!(doc["order_client_id"], never.as_str(), "{transcript}");
    assert_eq!(doc["node_event"]["kind"], "OrderCancelRejected", "{transcript}");
    let reason = doc["node_event"]["reason"].as_str().expect("a rejection carries its reason");
    assert!(reason.contains("order registry"), "{reason}");
    assert!(doc["waited_ms"].as_u64().expect("waited_ms") < 2_000, "it stopped at the line");
}

/// **A cancel of an id of no row the node knows is refused at the door, before any `Ack`**, in the words the core
/// said after one before: the door looks the id up in the core's table and never enters it there (`crates/vike-tradehub/src/server/control/lowering.rs`'s `unknown_order_refusal`).
#[test]
fn a_cancel_of_an_id_the_node_knows_no_row_of_is_refused_at_the_door() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let run = run_trade_once(
        addr,
        settings.path(),
        &["order", "cancel", "NOSUCHORDER1", "--yes", "--json"],
        "",
    );
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(!run.ok, "a refused write fails:\n{transcript}");
    assert!(!run.stdout.contains("accepted"), "nothing was Acked:\n{transcript}");
    assert!(
        transcript.contains("node rejected the command")
            && transcript.contains("`NOSUCHORDER1` is not in this node's order registry"),
        "{transcript}"
    );
}

/// **A write the core ACCEPTED says so**: a resting limit order the paper venue acknowledges is
/// answered by its `OrderAccepted` line.
#[test]
fn a_submit_the_core_accepts_reports_the_acceptance_in_the_json() {
    let (doc, transcript) =
        one_shot_json(&["submit", "polymarket", TOKEN, "buy", "20", "@0.40", "--yes", "--json"]);
    assert_eq!(doc["outcome"], "accepted", "{transcript}");
    assert_eq!(doc["node_event"]["kind"], "OrderAccepted", "{transcript}");
    assert_eq!(doc["node_event"]["reason"], serde_json::Value::Null, "{transcript}");
}

/// **A node that says nothing about a mass-cancel** (there was nothing to cancel) is waited for up to
/// the bound and then reported as not seen; `--no-wait` skips the look and the answer is exactly what
/// it was before it existed.
#[test]
fn silence_after_a_mass_cancel_is_reported_and_no_wait_skips_it() {
    let started = std::time::Instant::now();
    let (doc, transcript) = one_shot_json(&["mass-cancel", "--yes", "--json"]);
    assert_eq!(doc["outcome"], "accepted", "{transcript}");
    assert_eq!(doc["node_event"], serde_json::Value::Null, "{transcript}");
    let waited = doc["waited_ms"].as_u64().expect("waited_ms");
    assert!((1_900..=2_600).contains(&waited), "it waited out the 2 s bound, not more: {waited}");
    assert!(started.elapsed().as_millis() >= u128::from(waited));

    let (doc, transcript) = one_shot_json(&["mass-cancel", "--yes", "--json", "--no-wait"]);
    assert_eq!(doc["outcome"], "accepted", "{transcript}");
    assert!(
        doc.get("node_event").is_none() && doc.get("waited_ms").is_none(),
        "--no-wait leaves the answer as it was:\n{transcript}"
    );
}

/// The human answer: the receipt line first, unchanged in its leading words, then one `outcome:` line.
#[test]
fn the_human_answer_adds_one_outcome_line_after_the_receipt() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let never = never_held_id_of_a_known_row(addr, settings.path());
    let run =
        run_trade_once(addr, settings.path(), &["order", "cancel", never.as_str(), "--yes"], "");
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.ok, "{transcript}");
    let lines: Vec<&str> = run.stdout.lines().collect();
    let said = format!("accepted by the node (order client id {never})");
    let receipt = lines
        .iter()
        .position(|l| l.starts_with(&said))
        .unwrap_or_else(|| panic!("the receipt line keeps its leading words\n{transcript}"));
    assert!(
        lines[receipt + 1].starts_with("outcome: OrderCancelRejected ("),
        "the outcome line follows it\n{transcript}"
    );
    assert_eq!(lines.len(), receipt + 2, "and it is the last line\n{transcript}");
}

/// The order client ids the node's own `OrderRejected` twins name, oldest first, each said in the reader's table the
/// frame was read into: read off the twins, never parsed off a line.
fn rejected_order_client_ids(observer: &TradehubCoreHandle) -> Vec<String> {
    let sessions = vike_tradehub_client::observe_decode::reader_sessions();
    let snap = observer.snapshot();
    snap.recent_notes
        .iter()
        .flatten()
        .filter(|twin| twin.event_kind() == Some(vike_model::events::EventKind::OrderRejected))
        .filter_map(|twin| twin.order_client_id)
        .map(|key| sessions.render(key).as_str().to_owned())
        .collect()
}

/// **`vike-trader trade order bracket` sends the desktop's TP/SL command through the REAL door and the
/// REAL core, and prints the core's whole-bracket refusal with the three legs' order client ids.**
///
/// Polymarket's capability row has no `stop` kind, so the core refuses a bracket on this paper node
/// WHOLE (`crates/vike-tradehub/tests/daemon/venue_routing/bracket.rs`'s
/// `a_bracket_its_venue_cannot_hold_is_refused_whole_and_strands_no_exit` is the same refusal from a
/// hand-built frame): three rejected legs, the culprit's own reason and two `BRACKET_ATOMIC_REFUSED`
/// siblings naming it, and one `bracket on <venue> REFUSED WHOLE` note (rendered from its catalog id).
/// The CLI cannot know the order client ids (the core mints them after the Ack), so it prints them from the ring, and this test holds
/// them to the node's OWN order table (an independent observe connection), not to the printed lines.
///
/// The bracket is sent TWICE on one node, human answer then `--json`: the second answer must carry
/// the second bracket's order client ids, never the first's (the ring still holds the first bracket's lines).
#[test]
fn a_bracket_the_venue_cannot_hold_is_refused_whole_and_the_answer_names_its_three_legs() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let observer =
        TradehubCoreHandle::connect(addr, OBSERVE_KEY.as_bytes()).expect("observe connect");
    warm_the_polymarket_engine(addr, settings.path(), &observer);
    let bracket = |extra: &[&str]| run_bracket(addr, settings.path(), extra);

    // The human answer: the preview, the receipt, the outcome line and one `leg:` line per leg.
    let first = bracket(&[]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", first.stdout, first.stderr);
    assert!(
        first.ok,
        "an ACCEPTED bracket exits 0, refused whole by the core or not:\n{transcript}"
    );
    assert!(
        first.stdout.contains(
            "preview: BRACKET buy polymarket CLI_TRADE_E2E_TOKEN qty=20 entry=0.4 stop-loss=0.3 \
             take-profit=0.5 account=-"
        ),
        "{transcript}"
    );
    assert!(first.stdout.contains("accepted by the node"), "{transcript}");
    let outcome = first
        .stdout
        .lines()
        .find(|l| {
            l.starts_with(
                "outcome: note (bracket on polymarket REFUSED WHOLE, nothing was sent: \
                 error [order.group.leg_refused]: its leg 1 is refused (",
            )
        })
        .unwrap_or_else(|| panic!("the core's whole-bracket refusal is printed\n{transcript}"));
    assert!(outcome.contains("venue=polymarket"), "{outcome}");
    let first_legs: Vec<&str> =
        first.stdout.lines().filter_map(|l| l.strip_prefix("  leg: ")).collect();
    assert_eq!(first_legs.len(), 3, "three rejected legs\n{transcript}");

    // The `--json` answer carries the same three as `node_event.legs`.
    let second = bracket(&["--json"]);
    let transcript =
        format!("--- stdout ---\n{}\n--- stderr ---\n{}", second.stdout, second.stderr);
    assert!(second.ok, "{transcript}");
    let doc: serde_json::Value = serde_json::from_str(second.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is one JSON object ({e}):\n{transcript}"));
    assert_eq!(doc["outcome"], "accepted", "{transcript}");
    assert_eq!(doc["node_event"]["kind"], "note", "{transcript}");
    let second_legs: Vec<String> = doc["node_event"]["legs"]
        .as_array()
        .unwrap_or_else(|| panic!("a bracket's node_event carries its legs\n{transcript}"))
        .iter()
        .map(|l| l.as_str().expect("a leg is a ring line").to_string())
        .collect();
    assert_eq!(second_legs.len(), 3, "{transcript}");

    // Each printed leg is one of the node's own `OrderRejected` twins (an independent observe connection), said as the
    // twin says it: its order client id comes off the twin, never out of the printed line.
    let mut rejected = Vec::new();
    assert!(
        wait_until(Duration::from_secs(MODE_ARRIVES), || {
            rejected = rejected_order_client_ids(&observer);
            rejected.len() >= 6
        }),
        "the node's frame carries both brackets' rejected legs: {rejected:?}"
    );
    let id_of = |leg: &str| -> String {
        let said = |id: &&String| leg.starts_with(&format!("OrderRejected {id} ("));
        rejected.iter().find(said).cloned().unwrap_or_else(|| {
            panic!("the leg is one of the node's rejected twins: {leg} / {rejected:?}")
        })
    };

    // The shape of one refused group, in each answer: ONE row with the culprit's own reason and TWO
    // siblings that name that row's order client id and the leg that is refused.
    for legs in [first_legs.iter().map(|l| l.to_string()).collect::<Vec<_>>(), second_legs.clone()]
    {
        assert!(legs.iter().all(|l| l.starts_with("OrderRejected ")), "{legs:?}");
        let culprit = legs
            .iter()
            .find(|l| !l.contains("BRACKET_ATOMIC_REFUSED"))
            .unwrap_or_else(|| panic!("the culprit's own row is among the legs: {legs:?}"));
        let culprit = id_of(culprit);
        let siblings = legs.iter().filter(|l| l.contains("BRACKET_ATOMIC_REFUSED")).count();
        assert_eq!(siblings, 2, "{legs:?}");
        assert!(
            legs.iter().filter(|l| l.contains("BRACKET_ATOMIC_REFUSED")).all(|l| l.contains(
                &format!(
                    "BRACKET_ATOMIC_REFUSED: culprit={culprit} leg=stop_loss venue=polymarket)"
                )
            )),
            "the siblings name the culprit and the leg: {legs:?}"
        );
    }

    // The two answers name SIX different orders, and the node's own table holds every one of them
    // REJECTED, with nothing held off the venue.
    let order_client_ids: Vec<String> =
        first_legs.iter().map(|l| id_of(l)).chain(second_legs.iter().map(|l| id_of(l))).collect();
    let distinct: std::collections::BTreeSet<&String> = order_client_ids.iter().collect();
    assert_eq!(
        distinct.len(),
        6,
        "the second answer must not repeat the first's order client ids: {order_client_ids:?}"
    );
    assert!(
        wait_until(Duration::from_secs(MODE_ARRIVES), || {
            let snap = observer.snapshot();
            order_client_ids.iter().all(|c| {
                // the printed id looked up in the reader's table the frame was read into (O-3)
                let key = vike_tradehub_client::observe_decode::reader_sessions().lookup(c);
                snap.orders
                    .iter()
                    .any(|o| Some(o.order_client_id) == key && o.status == "REJECTED".into())
            })
        }),
        "every leg an answer named is REJECTED in the node's own order table: {order_client_ids:?}"
    );
    assert!(observer.snapshot().held_exits.is_empty(), "no exit is left held off the venue");
}

/// A bracket names its account, and the door REFUSES a named account while it has published no engine roster (unlike
/// a submit, which it lets through). A feed-less node publishes only when its state goes dirty, so a far resting limit
/// warms it up (`trade_plane_cli.rs` does the same), and then the engine's block is waited for.
fn warm_the_polymarket_engine(addr: SocketAddr, settings: &Path, observer: &TradehubCoreHandle) {
    let warm = run_trade_once(
        addr,
        settings,
        &["order", "submit", "polymarket", TOKEN, "buy", "20", "@0.40", "--yes", "--no-wait"],
        "",
    );
    assert!(
        warm.ok,
        "the warm-up order is accepted:\n--- stdout ---\n{}\n--- stderr ---\n{}",
        warm.stdout, warm.stderr
    );
    assert!(
        wait_until(Duration::from_secs(MODE_ARRIVES), || observer
            .snapshot()
            .venues
            .iter()
            .any(|v| v.route_key == Some("polymarket".into())
                && v.symbols.iter().any(|s| *s == TOKEN))),
        "premise: the node publishes the polymarket engine and the symbol it trades, saw {:?}",
        observer.snapshot().venues.iter().map(|v| (&v.route_key, &v.symbols)).collect::<Vec<_>>()
    );
}

/// One `trade order bracket ... --yes` on the paper mount's symbol, `extra` appended.
fn run_bracket(addr: SocketAddr, settings: &Path, extra: &[&str]) -> Run {
    let mut args = vec![
        "order",
        "bracket",
        "polymarket",
        TOKEN,
        "buy",
        "20",
        "@0.40",
        "--stop-loss",
        "0.30",
        "--take-profit",
        "0.50",
        "--yes",
    ];
    args.extend_from_slice(extra);
    run_trade_once(addr, settings, &args, "")
}

/// **A retried bracket cannot place a second bracket** (P4 #12; decision 0303 verdict 3, a retry reuses the id): the
/// CLI mints the group stem and shows it (`group=<stem>`), and the same line sent again with `--order-client-id <stem>`
/// is refused WHOLE by the node's door before its answer, on the venue rung. The node's own table is the judge: the
/// first send's three legs and not one order more under that stem.
#[test]
fn a_bracket_retried_under_its_stem_is_refused_whole_and_places_nothing() {
    let (_mount, addr) = spawn_hub();
    let settings = common::device_settings_dir(CONTROL_KEY);
    let observer =
        TradehubCoreHandle::connect(addr, OBSERVE_KEY.as_bytes()).expect("observe connect");
    warm_the_polymarket_engine(addr, settings.path(), &observer);

    let first = run_bracket(addr, settings.path(), &["--no-wait"]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", first.stdout, first.stderr);
    assert!(first.ok, "{transcript}");
    let stem = first
        .stdout
        .lines()
        .find_map(|l| l.strip_prefix("preview: BRACKET ")?.split(" group=").nth(1))
        .unwrap_or_else(|| panic!("the preview names the minted stem\n{transcript}"))
        .to_string();
    assert!(vike_model::orders::client_id::OrderClientIdStem::given(&stem).is_some(), "{stem}");
    let legs = || {
        let sessions = vike_tradehub_client::observe_decode::reader_sessions();
        let snap = observer.snapshot();
        snap.orders
            .iter()
            .filter(|o| sessions.render(o.order_client_id).as_str().starts_with(&stem))
            .count()
    };
    assert!(
        wait_until(Duration::from_secs(MODE_ARRIVES), || legs() == 3),
        "the first send's three legs reach the node's table under {stem}\n{transcript}"
    );

    let retry = run_bracket(addr, settings.path(), &["--order-client-id", stem.as_str()]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", retry.stdout, retry.stderr);
    assert_eq!(retry.code, Some(5), "refused by the node, the venue rung\n{transcript}");
    assert!(
        retry.stdout.contains(&format!("group={stem}")),
        "the retry sends the pinned stem\n{transcript}"
    );
    assert!(
        retry.stderr.contains("error [tradehub.bracket.order_client_id_used]"),
        "the door refuses the bracket whole\n{transcript}"
    );
    assert!(
        !wait_until(Duration::from_secs(MODE_STAYS_AWAY), || legs() != 3),
        "the retry placed nothing: still the first send's three legs under {stem}"
    );
}
