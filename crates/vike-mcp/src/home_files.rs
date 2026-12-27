//! The tools over the ONE file service of the user's home on the backtest daemon (`Request::HomeFile`, the
//! research-cloud plan's row 11.5): `list_home_files` and `read_home_file`, and the WRITE tools `save_home_file` and
//! `delete_home_file` (the mandatory preview, then the act). Every one dials at the Write scope, because the service
//! is a Write-scope verb (a home holds code a later run executes, and saved runs only a client that may run reads
//! back), so the daemon's access list admits the role `backtester`, `trader` or `admin`, and a key-less daemon
//! refuses every write in its own words.
//!
//! The guards are the daemon's (`vike_backtesthub`'s `home_files` module doc): the user's own home only, no link,
//! the disk floor and the home's budget, one 1 MiB limit for a read and a save (`backtest.home.too_big`), the strategy
//! library read-only, runs and marks never written. Their refusals come back verbatim, ids included. A save or delete
//! of a file a LIVE strategy trades is refused from here whatever the role, as `save_strategy_file`'s
//! (`vike_backtesthub_client::strategy_save`: MCP never confirms one).
//!
//! ⚠ **A token is bound to the path, the text (a save) and what the preview READ there** ([`HomeIntent`]'s `held`),
//! as `save_strategy_file`'s: the confirm reads again on its own connection and acts on nothing when the home no
//! longer holds it. Both writes are named arms ABOVE `Server::call_tool`'s `is_write_tool` guard and no node command
//! (`super::is_node_write`), so no venue gate reaches them (`super::venue_gate::VENUE_CHECK_NONE`).

use serde_json::{Value, json};
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::home_files::{HomeFileAnswer, HomeFileRequest, too_big_bytes};
use vike_backtesthub_client::strategy_save::{RefusalBacktesthubStrategySave, asks_live_confirm};
use vike_client::refusals::{RefusalClientPreviewToken, RefusalClientStrategyFile};
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::frame::HubDial;
use vike_hub_protocol::hash::sha256_hex;
use vike_paths::state_path::RUNS_SUBDIR;

use super::preview::{Held, HomeIntent, PreviewIntent};
use super::strategy_files::required;
use super::tool_args::{HomeFileArgs, ListHomeFilesArgs, SaveHomeFileArgs, WriteGate, parse_args};
use super::venue_gate::VENUE_CHECK_NONE;
use super::{HUB_READ_WAIT, PREVIEW_WINDOW, Server, ToolError};

/// A home-file tool's arguments read into `T`: each one a string, refused by name when it is none.
fn home_args<T: serde::de::DeserializeOwned>(
    tool: &'static str,
    args: &Value,
) -> Result<T, String> {
    parse_args(args, |key, _| {
        let argument = match key {
            "folder" => "folder",
            "text" => "text",
            _ => "path",
        };
        RefusalClientStrategyFile::NoArgument { tool, argument }.rendered()
    })
}

/// The one connection every home-file tool opens: at the Write scope, under this box's device key.
fn dial(backtest_addr: &HubDial, keys: Option<&HubKeys>) -> Result<BacktesthubClient, String> {
    let mut client = BacktesthubClient::dial(backtest_addr, keys, Scope::Write)
        .map_err(|refusal| refusal.shown())?;
    client.set_reply_timeout(Some(HUB_READ_WAIT));
    Ok(client)
}

/// `list_home_files`: one folder's entries, `bytes` a file's size (none for a folder).
pub(super) fn tool_list_home_files(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
) -> Result<Value, String> {
    let tool = "list_home_files";
    let args: ListHomeFilesArgs = home_args(tool, args)?;
    let folder = required(tool, "folder", args.folder)?;
    match dial(backtest_addr, keys)?
        .home_file(HomeFileRequest::List { folder })
        .map_err(|why| why.to_string())?
    {
        HomeFileAnswer::Listed { folder, entries, truncated } => {
            let mut answer = json!({ "folder": folder, "entries": entries });
            if truncated {
                answer["truncated"] = json!(true);
                answer["note"] = json!(
                    "TRUNCATED: the folder holds more entries than one answer lists; list a folder inside it."
                );
            }
            Ok(answer)
        }
        other => Err(desync(&other)),
    }
}

