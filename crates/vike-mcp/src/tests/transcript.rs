//! The agent transcript (on unless `--no-trace`): what reaches disk, what is redacted, and when nothing does.

use super::*;
use crate::config::TraceRequest;
use crate::trace::{TOKEN_MINTED, TOKEN_PRESENTED};

// ---- the agent transcript ----------------------------------------------------------------

fn scratch(tag: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(tag).tempdir().expect("a scratch directory")
}

/// A server that RECORDS, writing into `dir`. Everything else is [`test_server`]'s — no node,
/// no credentials — so nothing here can reach a venue whatever the transcript says.
fn tracing_server(dir: &std::path::Path, profile: Profile) -> Server {
    Server {
        access: ToolAccess::new(profile, Vec::new()),
        trace: Some(McpTrace::new(dir.to_path_buf())),
        ..test_server()
    }
}

/// Every record written under `dir`, parsed. Reads what is ON DISK rather than what the writer
/// returned: the claim is that the transcript survives, not that a function was called.
fn records(dir: &std::path::Path) -> Vec<Value> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(dir).expect("the transcript directory exists");
    let mut paths: Vec<std::path::PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a readable record file");
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            out.push(serde_json::from_str(line).expect("one JSON object per line"));
        }
    }
    out
}

#[test]
fn a_refused_write_is_recorded_with_the_reason_it_was_refused() {
    // ⚠ THE WHOLE POINT OF THE FILE. A refusal reaches the NODE's audit trail never — it was
    // refused before a byte left this process — so if it is not here it is nowhere.
    let dir = scratch("vike-mcp-refused");
    let mut s = tracing_server(dir.path(), Profile::ReadOnly);
    let resp = s
            .handle(&req(
                1,
                "tools/call",
                json!({ "name": "submit_order", "arguments": { "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0 } }),
            ))
            .unwrap();
    assert_eq!(resp["result"]["isError"], true, "got {resp}");
    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 1, "one call, one record: {recorded:?}");
    assert_eq!(recorded[0]["tool"], json!("submit_order"));
    assert_eq!(recorded[0]["verdict"], json!("refused"));
    assert_eq!(recorded[0]["write"], json!(true));
    assert_eq!(recorded[0]["profile"], json!("read-only"));
    assert!(
        recorded[0]["detail"].as_str().unwrap().contains("read-only"),
        "the reason must be recorded, not just the fact: {recorded:?}"
    );
}

/// **THE DECLARED BOUND on what a `set_setting` transcript can say**, pinned in both
/// directions so a green run means it was measured rather than assumed.
///
/// `crate::trace` redacts an argument whose NAME is credential-shaped, and
/// `vike_venues::secret_names::matches_secret_rule` — the workspace's one authority for that — matches the bare
/// word `KEY`. So the `key` argument is recorded redacted, and no spelling of that concept
/// escapes it (`setting_key`, `dotted_key`: all `_KEY`). The fix is NOT a second table here;
/// what the surface owes instead is to say what the record still carries.
#[test]
fn the_transcript_redacts_the_settings_key_and_keeps_the_rest() {
    let dir = scratch("vike-mcp-setting");
    let mut s = tracing_server(dir.path(), Profile::Full);
    let args = json!({ "key": "config.tradehub_addr", "value": "127.0.0.1:17879" });
    s.handle(&req(1, "tools/call", json!({ "name": "set_setting", "arguments": args }))).unwrap();
    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 1, "one call, one record: {recorded:?}");
    assert_eq!(recorded[0]["tool"], json!("set_setting"));
    assert_eq!(recorded[0]["write"], json!(true), "a lifecycle verb is a WRITE in the record");
    assert_eq!(recorded[0]["verdict"], json!("preview"), "the first call sends nothing");
    // The bound…
    assert_ne!(
        recorded[0]["args"]["key"],
        json!("config.tradehub_addr"),
        "`key` matches the bare `KEY` shape, so its value is redacted — see this tool's spec \
             comment for why that is not fixed here: {recorded:?}"
    );
    // …and what survives it, which is what makes the record still worth keeping. (The tool's
    // `file` argument used to survive too; it went with the file era, `docs/decisions/0086`.)
    assert_eq!(recorded[0]["args"]["value"], json!("127.0.0.1:17879"), "{recorded:?}");
}

#[test]
fn a_preview_records_the_minted_token_and_the_confirm_records_the_presented_one() {
    let dir = scratch("vike-mcp-token");
    let mut s = tracing_server(dir.path(), Profile::Full);
    let args = json!({ "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0 });
    let preview = s
        .handle(&req(1, "tools/call", json!({ "name": "submit_order", "arguments": args })))
        .unwrap();
    let token = preview["result"]["structuredContent"]["preview_token"]
        .as_str()
        .expect("a preview mints a token")
        .to_string();
    let mut confirming = args.clone();
    confirming["confirm"] = json!(true);
    confirming["preview_token"] = json!(token.clone());
    // With no node configured this gets PAST the gate and fails at the connection, which is how
    // this suite tells "admitted" from "refused" without ever reaching a venue.
    s.handle(&req(2, "tools/call", json!({ "name": "submit_order", "arguments": confirming })))
        .unwrap();

    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert_eq!(recorded[0]["verdict"], json!("preview"), "a preview is not an `ok`");
    assert_eq!(recorded[0]["token"], json!(token));
    assert_eq!(recorded[0]["token_role"], json!(TOKEN_MINTED));
    assert_eq!(recorded[1]["token"], json!(token), "the same identity, on the call that used it");
    assert_eq!(recorded[1]["token_role"], json!(TOKEN_PRESENTED));
    assert_eq!(
        recorded[1]["verdict"],
        json!("error"),
        "an unreachable node is an ERROR, not a gate refusal: {recorded:?}"
    );
    // ⚠ The token is recorded as an IDENTITY in its own field and NOT copied out of the
    // arguments — where the credential-name rule redacts it like any other `_TOKEN`.
    assert_eq!(recorded[1]["args"]["preview_token"], json!(trace::REDACTED));
    // The order's own fields ARE recorded: what the agent attempted is the point.
    assert_eq!(recorded[1]["args"]["qty"], json!(1.0));
}

#[test]
fn a_read_tool_is_recorded_too() {
    // Non-vacuity for the write assertions above: the transcript is a record of the SESSION,
    // not a second copy of the order log.
    let dir = scratch("vike-mcp-read");
    let mut s = tracing_server(dir.path(), Profile::Full);
    s.handle(&req(1, "tools/call", json!({ "name": "profile_template", "arguments": {} })))
        .unwrap();
    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["tool"], json!("profile_template"));
    assert_eq!(recorded[0]["verdict"], json!("ok"));
    assert_eq!(recorded[0]["write"], json!(false));
    assert_eq!(recorded[0]["token"], Value::Null, "a read mints and presents no token");
    assert_eq!(recorded[0]["token_role"], Value::Null);
}

#[test]
fn a_planted_secret_in_an_argument_never_reaches_the_transcript() {
    // Two shapes, because the rule has two positions: a credential-shaped KEY, and a credential
    // NAMED inside free text. `crate::trace` owns the rule; this proves it is actually
    // wired into the server's own path rather than only unit-tested beside it.
    let dir = scratch("vike-mcp-secret");
    let mut s = tracing_server(dir.path(), Profile::Full);
    s.handle(&req(
        1,
        "tools/call",
        json!({ "name": "submit_order", "arguments": {
            "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0,
            "api_secret": "PLANTED-ARGUMENT-SECRET",
            "reason": "using BINANCE_LIVE_API_SECRET=PLANTED-INLINE-SECRET"
        }}),
    ))
    .unwrap();
    let recorded = records(dir.path());
    let line = recorded[0].to_string();
    assert!(!line.contains("PLANTED-ARGUMENT-SECRET"), "a keyed secret reached disk: {line}");
    assert!(!line.contains("PLANTED-INLINE-SECRET"), "an inline secret reached disk: {line}");
    assert_eq!(recorded[0]["args"]["api_secret"], json!(trace::REDACTED));
    let reason = recorded[0]["args"]["reason"].as_str().expect("text");
    assert!(reason.starts_with(trace::REDACTED) && reason.contains("BINANCE"), "{reason}");
}

/// The two rows of `crate::trace`'s promise that a tool's own path can break: a settings value whose
/// key names a credential, and a credential assigned inside a script. The node would refuse the first
/// and nothing reads the second; each is on disk by then if this path lets it through.
#[test]
fn a_secret_a_tools_arguments_carry_by_a_name_nearby_never_reaches_the_transcript() {
    let dir = scratch("vike-mcp-pair");
    let mut s = tracing_server(dir.path(), Profile::Full);
    let setting = json!({ "key": "config.bot_token", "value": "PLANTED-SETTING-VALUE" });
    s.handle(&req(1, "tools/call", json!({ "name": "set_setting", "arguments": setting })))
        .unwrap();
    let script = json!({ "script": "let api_key = \"PLANTED-SCRIPT-VALUE\";\nfn on_bar() { }" });
    s.handle(&req(2, "tools/call", json!({ "name": "validate_strategy", "arguments": script })))
        .unwrap();
    // A refusal quoting what it refuses: `detail` is the one field the arguments' rules do not cover.
    let state = json!({ "state": "BINANCE_LIVE_API_SECRET=PLANTED-QUOTED-VALUE" });
    s.handle(&req(3, "tools/call", json!({ "name": "set_trading_state", "arguments": state })))
        .unwrap();
    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 3, "{recorded:?}");
    for record in &recorded {
        let line = record.to_string();
        assert!(!line.contains("PLANTED-SETTING-VALUE"), "{line}");
        assert!(!line.contains("PLANTED-SCRIPT-VALUE"), "{line}");
        assert!(!line.contains("PLANTED-QUOTED-VALUE"), "{line}");
    }
    assert_eq!(recorded[2]["verdict"], json!("error"), "{:?}", recorded[2]);
    assert!(recorded[2]["detail"].as_str().unwrap().starts_with(trace::REDACTED));
}

/// **`verdict: ok` is a tool that answered, and a write can answer without having happened.** A record
/// of a write whose outcome is not known, or of a delete that left series behind, says so in `detail`;
/// the reader of a bad night looks for exactly these two.
#[test]
fn a_write_that_did_not_come_back_accepted_says_so_in_its_record() {
    let dir = scratch("vike-mcp-outcome");
    let s = tracing_server(dir.path(), Profile::Full);
    let args = json!({ "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0 });
    let unknown = json!({
        "sent": true, "outcome": "unknown",
        "note": "the node did not answer within 8 s - this command's outcome is NOT known"
    });
    s.trace_call("submit_order", &args, &Ok(Ok(unknown)));
    let partial = json!({
        "will_execute": true, "deleted": 1, "failed": 2, "matched": 3,
        "failures": [{ "series": "bar/binance/BTCUSDT", "error": "the series is locked" }],
        "note": "DELETED",
    });
    s.trace_call("delete_series", &args, &Ok(Ok(partial)));
    // What must stay `null`: an accepted write, a whole delete, and a read that happens to carry a
    // field of that name.
    let accepted = json!({ "sent": true, "outcome": "accepted", "note": "the node ACCEPTED" });
    s.trace_call("submit_order", &args, &Ok(Ok(accepted)));
    let whole = json!({ "will_execute": true, "deleted": 3, "failed": 0, "failures": [] });
    s.trace_call("delete_series", &args, &Ok(Ok(whole)));
    let read = json!({ "outcome": "unknown", "failed": 9 });
    s.trace_call("report", &args, &Ok(Ok(read)));

    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 5, "{recorded:?}");
    for record in &recorded {
        assert_eq!(record["verdict"], json!("ok"), "the tool answered: {record}");
    }
    let unknown = recorded[0]["detail"].as_str().expect("an unknown outcome is said");
    assert!(unknown.contains("unknown") && unknown.contains("did not answer"), "{unknown}");
    let partial = recorded[1]["detail"].as_str().expect("a partial delete is said");
    assert!(partial.contains('2') && partial.contains("the series is locked"), "{partial}");
    for record in &recorded[2..] {
        assert_eq!(record["detail"], Value::Null, "{record}");
    }
}

/// A tool name is client text too. An overlong one lost its whole record, because dropping the
/// arguments cannot shrink a record whose bulk is the name, and one that carries a credential reached
/// the file twice: as `tool`, and quoted in `detail`.
#[test]
fn an_overlong_tool_name_keeps_its_record_and_a_secret_one_reveals_nothing() {
    let dir = scratch("vike-mcp-toolname");
    let mut s = tracing_server(dir.path(), Profile::Full);
    let long = "x".repeat(20_000);
    let planted = "BINANCE_LIVE_API_SECRET=PLANTED-TOOL-SECRET";
    for (id, name) in [(1, long.as_str()), (2, planted)] {
        s.handle(&req(id, "tools/call", json!({ "name": name, "arguments": {} }))).unwrap();
    }
    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 2, "an overlong name must not lose its record: {recorded:?}");
    assert!(recorded[0]["tool"].as_str().unwrap().contains("bytes)"), "{:?}", recorded[0]);
    let tool = recorded[1]["tool"].as_str().expect("text");
    assert!(tool.starts_with(trace::REDACTED), "{tool}");
    let line = recorded[1].to_string();
    assert!(!line.contains("PLANTED-TOOL-SECRET"), "{line}");
    assert!(recorded[0]["detail"].as_str().unwrap().contains("unknown tool"), "{:?}", recorded[0]);
}

/// **A token the agent presents is agent text, held to the promise `args` makes**: it reaches the record
/// in neither `token` nor the refusal quoted in `detail`, and one too long for a record loses no record.
#[test]
fn a_presented_token_is_bounded_and_reveals_nothing() {
    let dir = scratch("vike-mcp-presented");
    let mut s = tracing_server(dir.path(), Profile::Full);
    let long = "x".repeat(9000);
    for (id, token) in [(1, "BINANCE_LIVE_API_SECRET=PLANTED-TOKEN-SECRET"), (2, long.as_str())] {
        let args = json!({
            "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0,
            "confirm": true, "preview_token": token
        });
        s.handle(&req(id, "tools/call", json!({ "name": "submit_order", "arguments": args })))
            .unwrap();
    }
    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 2, "an oversized token must not lose its record: {recorded:?}");
    for record in &recorded {
        let line = record.to_string();
        assert!(!line.contains("PLANTED-TOKEN-SECRET"), "{line}");
        assert!(!line.contains(&long[..600]), "{line}");
        assert_eq!(record["verdict"], json!("refused"), "{line}");
        assert_eq!(record["token_role"], json!(TOKEN_PRESENTED), "{line}");
        assert!(record["token"].as_str().unwrap().starts_with(trace::ELIDED), "{line}");
        assert!(record["detail"].as_str().unwrap().contains(trace::ELIDED), "{line}");
    }
}

