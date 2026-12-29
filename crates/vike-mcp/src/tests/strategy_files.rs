//! The strategy-file tools against a SCRIPTED backtesthub (`vike_backtesthub_client::test_support::spawn_fake_peer`,
//! which serves one connection and records every frame it is sent): a read, a save's preview of a new file and of
//! an overwrite, a confirmed save and its spent token, a folder that moved under a token, a build the builder
//! refuses and one it builds, and the refusals made before anything is dialled.

use std::sync::mpsc::Receiver;
use std::time::Duration;

use vike_backtesthub_client::proto::{
    FEATURE_BUILD_STRATEGY_FILE, FEATURE_STRATEGY_FILES, FEATURE_STRATEGY_SDK, Request, Response,
    WireStrategyFile, request_kind,
};
use vike_backtesthub_client::test_support::spawn_fake_peer;
use vike_client::refusals::{
    RefusalClientBackgroundRun, RefusalClientPreviewToken, RefusalClientStrategyFile,
};
use vike_hub_protocol::hash::sha256_hex;

use super::*;

const FILE: &str = "trend/agent.rhai";
const OLD: &str = "fn on_bar() {}\n";
const NEW: &str = "fn on_bar() { let fast = 1; }\n";
const COMPILE_ERROR: &str = "error[E0425]: cannot find value `x` in this scope";

/// A scripted backtesthub holding `held` at [`FILE`] (`None`: no file there): it reads and lists it, saves any text
/// and answers its sha, and refuses every build with [`COMPILE_ERROR`]. One connection; what it was sent arrives on
/// the receiver once the client hangs up.
fn folder(held: Option<&'static str>) -> (String, Receiver<Vec<Request>>) {
    let features = [FEATURE_STRATEGY_FILES, FEATURE_BUILD_STRATEGY_FILE, FEATURE_STRATEGY_SDK];
    let (addr, seen, _) = spawn_fake_peer(features.map(str::to_string).to_vec(), move |request| {
        Some(match request {
            Request::ReadStrategyFile { file } => match held {
                Some(text) => Response::StrategyFileText { file: file.clone(), text: text.into() },
                None => {
                    Response::Error(format!("strategy file {file:?}: cannot read it: not found"))
                }
            },
            Request::ListStrategyFiles => Response::StrategyFiles(
                held.map(|_| WireStrategyFile { file: FILE.into(), ..WireStrategyFile::default() })
                    .into_iter()
                    .collect(),
            ),
            Request::SaveStrategyFile { file, text, .. } => Response::StrategyFileSaved {
                sha256: sha256_hex(text.as_bytes()),
                file: WireStrategyFile {
                    file: file.clone(),
                    build: Some(vike_backtesthub_client::proto::StrategyFileBuildWire::NotBuilt),
                    ..Default::default()
                },
            },
            Request::BuildStrategyFile { .. } => Response::Error(COMPILE_ERROR.to_string()),
            _ => return None,
        })
    });
    (addr.to_string(), seen)
}

/// The verbs a scripted backtesthub was sent, by their wire names, in order.
fn verbs_sent(seen: &Receiver<Vec<Request>>) -> Vec<&'static str> {
    let sent =
        seen.recv_timeout(Duration::from_secs(30)).expect("the peer reports what it was sent");
    sent.iter().filter(|r| !matches!(r, Request::Ping)).map(request_kind).collect()
}

fn over(addr: &str) -> Server {
    Server { backtest_addr: addr.to_string(), ..test_server() }
}

/// One `tools/call` of `s`, its `result`.
fn tool(s: &mut Server, name: &str, args: Value) -> Value {
    let resp = s.handle(&req(1, "tools/call", json!({ "name": name, "arguments": args })));
    resp.expect("a call is answered")["result"].clone()
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().expect("a text content")
}

/// The confirming call of `args` with `token`.
fn confirming(args: &Value, token: &str) -> Value {
    let mut confirm = args.clone();
    confirm["confirm"] = json!(true);
    confirm["preview_token"] = json!(token);
    confirm
}