/// `read_home_file`: one file's whole text and its sha256.
pub(super) fn tool_read_home_file(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
) -> Result<Value, String> {
    let tool = "read_home_file";
    let args: HomeFileArgs = home_args(tool, args)?;
    let path = required(tool, "path", args.path)?;
    match dial(backtest_addr, keys)?
        .home_file(HomeFileRequest::Read { path })
        .map_err(|why| why.to_string())?
    {
        HomeFileAnswer::Text { path, text } => {
            Ok(json!({ "sha256": sha256_hex(text.as_bytes()), "path": path, "text": text }))
        }
        other => Err(desync(&other)),
    }
}

/// An answer of another operation than the one asked: the peer's bug, never the user's input.
fn desync(answer: &HomeFileAnswer) -> String {
    // not-a-refusal: a reply to another operation is the peer's bug, nobody's input
    format!("protocol desync: the backtest daemon answered another home-file operation: {answer:?}")
}

/// What the home holds at `path`, looked up AT the path, never on its folder's listing: that stops at `HOME_LIST_MAX`
/// entries, so a file past it would preview as [`Held::Nothing`] and its confirm still remove it. ⚠ The read comes
/// first (the daemon resolves the path as a write does): its text, or the size its typed `backtest.home.too_big`
/// refusal names (`too_big_bytes`). Otherwise the path lists ITSELF: no entry is nothing there (the daemon lists a
/// missing folder as an empty one), an entry a folder, and a refused listing an error (a file the read refused for
/// another reason, a link), as is a refused read of a path with no folder: no preview can say what a write would
/// touch. A saved run (`runs/<id>`) lists itself as a folder (the daemon's `finished_run_dir`, found by its id however
/// many runs the home holds); a run it does not hold is an error.
fn held_at(client: &mut BacktesthubClient, path: &str) -> Result<Held, String> {
    let why = match client.home_file(HomeFileRequest::Read { path: path.to_string() }) {
        Ok(HomeFileAnswer::Text { text, .. }) => {
            return Ok(Held::Text { sha256: sha256_hex(text.as_bytes()), bytes: text.len() });
        }
        Ok(other) => return Err(desync(&other)),
        Err(why) => why,
    };
    if let Some(bytes) = too_big_bytes(&why) {
        return Ok(Held::Unread { bytes: Some(bytes) });
    }
    let Some((folder, _)) = path.rsplit_once('/') else { return Err(why.to_string()) };
    let run = folder == RUNS_SUBDIR;
    match client.home_file(HomeFileRequest::List { folder: path.to_string() }) {
        Ok(HomeFileAnswer::Listed { entries, .. }) if entries.is_empty() && !run => {
            Ok(Held::Nothing)
        }
        Ok(HomeFileAnswer::Listed { .. }) => Ok(Held::Unread { bytes: None }),
        Ok(other) => Err(desync(&other)),
        Err(listed) => Err(if run { listed.to_string() } else { why.to_string() }),
    }
}

/// What [`Held`] says in an answer and a refusal.
fn holds(held: Option<&Held>) -> String {
    match held {
        None => "nothing (the home could not be read there)".to_string(),
        Some(Held::Nothing) => "nothing".to_string(),
        Some(Held::Text { sha256, bytes }) => format!("a file of {bytes} bytes, sha256 {sha256}"),
        Some(Held::Unread { bytes: None }) => "a folder".to_string(),
        Some(Held::Unread { bytes: Some(bytes) }) => {
            format!("a file of {bytes} bytes, too big to read")
        }
    }
}

/// A write the daemon refused: its words verbatim, but a file a LIVE strategy trades (the refusal's id) is refused in
/// MCP's own words (it never confirms one), nothing written.
fn refused_write(path: &str, why: HubCallError) -> String {
    if asks_live_confirm(&why) {
        RefusalBacktesthubStrategySave::LiveFromMcp { file: path.to_string() }.rendered()
    } else {
        why.to_string()
    }
}

