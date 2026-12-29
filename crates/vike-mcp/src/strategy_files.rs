//! The tools over the backtest daemon's strategies/ folder (the owner's ruling of 2026-11-13: the backtesthub manages
//! the strategy files), the verbs the desktop's Studio sends (`crates/vike-studio/src/backend/backtesthub/strategy_files.rs`):
//! `read_strategy_file` (`Request::ReadStrategyFile`, a Read dial), `save_strategy_file` (`Request::SaveStrategyFile`, a
//! WRITE tool: the mandatory preview, then a Write dial) and `build_strategy_file` (`Request::BuildStrategyFile`, a
//! Write dial whose reply waits for a compile, so it runs off the loop's thread as a run does: cancellable, and in
//! the foreground only, since a build is no job of the daemon). A Build of a text whose pin the server no longer
//! builds answers the text moved in memory beside its sha256, and `migrate_strategy_file`
//! (`Request::MigrateStrategyFile`, decision 0296's amendment of 2026-12-10) moves one on request: both off the
//! loop's thread, both saving nothing (keeping the moved text is `save_strategy_file`).
//!
//! Each dials through `vike_backtesthub_client::BacktesthubClient::dial`, the one dial of both doors, under this box's
//! device key. The daemon's access list decides (decision 0288): a save and a build need the role `backtester`,
//! `trader` or `admin`, and a key-less daemon refuses both outright, in its own words. A save over a file a LIVE
//! strategy trades is refused whatever the role (`vike_backtesthub_client::strategy_save`'s table: MCP never
//! confirms one).
//!
//! ⚠ **A save's token is bound to what its preview READ** (`super::preview::SaveIntent`'s `before`): the confirm
//! reads the file again on its own connection and refuses, writing nothing, when it no longer holds what the preview
//! showed. So a token never replaces a file someone saved since, and a preview that could not read the folder mints a
//! token that fires on nothing. A save is not a node command: it is a named arm ABOVE `Server::call_tool`'s
//! `is_write_tool` guard, as `delete_series` is, so no venue gate reaches it (`super::venue_gate::VENUE_CHECK_NONE`).

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::{WireMigratedStrategyFile, WireStrategyFile};
use vike_client::refusals::{
    RefusalClientBackgroundRun, RefusalClientPreviewToken, RefusalClientStrategyFile,
};
use vike_errors::HubKey;
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::frame::HubDial;
use vike_hub_protocol::hash::sha256_hex;

use super::backtest_tools::{backtesthub_key, connect_cancellable};
use super::cancel::CancelToken;
use super::preview::{Before, PreviewIntent, SaveIntent};
use super::tool_args::{
    BuildStrategyFileArgs, MigrateStrategyFileArgs, ReadStrategyFileArgs, SaveStrategyFileArgs,
    WriteGate, parse_args,
};
use super::venue_gate::VENUE_CHECK_NONE;
use super::{HUB_READ_WAIT, PREVIEW_WINDOW, Server, ToolError};

/// A strategy-file tool's arguments read into `T` ([`parse_args`]): `strategy` (the file, the naming pass's one word
/// for it on every door, the wire's `file`) and `text` refused when they are no text, `sdk` and `to` when no SDK number,
/// `background` when it is no boolean.
fn file_args<T: DeserializeOwned>(tool: &'static str, args: &Value) -> Result<T, String> {
    parse_args(args, |key, got| match key {
        "sdk" => RefusalClientStrategyFile::SdkNotANumber { got: got.to_string() }.rendered(),
        "to" => RefusalClientStrategyFile::TargetNotANumber { got: got.to_string() }.rendered(),
        "background" => RefusalClientBackgroundRun::NotABoolean { got: got.to_string() }.rendered(),
        "strategy" => {
            RefusalClientStrategyFile::NoArgument { tool, argument: "strategy" }.rendered()
        }
        _ => RefusalClientStrategyFile::NoArgument { tool, argument: "text" }.rendered(),
    })
}

/// A required argument's value, refused by name when absent.
pub(super) fn required(
    tool: &'static str,
    argument: &'static str,
    value: Option<String>,
) -> Result<String, String> {
    value.ok_or_else(|| RefusalClientStrategyFile::NoArgument { tool, argument }.rendered())
}