fn token_of(preview: &Value) -> String {
    let token = preview["structuredContent"]["preview_token"].as_str();
    token.unwrap_or_else(|| panic!("a preview carries its token: {preview}")).to_string()
}

#[test]
fn read_strategy_file_answers_the_daemons_text_and_its_sha() {
    let (addr, seen) = folder(Some(OLD));
    let read = tool(&mut over(&addr), "read_strategy_file", json!({ "strategy": FILE }));
    assert_eq!(read["isError"], false, "{read}");
    let sha256 = sha256_hex(OLD.as_bytes());
    assert_eq!(
        read["structuredContent"],
        json!({ "strategy": FILE, "text": OLD, "sha256": sha256 })
    );
    assert_eq!(verbs_sent(&seen), ["ReadStrategyFile"]);
}

/// **A save's preview says whether it creates the file or replaces it, and saves nothing**: no file there is
/// `overwrite: false` (read, then the list to tell a missing file from an unreadable one); a file there is
/// `overwrite: true` with the old text's sha256 and size, beside the new text's.
#[test]
fn a_save_previews_a_new_file_or_the_text_it_replaces_and_sends_no_save() {
    let args = json!({ "strategy": FILE, "text": NEW });
    let (addr, seen) = folder(None);
    let preview = tool(&mut over(&addr), "save_strategy_file", args.clone());
    let sc = &preview["structuredContent"];
    assert_eq!((&sc["will_execute"], &sc["overwrite"]), (&json!(false), &json!(false)), "{sc}");
    assert_eq!((&sc["old_sha256"], &sc["old_bytes"]), (&Value::Null, &Value::Null), "{sc}");
    assert_eq!(sc["bytes"], json!(NEW.len()));
    assert_eq!(sc["sha256"], json!(sha256_hex(NEW.as_bytes())));
    assert!(sc["preview_token"].is_string(), "{sc}");
    assert_eq!(verbs_sent(&seen), ["ReadStrategyFile", "ListStrategyFiles"]);

    let (addr, seen) = folder(Some(OLD));
    let preview = tool(&mut over(&addr), "save_strategy_file", args);
    let sc = &preview["structuredContent"];
    assert_eq!((&sc["will_execute"], &sc["overwrite"]), (&json!(false), &json!(true)), "{sc}");
    assert_eq!(sc["old_sha256"], json!(sha256_hex(OLD.as_bytes())));
    assert_eq!(sc["old_bytes"], json!(OLD.len()));
    assert_eq!(verbs_sent(&seen), ["ReadStrategyFile"]);
}

/// **A confirm saves what its preview showed, through its token, once**: the confirm reads the folder again on the
/// connection that saves, the save carries the previewed file and text, and the spent token is refused after.
#[test]
fn a_confirmed_save_writes_what_its_preview_showed_and_its_token_fires_once() {
    let args = json!({ "strategy": FILE, "text": NEW });
    // Each peer's receiver is held to the end, so the peer's report of what it was sent has somewhere to go.
    let (addr, _previewed) = folder(None);
    let mut s = over(&addr);
    let token = token_of(&tool(&mut s, "save_strategy_file", args.clone()));

    let (addr, seen) = folder(None);
    s.backtest_addr = addr;
    let saved = tool(&mut s, "save_strategy_file", confirming(&args, &token));
    let sc = &saved["structuredContent"];
    assert_eq!((&sc["will_execute"], &sc["strategy"]), (&json!(true), &json!(FILE)), "{saved}");
    assert_eq!(
        (&sc["sha256"], &sc["overwrote"]),
        (&json!(sha256_hex(NEW.as_bytes())), &json!(false))
    );
    assert_eq!(sc["state"]["build"], "not built", "{sc}");
    assert_eq!(verbs_sent(&seen), ["ReadStrategyFile", "ListStrategyFiles", "SaveStrategyFile"]);

    let again = tool(&mut s, "save_strategy_file", confirming(&args, &token));
    assert_eq!(again["isError"], true, "{again}");
    let spent = RefusalClientPreviewToken::Unknown { token, tool: "save_strategy_file" };
    assert_eq!(text(&again), spent.rendered());
}