impl Server {
    /// `save_home_file`: WITHOUT a confirm and its token, the preview; with them, the save.
    pub(super) fn tool_save_home_file(&mut self, args: &Value) -> Result<Value, ToolError> {
        let tool = "save_home_file";
        let parsed: SaveHomeFileArgs = home_args(tool, args).map_err(ToolError::refused)?;
        let path = required(tool, "path", parsed.path).map_err(ToolError::refused)?;
        let text = required(tool, "text", parsed.text).map_err(ToolError::refused)?;
        let sha256 = sha256_hex(text.as_bytes());
        let intent = HomeIntent { path: path.clone(), sha256: Some(sha256.clone()), held: None };
        let (held, mut client) = match self.home_gate(tool, args, intent)? {
            Gate::Previewed(issued, seen) => {
                let what = json!({ "bytes": text.len(), "sha256": sha256 });
                return Ok(home_preview(
                    tool,
                    &path,
                    what,
                    &seen,
                    WriteGate::of(args).reason(),
                    &issued,
                ));
            }
            Gate::Confirmed(held, client) => (held, client),
        };
        let saved = client
            .home_file(HomeFileRequest::Save { path: path.clone(), text, confirm_live: false })
            .map_err(|why| refused_write(&path, why))?;
        let HomeFileAnswer::Saved { sha256, .. } = saved else { return Err(desync(&saved).into()) };
        Ok(json!({
            "will_execute": true,
            "path": path,
            "sha256": sha256,
            "overwrote": held != Held::Nothing,
            "reason": WriteGate::of(args).reason(),
            "note": "SAVED: the daemon wrote the whole text at once (a reader sees the old text or the new, never a \
                     part). A .rs strategy file is not built until build_strategy_file builds it; a running mount \
                     keeps the code it opened until it restarts.",
        }))
    }

    /// `delete_home_file`: WITHOUT a confirm and its token, the preview; with them, the delete.
    pub(super) fn tool_delete_home_file(&mut self, args: &Value) -> Result<Value, ToolError> {
        let tool = "delete_home_file";
        let parsed: HomeFileArgs = home_args(tool, args).map_err(ToolError::refused)?;
        let path = required(tool, "path", parsed.path).map_err(ToolError::refused)?;
        let intent = HomeIntent { path: path.clone(), sha256: None, held: None };
        match self.home_gate(tool, args, intent)? {
            Gate::Previewed(issued, seen) => Ok(home_preview(
                tool,
                &path,
                json!({}),
                &seen,
                WriteGate::of(args).reason(),
                &issued,
            )),
            Gate::Confirmed(held, mut client) => {
                let deleted = client
                    .home_file(HomeFileRequest::Delete { path: path.clone(), confirm_live: false })
                    .map_err(|why| refused_write(&path, why))?;
                let HomeFileAnswer::Deleted { .. } = deleted else {
                    return Err(desync(&deleted).into());
                };
                Ok(json!({
                    "will_execute": true,
                    "path": path,
                    "deleted": holds(Some(&held)),
                    "reason": WriteGate::of(args).reason(),
                    "note": "DELETED: the daemon removed it. Nothing keeps a copy.",
                }))
            }
        }
    }