/// `read_strategy_file`: one file's text, off a Read dial.
pub(super) fn tool_read_strategy_file(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
) -> Result<Value, String> {
    let tool = "read_strategy_file";
    let args: ReadStrategyFileArgs = file_args(tool, args)?;
    let strategy = required(tool, "strategy", args.strategy)?;
    let mut client = BacktesthubClient::dial(backtest_addr, keys, Scope::Read)
        .map_err(|refusal| refusal.shown())?;
    client.set_reply_timeout(Some(HUB_READ_WAIT));
    let text = client.read_strategy_file(&strategy).map_err(|e| e.to_string())?;
    Ok(json!(ReadStrategyFileAnswer { sha256: sha256_hex(text.as_bytes()), strategy, text }))
}

/// `read_strategy_file`'s answer, its `outputSchema` too.
#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct ReadStrategyFileAnswer {
    /// the file asked for, its path under the daemon's strategies/ folder
    strategy: String,
    /// the file's whole text
    text: String,
    /// the text's sha256 (lowercase hex), as save_strategy_file and build_strategy_file answer it for the same text
    sha256: String,
}

/// `build_strategy_file`'s arguments, refused before anything is dialled: the file, the text and the SDK, and a
/// `background: true` (a build is no job of the daemon: [`RefusalClientBackgroundRun::BuildInTheForegroundOnly`]).
pub(super) fn build_args(args: &Value) -> Result<(String, String, Option<u32>), String> {
    let tool = "build_strategy_file";
    let args: BuildStrategyFileArgs = file_args(tool, args)?;
    let file = required(tool, "strategy", args.strategy)?;
    let text = required(tool, "text", args.text)?;
    if args.background == Some(true) {
        return Err(RefusalClientBackgroundRun::BuildInTheForegroundOnly.rendered());
    }
    Ok((file, text, args.sdk))
}

/// `build_strategy_file`: the text built as the file, the daemon forwarding it to the strategy builder (decision
/// 0288's amendment of 2026-11-16), over the cancellable Write dial a run makes. `Err` is the builder's words, every
/// path in them already the one the user knows (`crates/vike-strategy-builder/src/diagnostics.rs`'s `UserPaths`).
pub(super) fn tool_build_strategy_file(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    token: &CancelToken,
) -> Result<Value, String> {
    let (file, text, sdk) = build_args(args)?;
    let mut client = connect_cancellable(backtest_addr, keys, None, token)?;
    let (sha256, migrated) = client.build_or_migrate_strategy_file(&file, &text, sdk)?;
    let Some(migrated) = migrated else { return Ok(json!({ "strategy": file, "sha256": sha256 })) };
    Ok(json!({
        "strategy": file,
        "sha256": sha256,
        "migrated": migrated_answer(backtesthub_key(backtest_addr), &migrated),
        "note": "MOVED IN MEMORY: the text pins an SDK this server no longer builds, so it was moved to its newest \
                 SDK and THAT text built (`sha256` is its; `migrated.text` is it, `migrated.diff` what changed). \
                 Nothing was saved: save_strategy_file `migrated.text` to keep it, or a run of the file is still \
                 refused.",
    }))
}

/// `migrate_strategy_file`'s arguments, refused before anything is dialled: the file, the text and the target SDK.
fn migrate_args(args: &Value) -> Result<(String, String, Option<u32>), String> {
    let tool = "migrate_strategy_file";
    let args: MigrateStrategyFileArgs = file_args(tool, args)?;
    Ok((required(tool, "strategy", args.strategy)?, required(tool, "text", args.text)?, args.to))
}

/// `migrate_strategy_file`: the text moved to a newer SDK IN MEMORY on the server (decision 0296's amendment of
/// 2026-12-10), each step built there, over the cancellable Write dial a Build makes. Nothing is saved: the answer
/// says how to keep it. `Err` is the server's refusal verbatim.
pub(super) fn tool_migrate_strategy_file(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    token: &CancelToken,
) -> Result<Value, String> {
    let (file, text, to) = migrate_args(args)?;
    let mut client = connect_cancellable(backtest_addr, keys, None, token)?;
    let migrated = client.migrate_strategy_file(&file, &text, to).map_err(|e| e.to_string())?;
    let mut answer = migrated_answer(backtesthub_key(backtest_addr), &migrated);
    answer["strategy"] = json!(file);
    answer["note"] = json!(
        "NOTHING WAS SAVED: `text` is the file moved in memory (`diff` what changed, `log` each step). \
         save_strategy_file it to keep it. With `stopped`, the walk ended early and `text` is the last step that \
         built."
    );
    Ok(answer)
}