/// **MCP never saves over a file a LIVE strategy trades** (the owner's ruling of 2026-12-10): the daemon's ask for a
/// confirmation comes back as MCP's own refusal (`LiveFromMcp`), and the save MCP sent never carried `confirm_live`.
#[test]
fn a_save_over_a_live_traded_file_is_refused_from_mcp_and_never_confirmed() {
    use vike_backtesthub_client::strategy_save::RefusalBacktesthubStrategySave;
    let args = json!({ "strategy": FILE, "text": NEW });
    let (addr, _previewed) = folder(None);
    let mut s = over(&addr);
    let token = token_of(&tool(&mut s, "save_strategy_file", args.clone()));

    let features = [FEATURE_STRATEGY_FILES, FEATURE_BUILD_STRATEGY_FILE, FEATURE_STRATEGY_SDK];
    let (addr, seen, _) = spawn_fake_peer(features.map(str::to_string).to_vec(), |request| {
        Some(match request {
            Request::ReadStrategyFile { file } => {
                Response::Error(format!("strategy file {file:?}: cannot read it: not found"))
            }
            Request::ListStrategyFiles => Response::StrategyFiles(Vec::new()),
            // The daemon's refusal FRAME, its id what MCP decides on (`strategy_save::asks_live_confirm`).
            Request::SaveStrategyFile { file, .. } => Response::Refused(
                RefusalBacktesthubStrategySave::LiveUnconfirmed {
                    file: file.clone(),
                    mounts: "the daemon profile `p`'s mount bybit BTCUSDT.P 1m".into(),
                }
                .into(),
            ),
            _ => return None,
        })
    });
    s.backtest_addr = addr.to_string();
    let refused = tool(&mut s, "save_strategy_file", confirming(&args, &token));
    assert_eq!(refused["isError"], true, "{refused}");
    let mcp = RefusalBacktesthubStrategySave::LiveFromMcp { file: FILE.to_string() };
    assert_eq!(text(&refused), mcp.rendered());
    let sent =
        seen.recv_timeout(Duration::from_secs(30)).expect("the peer reports what it was sent");
    assert!(
        sent.iter().any(|r| matches!(r, Request::SaveStrategyFile { confirm_live: false, .. })),
        "MCP sends its save unconfirmed: {sent:?}"
    );
}

/// **A token confirms only its own save, and only over the folder its preview read**: another text is refused
/// before anything is dialled, and a file saved at that path since the preview is refused with nothing written.
#[test]
fn a_save_of_another_text_or_over_a_moved_folder_is_refused_and_writes_nothing() {
    let args = json!({ "strategy": FILE, "text": NEW });
    let (addr, _first) = folder(None);
    let mut s = over(&addr);
    let token = token_of(&tool(&mut s, "save_strategy_file", args.clone()));
    let other = json!({ "strategy": FILE, "text": OLD });
    let refused = tool(&mut s, "save_strategy_file", confirming(&other, &token));
    let mismatch = RefusalClientPreviewToken::Mismatch { tool: "save_strategy_file" };
    assert_eq!(text(&refused), mismatch.rendered());

    let (addr, _second) = folder(None);
    s.backtest_addr = addr;
    let token = token_of(&tool(&mut s, "save_strategy_file", args.clone()));
    let (addr, seen) = folder(Some(OLD));
    s.backtest_addr = addr;
    let refused = tool(&mut s, "save_strategy_file", confirming(&args, &token));
    assert_eq!(refused["isError"], true, "{refused}");
    let moved = RefusalClientStrategyFile::FolderMoved {
        file: FILE.to_string(),
        then: "no file".to_string(),
        now: format!("a file of {} bytes, sha256 {}", OLD.len(), sha256_hex(OLD.as_bytes())),
    };
    assert_eq!(text(&refused), moved.rendered());
    assert_eq!(verbs_sent(&seen), ["ReadStrategyFile"]);
}