    /// The gate both writes share: with no confirmed token, read what the home holds and issue a token bound to it
    /// ([`Gate::Previewed`]); with one, check it is this server's, unexpired and for this very intent, then read the
    /// home again on the connection that acts and refuse when it no longer holds what the preview read
    /// ([`Gate::Confirmed`]).
    fn home_gate(
        &mut self,
        tool: &'static str,
        args: &Value,
        mut intent: HomeIntent,
    ) -> Result<Gate, ToolError> {
        let gate = WriteGate::of(args);
        let Some(token) = gate.confirmed_token() else {
            let seen = dial(&self.backtest_dial(), self.datahub_keys.as_ref())
                .and_then(|mut client| held_at(&mut client, &intent.path));
            intent.held = seen.as_ref().ok().cloned();
            // A home write touches no account, so it stamps no epoch (`tool_delete_series` argues the `None`).
            let issued = self.pending.issue(PreviewIntent::Home(intent), None);
            return Ok(Gate::Previewed(issued, seen));
        };
        let Some(previewed) = self.pending.take(token) else {
            let refusal = RefusalClientPreviewToken::Unknown { token: token.to_string(), tool };
            return Err(ToolError::refused(refusal.rendered()));
        };
        if previewed.issued.elapsed() > PREVIEW_WINDOW {
            let window_s = PREVIEW_WINDOW.as_secs();
            let refusal =
                RefusalClientPreviewToken::Expired { token: token.to_string(), window_s, tool };
            return Err(ToolError::refused(refusal.rendered()));
        }
        let held = match previewed.intent {
            PreviewIntent::Home(then)
                if then.path == intent.path && then.sha256 == intent.sha256 =>
            {
                then.held
            }
            _ => {
                return Err(ToolError::refused(
                    RefusalClientPreviewToken::Mismatch { tool }.rendered(),
                ));
            }
        };
        let mut client = dial(&self.backtest_dial(), self.datahub_keys.as_ref())?;
        let now = held_at(&mut client, &intent.path)?;
        if held.as_ref() != Some(&now) {
            let refusal = RefusalClientStrategyFile::HomeMoved {
                path: intent.path,
                then: holds(held.as_ref()),
                now: holds(Some(&now)),
            };
            return Err(ToolError::refused(refusal.rendered()));
        }
        Ok(Gate::Confirmed(now, client))
    }
}

/// What [`Server::home_gate`] decided.
enum Gate {
    /// A preview: the token issued and what the home held, or why it could not be read.
    Previewed(String, Result<Held, String>),
    /// A confirm whose home still holds what its preview read, and the connection that acts.
    Confirmed(Held, BacktesthubClient),
}

/// The MANDATORY preview both writes answer for any call that is not a valid confirm: the path, what the home holds
/// there (`holds`), the new text's `bytes` and `sha256` for a save. `seen` is what the home holds, or why it could not
/// be read: then `holds` is null, never a guess, and the token fires on nothing.
fn home_preview(
    tool: &str,
    path: &str,
    what: Value,
    seen: &Result<Held, String>,
    reason: Option<String>,
    preview_token: &str,
) -> Value {
    let window = PREVIEW_WINDOW.as_secs();
    let act = if tool == "save_home_file" { "save" } else { "delete" };
    let (held, home_error, note) = match seen {
        Ok(held) => (
            json!(holds(Some(held))),
            Value::Null,
            format!(
                "PREVIEW ONLY: nothing was done. `holds` is what your home holds at `path` now. To {act}, call again \
                 with BOTH \"confirm\": true AND this exact \"preview_token\": it fires once, expires after \
                 {window}s, and is bound to THIS path{}. The confirm reads the home again and does nothing if it no \
                 longer holds what this preview read.",
                if act == "save" { " and THIS text" } else { "" }
            ),
        ),
        Err(why) => (
            Value::Null,
            json!(why),
            "PREVIEW ONLY: nothing was done. ⚠ THE HOME WAS NOT READ (`home_error` says why), so this preview cannot \
             say what is at `path`, and its preview_token confirms nothing. Fix the cause, then preview again."
                .to_string(),
        ),
    };
    let mut answer = json!({
        "will_execute": false,
        "tool": tool,
        "path": path,
        "holds": held,
        "home_error": home_error,
        // ⚠ Honestly false, always, as `delete_series`' is: no vike-tradehub is asked anything here.
        "verified_by_node": false,
        "venue_check": VENUE_CHECK_NONE,
        "preview_token": preview_token,
        "reason": reason,
        "note": note,
    });
    if let (Some(answer), Value::Object(what)) = (answer.as_object_mut(), what) {
        answer.extend(what);
    }
    answer
}
