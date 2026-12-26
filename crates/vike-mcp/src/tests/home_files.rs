//! The home-file tools against a SCRIPTED backtesthub (`vike_backtesthub_client::test_support::spawn_fake_peer`): a
//! list and a read, a save's preview of a new file and of an overwrite, a confirmed save and its spent token, a
//! delete, a home that moved under a token, a file too big to read, and the refusals made before anything is dialled.

use std::sync::mpsc::Receiver;
use std::time::Duration;

use vike_backtesthub_client::home_files::{HomeFileAnswer, HomeFileRequest, WireHomeEntry};
use vike_backtesthub_client::proto::{FEATURE_HOME_FILES, Request, Response};
use vike_backtesthub_client::refusals::RefusalBacktesthub;
use vike_backtesthub_client::test_support::spawn_fake_peer;
use vike_client::refusals::{RefusalClientPreviewToken, RefusalClientStrategyFile};
use vike_hub_protocol::hash::sha256_hex;

use super::*;

const PATH: &str = "research/notes.md";
const OLD: &str = "an old note\n";
const NEW: &str = "a new note\n";

/// A scripted backtesthub whose home holds `held` at [`PATH`] (`None`: nothing there): it reads and lists it, saves
/// any text and answers its sha, and deletes. One connection; what it was sent arrives once the client hangs up.
fn home(held: Option<&'static str>) -> (String, Receiver<Vec<Request>>) {
    home_answering(move |operation| match operation {
        HomeFileRequest::List { folder } => Response::HomeFile(HomeFileAnswer::Listed {
            folder: folder.clone(),
            entries: held
                .map(|text| WireHomeEntry {
                    name: "notes.md".into(),
                    bytes: Some(text.len() as u64),
                })
                .into_iter()
                .collect(),
            truncated: false,
        }),
        HomeFileRequest::Read { path } => match held {
            Some(text) => {
                Response::HomeFile(HomeFileAnswer::Text { path: path.clone(), text: text.into() })
            }
            None => Response::Error(format!("home file {path:?}: cannot read it: not found")),
        },
        HomeFileRequest::Save { path, text, .. } => Response::HomeFile(HomeFileAnswer::Saved {
            path: path.clone(),
            sha256: sha256_hex(text.as_bytes()),
        }),
        HomeFileRequest::Delete { path, .. } => {
            Response::HomeFile(HomeFileAnswer::Deleted { path: path.clone() })
        }
    })
}

/// A scripted backtesthub answering each home-file operation with `answer`.
fn home_answering(
    answer: impl Fn(&HomeFileRequest) -> Response + Send + 'static,
) -> (String, Receiver<Vec<Request>>) {
    let (addr, seen, _) =
        spawn_fake_peer(vec![FEATURE_HOME_FILES.to_string()], move |request| match request {
            Request::HomeFile(operation) => Some(answer(operation)),
            _ => None,
        });
    (addr.to_string(), seen)
}

/// The home-file operations a scripted backtesthub was sent, in order.
fn sent(seen: &Receiver<Vec<Request>>) -> Vec<HomeFileRequest> {
    let sent =
        seen.recv_timeout(Duration::from_secs(30)).expect("the peer reports what it was sent");
    sent.into_iter()
        .filter_map(|r| match r {
            Request::HomeFile(operation) => Some(operation),
            _ => None,
        })
        .collect()
}

fn read_of(path: &str) -> HomeFileRequest {
    HomeFileRequest::Read { path: path.to_string() }
}