/// **A build answers the builder's words verbatim, or the sha of the text it built**, with the SDK the call named.
#[test]
fn a_build_answers_the_builders_words_or_the_sha_of_its_text() {
    let args = json!({ "strategy": "trend/agent.rs", "text": "pub fn x() { x }\n", "sdk": 3 });
    let (addr, seen) = folder(None);
    let failed = tool(&mut over(&addr), "build_strategy_file", args.clone());
    assert_eq!(failed["isError"], true, "{failed}");
    assert_eq!(text(&failed), COMPILE_ERROR);
    assert_eq!(verbs_sent(&seen), ["BuildStrategyFile"]);

    let (addr, seen, _) = spawn_fake_peer(
        vec![FEATURE_BUILD_STRATEGY_FILE.into(), FEATURE_STRATEGY_SDK.into()],
        |r| match r {
            Request::BuildStrategyFile { text, sdk: Some(3), .. } => {
                let sha256 = sha256_hex(text.as_bytes());
                Some(Response::StrategyFileBuilt { sha256, migrated: None })
            }
            _ => None,
        },
    );
    let built = tool(&mut over(&addr.to_string()), "build_strategy_file", args);
    let sha256 = sha256_hex(b"pub fn x() { x }\n");
    assert_eq!(
        built["structuredContent"],
        json!({ "strategy": "trend/agent.rs", "sha256": sha256 })
    );
    assert_eq!(verbs_sent(&seen), ["BuildStrategyFile"]);
}

/// **`read-only` serves the read and neither the save nor the build**: a build is no write, but the daemon admits
/// one only for the role `control`, which is not the device a read-only session is meant for (`Row::needs_control`).
#[test]
fn a_read_only_session_reads_and_neither_saves_nor_builds() {
    let mut s = test_server_under("read-only");
    let read = tool(&mut s, "read_strategy_file", json!({ "strategy": FILE }));
    assert!(
        text(&read).starts_with("error [cli.backtest.addr.cannot_connect]"),
        "served, so it dials: {read}"
    );
    for name in ["save_strategy_file", "build_strategy_file"] {
        let refused = tool(&mut s, name, json!({ "strategy": FILE, "text": OLD }));
        let withheld =
            format!("tool `{name}` is not available: this server is running under the `read-only`");
        assert!(text(&refused).starts_with(&withheld), "{name}: {refused}");
    }
}

/// **What a call lacks is refused by id before anything is dialled** (the test server's daemon is a dead port, so
/// any answer but the refusal would be the dial's), a background build's start included.
#[test]
fn a_missing_file_or_text_and_a_bad_sdk_are_refused_before_the_dial() {
    let cases = [
        ("read_strategy_file", json!({}), "read_strategy_file", "strategy"),
        ("save_strategy_file", json!({ "strategy": FILE }), "save_strategy_file", "text"),
        (
            "build_strategy_file",
            json!({ "text": OLD, "background": true }),
            "build_strategy_file",
            "strategy",
        ),
    ];
    for (name, args, tool_name, argument) in cases {
        let refused = call(name, args);
        let expected =
            RefusalClientStrategyFile::NoArgument { tool: tool_name, argument }.rendered();
        assert_eq!(text(&refused["result"]), expected, "{name}");
    }
    let refused = call("build_strategy_file", json!({ "strategy": FILE, "text": OLD, "sdk": "3" }));
    let expected = RefusalClientStrategyFile::SdkNotANumber { got: "\"3\"".to_string() }.rendered();
    assert_eq!(text(&refused["result"]), expected);
    // A build is no job of the daemon: `background: true` is refused, never run in the foreground in silence.
    let refused =
        call("build_strategy_file", json!({ "strategy": FILE, "text": OLD, "background": true }));
    let expected = RefusalClientBackgroundRun::BuildInTheForegroundOnly.rendered();
    assert_eq!(text(&refused["result"]), expected);
}