/// A saved file's states as this tool always answered them: `build` in the scan's words (`not built`,
/// `built <sha8>`, …; empty for a `.rhai` file), which the wire carries as its typed state (backtesthub protocol 10).
fn file_state(state: &WireStrategyFile) -> Value {
    json!({
        "file": state.file,
        "build": state.build.as_ref().map(ToString::to_string).unwrap_or_default(),
        "broken": state.broken,
        "edited": state.edited,
    })
}

/// A moved text as both tools answer it: `text` and its `sha256`, `reached` in the screens' words (the wire carries
/// its note, backtesthub protocol 10, under the backtesthub's catalog `key`), `diff`, `log`, and `stopped` when the walk
/// ended early.
pub(super) fn migrated_answer(key: HubKey, migrated: &WireMigratedStrategyFile) -> Value {
    let reached = vike_backtesthub_client::document::worded(&migrated.reached, &|note| {
        Some(vike_errors_table::words_of(key, note))
    });
    let mut answer = json!({
        "text": migrated.text,
        "sha256": sha256_hex(migrated.text.as_bytes()),
        "reached": reached,
        "diff": migrated.diff,
        "log": migrated.log,
    });
    if let Some(stopped) = &migrated.stopped {
        answer["stopped"] = json!(stopped);
    }
    answer
}

/// What the daemon's folder holds at `file`: the text it reads there, or [`Before::Absent`] when it neither reads nor
/// lists one. ⚠ The read comes first because the daemon resolves `file` as a save does (`./a.rs` is `a.rs`), which a
/// string compare with the list's paths would not; the list then tells a missing file from one it lists and cannot
/// read (a link, not UTF-8), which is an error: no preview can say what a save would replace there.
fn before_of(client: &mut BacktesthubClient, file: &str) -> Result<Before, String> {
    match client.read_strategy_file(file) {
        Ok(text) => Ok(Before::Text { sha256: sha256_hex(text.as_bytes()), bytes: text.len() }),
        Err(why)
            if client
                .list_strategy_files()
                .map_err(|e| e.to_string())?
                .iter()
                .any(|listed| listed.file == file) =>
        {
            Err(why.to_string())
        }
        Err(_) => Ok(Before::Absent),
    }
}

/// What [`Before`] says in a refusal.
fn holds(before: Option<&Before>) -> String {
    match before {
        None => "nothing (the folder could not be read)".to_string(),
        Some(Before::Absent) => "no file".to_string(),
        Some(Before::Text { sha256, bytes }) => format!("a file of {bytes} bytes, sha256 {sha256}"),
    }
}