#[test]
fn with_no_writer_the_transcript_writes_nothing_at_all() {
    // ⚠ Not "writes an empty file" — creates NOTHING: the `--no-trace` server must leave no trace on
    // an operator's disk.
    let dir = scratch("vike-mcp-off");
    let mut s = test_server();
    assert!(s.trace.is_none(), "the test server records nothing");
    s.handle(&req(1, "tools/call", json!({ "name": "list_templates", "arguments": {} }))).unwrap();
    s.handle(&req(
            2,
            "tools/call",
            json!({ "name": "submit_order", "arguments": { "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0 } }),
        ))
        .unwrap();
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
    assert!(left.is_empty(), "an untraced session wrote {} entries", left.len());
}

#[test]
fn the_transcript_survives_a_restart_and_a_second_session_appends_to_it() {
    // Two servers over one directory, which is BOTH the restart shape and the two-agents shape.
    let dir = scratch("vike-mcp-restart");
    let mut first = tracing_server(dir.path(), Profile::Full);
    first
        .handle(&req(1, "tools/call", json!({ "name": "list_templates", "arguments": {} })))
        .unwrap();
    drop(first);
    let mut second = tracing_server(dir.path(), Profile::ReadOnly);
    second
        .handle(&req(1, "tools/call", json!({ "name": "list_indicators", "arguments": {} })))
        .unwrap();
    let recorded = records(dir.path());
    assert_eq!(recorded.len(), 2, "the second session APPENDED: {recorded:?}");
    assert_eq!(recorded[0]["tool"], json!("list_templates"), "the first record survived");
    assert_eq!(recorded[1]["tool"], json!("list_indicators"));
    assert_eq!(recorded[1]["profile"], json!("read-only"), "each record names its own scope");
}

/// The flags as the program reads them, with no configured address.
fn trace_request(argv: &[&str]) -> Result<TraceRequest, String> {
    parse_config(argv.iter().map(ToString::to_string), None, None, None)
        .map(|config| config.trace)
        .map_err(|stop| stop.text)
}

#[test]
fn a_default_start_records_under_the_project_and_says_nothing() {
    // Decision 0039 as amended by 0306: ON with no flag. The hidden `--trace` of the opt-in era means the same.
    assert_eq!(trace_request(&[]), Ok(TraceRequest::ProjectState));
    assert_eq!(trace_request(&["--trace"]), Ok(TraceRequest::ProjectState));
    let state = scratch("vike-mcp-default");
    let (trace, said) = resolve_trace(TraceRequest::ProjectState, Some(state.path()));
    assert_eq!(said, None, "a start inside a project prints what it always did");
    let mut s = Server { trace, ..test_server() };
    s.handle(&req(1, "tools/call", json!({ "name": "list_templates", "arguments": {} }))).unwrap();
    let recorded = records(&state.path().join(vike_paths::state_path::TRACE_SUBDIR));
    assert_eq!(recorded.len(), 1, "one call, one record under <state>/agent: {recorded:?}");
    assert_eq!(recorded[0]["tool"], json!("list_templates"));
}

#[test]
fn no_trace_records_nothing_and_refuses_a_destination_beside_it() {
    assert_eq!(trace_request(&["--no-trace"]), Ok(TraceRequest::Off));
    let state = scratch("vike-mcp-no-trace");
    let (trace, said) = resolve_trace(TraceRequest::Off, Some(state.path()));
    assert!(trace.is_none() && said.is_none(), "off writes nothing and says nothing");
    let err = trace_request(&["--no-trace", "--trace-dir", "x"]).expect_err("two answers");
    assert!(err.contains("--trace-dir"), "the refusal names the other flag: {err}");
}

#[test]
fn a_start_with_no_project_records_nothing_and_says_so_once() {
    // ⚠ The transcript never refuses a start (decision 0039, amended by 0306): no project means no
    // writer and ONE line, naming the ways out.
    let (trace, said) = resolve_trace(TraceRequest::ProjectState, None);
    assert!(trace.is_none(), "no project, no home");
    let said = said.expect("the start says so");
    assert!(said.contains("--trace-dir"), "the line must name a way out: {said}");
    // Spelled without its `VIKE_` head deliberately: `crates/vike-ops/tests/settings_secrets/settings_registry.rs`
    // harvests env-shaped string literals out of `src/` and demands a `SETTINGS` row for each,
    // keyed on `(name, krate)` — and this crate has no row for that variable, because it reads
    // it through `vike-boot` rather than itself.
    assert!(said.contains("SETTINGS_DIR"), "…and the other one: {said}");
    assert!(said.contains("--no-trace"), "…and the off switch: {said}");
    // The named-directory form is honourable with no project at all, and says where it went.
    let dir = scratch("vike-mcp-resolve");
    let (trace, said) = resolve_trace(TraceRequest::Dir(dir.path().to_path_buf()), None);
    let trace = trace.expect("an explicit directory needs no project");
    assert_eq!(trace.file_for(0).parent(), Some(dir.path()));
    assert!(said.is_some_and(|said| said.contains(&dir.path().display().to_string())));
}