/// **A moved text says what it reached in words** (backtesthub protocol 10 carries the note's id, the SDK its param):
/// `"reached"` is `SDK 7`, the words this tool always handed on.
#[test]
fn a_moved_text_says_what_it_reached_in_words() {
    // As the server sends it (`fixtures/datahub_wire/v7_backtest_plane_responses.jsonl`'s `StrategyFileMigrated`):
    // the id is `backtesthub.migrate.reached.sdk`'s.
    let id = vike_utility::fnv::fnv1a64(b"backtesthub.migrate.reached.sdk");
    let migrated: vike_backtesthub_client::proto::WireMigratedStrategyFile =
        serde_json::from_value(json!({
            "text": "//! sdk = 7\n",
            "reached": { "id": id, "params": [{ "uint": 7 }] },
            "diff": "",
        }))
        .expect("the server's answer reads");
    let answer = crate::strategy_files::migrated_answer(vike_errors::HubKey::LOCAL, &migrated);
    assert_eq!(answer["reached"], "SDK 7", "{answer}");
}

/// **The Rhai the Studio chat's Apply takes is named by THIS roster** (the strings audit's §6 D11): each tool
/// `Server::authored_rhai` reads is a tool of the table with its text argument in that tool's `inputSchema`, so a
/// rename here fails this test rather than silently stopping Apply in the Studio; a `.rs` file's text and any other
/// tool's argument is no Rhai.
#[test]
fn authored_rhai_reads_tools_of_this_table() {
    let spec = tools_spec();
    let tools = spec.as_array().expect("tools_spec is an array");
    for (tool, argument) in [("validate_strategy", "script"), ("save_strategy_file", "text")] {
        let row = tools.iter().find(|row| row["name"] == tool).expect("a tool of the roster");
        assert!(
            row["inputSchema"]["properties"][argument].is_object(),
            "{tool} takes `{argument}`"
        );
        let args = json!({ argument: "fn on_bar() {}" });
        assert_eq!(Server::authored_rhai(tool, &args), Some("fn on_bar() {}"), "{tool}");
        let rust = json!({ argument: "pub fn x() {}", "strategy": "trend/x.rs" });
        assert_eq!(Server::authored_rhai(tool, &rust), None, "a .rs text is no Rhai: {tool}");
    }
    assert_eq!(Server::authored_rhai("run_backtest", &json!({ "text": "fn on_bar() {}" })), None);
}

/// **What a chat that only proposes holds back is named from this table**: each run tool with its kind of run,
/// each file write a write tool of the roster, and a check or a read neither.
#[test]
fn the_calls_a_proposing_chat_holds_back_are_tools_of_this_table() {
    use crate::InProcessRun;
    let spec = tools_spec();
    let tools = spec.as_array().expect("tools_spec is an array");
    let served = |tool: &str| tools.iter().any(|row| row["name"] == tool);
    for (tool, kind) in [
        ("run_backtest", InProcessRun::Backtest),
        ("run_sweep", InProcessRun::Sweep),
        ("run_walk_forward", InProcessRun::WalkForward),
    ] {
        assert!(served(tool), "{tool} is a tool of the roster");
        assert_eq!(Server::run_tool(tool), Some(kind), "{tool}");
    }
    for tool in ["save_strategy_file", "save_home_file", "delete_home_file"] {
        assert!(served(tool) && crate::WRITE_TOOLS.contains(&tool), "{tool} is a write tool");
        assert!(Server::writes_a_file(tool), "{tool}");
        assert_eq!(Server::run_tool(tool), None, "{tool}");
    }
    for tool in ["validate_strategy", "read_strategy_file", "run_status", "list_series"] {
        assert!(served(tool), "{tool} is a tool of the roster");
        assert!(!Server::writes_a_file(tool), "{tool}");
        assert_eq!(Server::run_tool(tool), None, "{tool}");
        assert!(
            !Server::builds(tool, &json!({ "script": "fn on_bar() {}" })),
            "{tool} builds nothing"
        );
    }
    // A build is the Build tool, and a check of a `.rs` file; a Rhai check, named or not, is free.
    assert!(served("build_strategy_file"));
    assert!(Server::builds("build_strategy_file", &json!({ "strategy": "trend/x.rs" })));
    assert!(Server::builds(
        "validate_strategy",
        &json!({ "strategy": "trend/x.rs", "script": "" })
    ));
    assert!(!Server::builds("validate_strategy", &json!({ "strategy": "trend/x.rhai" })));
}