impl Server {
    /// `save_strategy_file`: WITHOUT a confirm and its token, the preview; with them, the save. The module doc says
    /// what binds the two.
    pub(super) fn tool_save_strategy_file(&mut self, args: &Value) -> Result<Value, ToolError> {
        let tool = "save_strategy_file";
        let parsed: SaveStrategyFileArgs = file_args(tool, args).map_err(ToolError::refused)?;
        let file = required(tool, "strategy", parsed.strategy).map_err(ToolError::refused)?;
        let text = required(tool, "text", parsed.text).map_err(ToolError::refused)?;
        let sha256 = sha256_hex(text.as_bytes());
        let gate = WriteGate::of(args);
        let reason = gate.reason();

        let Some(token) = gate.confirmed_token() else {
            // Read at the Write scope, so a device the daemon would not let save is refused HERE, in its words.
            let seen =
                self.dial_strategy_files().and_then(|mut client| before_of(&mut client, &file));
            let before = seen.as_ref().ok().cloned();
            let intent = SaveIntent { file: file.clone(), sha256: sha256.clone(), before };
            // A save touches no account, so it stamps no epoch (`tool_delete_series` argues the `None`).
            let issued = self.pending.issue(PreviewIntent::Save(intent), None);
            return Ok(save_preview(&file, text.len(), &sha256, &seen, reason.as_deref(), &issued));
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
        let saved = match previewed.intent {
            PreviewIntent::Save(saved) if saved.file == file && saved.sha256 == sha256 => saved,
            _ => {
                return Err(ToolError::refused(
                    RefusalClientPreviewToken::Mismatch { tool }.rendered(),
                ));
            }
        };
        // The folder once more, on the connection that saves: it must still hold what the preview showed.
        let mut client = self.dial_strategy_files()?;
        let now = before_of(&mut client, &file)?;
        if saved.before.as_ref() != Some(&now) {
            let then = holds(saved.before.as_ref());
            let refusal =
                RefusalClientStrategyFile::FolderMoved { file, then, now: holds(Some(&now)) };
            return Err(ToolError::refused(refusal.rendered()));
        }
        // MCP never confirms a save over a file a LIVE strategy trades (the owner's ruling of 2026-12-10): the
        // daemon's ask for a confirmation is answered with MCP's own refusal, nothing written.
        let (sha256, state) = client.save_strategy_file(&file, &text).map_err(|why| {
            if vike_backtesthub_client::strategy_save::asks_live_confirm(&why) {
                vike_backtesthub_client::strategy_save::RefusalBacktesthubStrategySave::LiveFromMcp {
                    file: file.clone(),
                }
                .rendered()
            } else {
                why.to_string()
            }
        })?;
        Ok(json!({
            "will_execute": true,
            "strategy": file,
            "sha256": sha256,
            "bytes": text.len(),
            "overwrote": now != Before::Absent,
            "state": file_state(&state),
            "reason": reason,
            "note": "SAVED: the daemon wrote the whole text at once (a reader sees the old text or the new, never a \
                     part). `state` is the file as the daemon lists it now: a .rs file is `not built` until \
                     build_strategy_file builds this text. A file a LIVE strategy trades is never saved from MCP \
                     (save it under another name); a running mount keeps the code it opened until it restarts.",
        }))
    }

    /// The one connection both halves of a save open: at the Write scope, under this box's device key.
    fn dial_strategy_files(&self) -> Result<BacktesthubClient, String> {
        let keys = self.datahub_keys.as_ref();
        let mut client = BacktesthubClient::dial(&self.backtest_dial(), keys, Scope::Write)
            .map_err(|refusal| refusal.shown())?;
        client.set_reply_timeout(Some(HUB_READ_WAIT));
        Ok(client)
    }
}

/// The MANDATORY preview `save_strategy_file` answers for any call that is not a valid confirm: the file, the new
/// text's size and sha256, and whether the save creates the file or replaces it (with the old text's sha256 and
/// size). `seen` is what the folder holds there, or why it could not be read: then `overwrite` is null, never a
/// guess, and the token fires on nothing.
fn save_preview(
    file: &str,
    bytes: usize,
    sha256: &str,
    seen: &Result<Before, String>,
    reason: Option<&str>,
    preview_token: &str,
) -> Value {
    let window = PREVIEW_WINDOW.as_secs();
    let confirm = format!(
        "To save, call again with BOTH \"confirm\": true AND this exact \"preview_token\": it fires once, expires \
         after {window}s, and is bound to THIS file and THIS text. The confirm reads the folder again and saves \
         nothing if it no longer holds what this preview read."
    );
    let (overwrite, old_sha256, old_bytes, folder_error, note) = match seen {
        Ok(Before::Absent) => (
            json!(false),
            Value::Null,
            Value::Null,
            Value::Null,
            format!("PREVIEW ONLY — nothing was saved. No file is at `strategy`: the save CREATES it. {confirm}"),
        ),
        Ok(Before::Text { sha256: old, bytes: old_size }) => (
            json!(true),
            json!(old),
            json!(old_size),
            Value::Null,
            format!(
                "PREVIEW ONLY — nothing was saved. A file is at `strategy`: the save REPLACES its whole text \
                 (`old_sha256`, `old_bytes`; read_strategy_file shows it). {confirm}"
            ),
        ),
        Err(why) => (
            Value::Null,
            Value::Null,
            Value::Null,
            json!(why),
            "PREVIEW ONLY — nothing was saved. ⚠ THE FOLDER WAS NOT READ (`folder_error` says why), so this \
             preview cannot say whether the save creates `strategy` or replaces it, and its preview_token \
             confirms nothing. Fix the cause, then preview again."
                .to_string(),
        ),
    };
    json!({
        "will_execute": false,
        "tool": "save_strategy_file",
        "strategy": file,
        "bytes": bytes,
        "sha256": sha256,
        "overwrite": overwrite,
        "old_sha256": old_sha256,
        "old_bytes": old_bytes,
        "folder_error": folder_error,
        // ⚠ Honestly false, always, as `delete_series`' is: no vike-tradehub is asked anything here.
        "verified_by_node": false,
        "venue_check": VENUE_CHECK_NONE,
        "preview_token": preview_token,
        "reason": reason,
        "note": note,
    })
}