fn list_of(folder: &str) -> HomeFileRequest {
    HomeFileRequest::List { folder: folder.to_string() }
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
fn a_list_and_a_read_answer_the_daemons_entries_and_text() {
    let (addr, seen) = home(Some(OLD));
    let listed = tool(&mut over(&addr), "list_home_files", json!({ "folder": "research" }));
    assert_eq!(listed["isError"], false, "{listed}");
    assert_eq!(
        listed["structuredContent"],
        json!({ "folder": "research", "entries": [{ "name": "notes.md", "bytes": OLD.len() }] })
    );
    assert_eq!(sent(&seen), [list_of("research")]);

    let (addr, seen) = home(Some(OLD));
    let read = tool(&mut over(&addr), "read_home_file", json!({ "path": PATH }));
    let sha256 = sha256_hex(OLD.as_bytes());
    assert_eq!(read["structuredContent"], json!({ "path": PATH, "text": OLD, "sha256": sha256 }));
    assert_eq!(sent(&seen), [read_of(PATH)]);
}

/// **A file over the limit is refused in the daemon's typed words**, never cut short.
#[test]
fn a_file_too_big_to_read_is_refused_by_its_id() {
    let too_big = RefusalBacktesthub::HomeFileTooBig {
        path: PATH.into(),
        bytes: (1 << 20) + 1,
        max: 1 << 20,
    };
    let words = too_big.rendered();
    let (addr, _seen) = home_answering(move |_| Response::Error(words.clone()));
    let refused = tool(&mut over(&addr), "read_home_file", json!({ "path": PATH }));
    assert_eq!(refused["isError"], true, "{refused}");
    assert_eq!(text(&refused), too_big.rendered());
    assert!(text(&refused).contains("backtest.home.too_big"), "{refused}");
}

/// **A save's preview says what the home holds at the path, and saves nothing**: nothing there (read, then the list
/// to tell a missing file from an unreadable one), or the old text's size and sha256, beside the new text's.
#[test]
fn a_save_previews_what_the_path_holds_and_sends_no_save() {
    let args = json!({ "path": PATH, "text": NEW });
    let (addr, seen) = home(None);
    let preview = tool(&mut over(&addr), "save_home_file", args.clone());
    let sc = &preview["structuredContent"];
    assert_eq!((&sc["will_execute"], &sc["holds"]), (&json!(false), &json!("nothing")), "{sc}");
    assert_eq!(
        (&sc["bytes"], &sc["sha256"]),
        (&json!(NEW.len()), &json!(sha256_hex(NEW.as_bytes())))
    );
    assert!(sc["preview_token"].is_string(), "{sc}");
    assert_eq!(sent(&seen), [read_of(PATH), list_of("research")]);

    let (addr, seen) = home(Some(OLD));
    let preview = tool(&mut over(&addr), "save_home_file", args);
    let old = format!("a file of {} bytes, sha256 {}", OLD.len(), sha256_hex(OLD.as_bytes()));
    assert_eq!(preview["structuredContent"]["holds"], json!(old));
    assert_eq!(sent(&seen), [read_of(PATH)]);
}

/// **A confirm saves what its preview showed, once, and never confirms a live file**: the confirm reads the home
/// again on the connection that saves, the save carries the previewed path and text with `confirm_live` false, and
/// the spent token is refused after.
#[test]
fn a_confirmed_save_writes_what_its_preview_showed_and_its_token_fires_once() {
    let args = json!({ "path": PATH, "text": NEW });
    let (addr, _previewed) = home(None);
    let mut s = over(&addr);
    let token = token_of(&tool(&mut s, "save_home_file", args.clone()));

    let (addr, seen) = home(None);
    s.backtest_addr = addr;
    let saved = tool(&mut s, "save_home_file", confirming(&args, &token));
    let sc = &saved["structuredContent"];
    assert_eq!((&sc["will_execute"], &sc["path"]), (&json!(true), &json!(PATH)), "{saved}");
    assert_eq!(
        (&sc["sha256"], &sc["overwrote"]),
        (&json!(sha256_hex(NEW.as_bytes())), &json!(false))
    );
    let save = HomeFileRequest::Save { path: PATH.into(), text: NEW.into(), confirm_live: false };
    assert_eq!(sent(&seen), [read_of(PATH), list_of("research"), save]);

    let again = tool(&mut s, "save_home_file", confirming(&args, &token));
    assert_eq!(again["isError"], true, "{again}");
    let spent = RefusalClientPreviewToken::Unknown { token, tool: "save_home_file" };
    assert_eq!(text(&again), spent.rendered());
}

/// **A token confirms only its own save, and only over what its preview read**: another text is refused before
/// anything is dialled, a file saved at that path since the preview is refused with nothing written, and a preview
/// that could not read the home confirms nothing.
#[test]
fn a_save_of_another_text_or_over_a_moved_home_is_refused_and_writes_nothing() {
    let args = json!({ "path": PATH, "text": NEW });
    let (addr, _first) = home(None);
    let mut s = over(&addr);
    let token = token_of(&tool(&mut s, "save_home_file", args.clone()));
    let other = json!({ "path": PATH, "text": OLD });
    let refused = tool(&mut s, "save_home_file", confirming(&other, &token));
    assert_eq!(
        text(&refused),
        RefusalClientPreviewToken::Mismatch { tool: "save_home_file" }.rendered()
    );

    let (addr, _second) = home(None);
    s.backtest_addr = addr;
    let token = token_of(&tool(&mut s, "save_home_file", args.clone()));
    let (addr, seen) = home(Some(OLD));
    s.backtest_addr = addr;
    let refused = tool(&mut s, "save_home_file", confirming(&args, &token));
    assert_eq!(refused["isError"], true, "{refused}");
    let moved = RefusalClientStrategyFile::HomeMoved {
        path: PATH.to_string(),
        then: "nothing".to_string(),
        now: format!("a file of {} bytes, sha256 {}", OLD.len(), sha256_hex(OLD.as_bytes())),
    };
    assert_eq!(text(&refused), moved.rendered());
    assert_eq!(sent(&seen), [read_of(PATH)]);

    // The test server's daemon is a dead port: the preview says why it read nothing, and its token fires on nothing.
    let mut s = test_server();
    let preview = tool(&mut s, "save_home_file", args.clone());
    let sc = &preview["structuredContent"];
    assert_eq!((&sc["will_execute"], &sc["holds"]), (&json!(false), &Value::Null), "{sc}");
    assert!(sc["home_error"].is_string(), "{sc}");
    let token = token_of(&preview);
    let (addr, seen) = home(None);
    s.backtest_addr = addr;
    let refused = tool(&mut s, "save_home_file", confirming(&args, &token));
    let unread = RefusalClientStrategyFile::HomeMoved {
        path: PATH.to_string(),
        then: "nothing (the home could not be read there)".to_string(),
        now: "nothing".to_string(),
    };
    assert_eq!(text(&refused), unread.rendered());
    assert_eq!(sent(&seen), [read_of(PATH), list_of("research")]);
}

/// **A delete previews what it would remove and removes it on its confirm**, never confirmed for a live file.
#[test]
fn a_confirmed_delete_removes_what_its_preview_showed() {
    let args = json!({ "path": PATH });
    let (addr, _previewed) = home(Some(OLD));
    let mut s = over(&addr);
    let preview = tool(&mut s, "delete_home_file", args.clone());
    let old = format!("a file of {} bytes, sha256 {}", OLD.len(), sha256_hex(OLD.as_bytes()));
    assert_eq!(preview["structuredContent"]["holds"], json!(old), "{preview}");
    let token = token_of(&preview);

    let (addr, seen) = home(Some(OLD));
    s.backtest_addr = addr;
    let deleted = tool(&mut s, "delete_home_file", confirming(&args, &token));
    let sc = &deleted["structuredContent"];
    assert_eq!((&sc["will_execute"], &sc["deleted"]), (&json!(true), &json!(old)), "{deleted}");
    let delete = HomeFileRequest::Delete { path: PATH.into(), confirm_live: false };
    assert_eq!(sent(&seen), [read_of(PATH), delete]);
}

/// **What a call lacks is refused by id before anything is dialled** (the test server's daemon is a dead port, so
/// any answer but the refusal would be the dial's).
#[test]
fn a_missing_folder_path_or_text_is_refused_before_the_dial() {
    let cases = [
        ("list_home_files", json!({}), "folder"),
        ("read_home_file", json!({}), "path"),
        ("save_home_file", json!({ "path": PATH }), "text"),
        ("delete_home_file", json!({}), "path"),
    ];
    for (tool, args, argument) in cases {
        let refused = call(tool, args);
        let expected = RefusalClientStrategyFile::NoArgument { tool, argument }.rendered();
        assert_eq!(text(&refused["result"]), expected, "{tool}");
    }
}

/// **`read-only` serves none of the four**: the service is a Write-scope verb, its reads included.
#[test]
fn a_read_only_session_withholds_every_home_file_tool() {
    let mut s = test_server_under("read-only");
    for name in ["list_home_files", "read_home_file", "save_home_file", "delete_home_file"] {
        let refused =
            tool(&mut s, name, json!({ "folder": "research", "path": PATH, "text": NEW }));
        let withheld =
            format!("tool `{name}` is not available: this server is running under the `read-only`");
        assert!(text(&refused).starts_with(&withheld), "{name}: {refused}");
    }
}
