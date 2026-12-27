//! The strategy files the backtest server serves (the owner's ruling of 2026-11-13: the backtesthub
//! manages them): the Strategy pane's list, Open and Save, and a Build and a Migrate of the editor buffer,
//! each a dial on a worker thread. The list and Open are Read dials ([`connect_observe`]); Save, Build and
//! Migrate hand code to the server, so they sign with this PC's device key at the Write scope ([`connect`]).

use std::sync::mpsc::Receiver;

use vike_backtesthub_client::proto::{WireMigratedStrategyFile, WireStrategyFile};
use vike_backtesthub_client::refusals::CheckRefused;
use vike_hub_protocol::auth::HubKeys;
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::frame::HubDial;
use vike_studio_core::spawn_outcome;

use super::{build, connect, connect_observe};

/// The backtest server's `strategies/` folder with each file's states, on a worker — the Strategy
/// pane's list. An OBSERVE dial ([`connect_observe`]): the verb is `VerbScope::Read`.
pub(crate) fn spawn_backtesthub_strategy_files(
    address: HubDial,
    keys: Option<HubKeys>,
) -> Receiver<Result<Vec<WireStrategyFile>, String>> {
    spawn_outcome(move || {
        connect_observe(&address, keys.as_ref())
            .map_err(|e| e.to_string())?
            .list_strategy_files()
            .map_err(|e| e.to_string())
    })
}

/// One file's text off the backtest server's `strategies/` folder, on a worker — the Strategy
/// pane's Open. An OBSERVE dial, like [`spawn_backtesthub_strategy_files`].
pub(crate) fn spawn_backtesthub_strategy_file_read(
    address: HubDial,
    keys: Option<HubKeys>,
    file: String,
) -> Receiver<Result<String, String>> {
    spawn_outcome(move || {
        connect_observe(&address, keys.as_ref())
            .map_err(|e| e.to_string())?
            .read_strategy_file(&file)
            .map_err(|e| e.to_string())
    })
}

/// Write one strategy file into the backtest server's `strategies/` folder, on a worker — the
/// Strategy pane's Save (the owner's ruling of 2026-11-13: the backtesthub manages the strategy
/// files). A CONTROL dial with this PC's device key ([`connect`]): a save writes code, and the
/// server refuses it on any other connection. `confirm_live`: the person confirmed saving over a file a LIVE
/// strategy trades (`vike_backtesthub_client::strategy_save`). The refusal keeps its id, so the confirm question is
/// asked on the id (`strategy_save::asks_live_confirm`); a dial that failed sent nothing.
pub(crate) fn spawn_backtesthub_strategy_file_save(
    address: HubDial,
    key: Option<HubKeys>,
    file: String,
    text: String,
    confirm_live: bool,
) -> Receiver<Result<(String, WireStrategyFile), HubCallError>> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref())
            .map_err(|e| HubCallError::NotSent(std::io::Error::other(e.to_string())))?;
        if confirm_live {
            client.save_strategy_file_confirmed_live(&file, &text)
        } else {
            client.save_strategy_file(&file, &text)
        }
    })
}

/// **A Build, through the backtesthub, on a worker** (`BuildStrategyFile`; decision 0288's amendment of
/// 2026-11-16: the strategy builder is reached by the server's daemons alone, so Studio holds no builder key):
/// the receiver yields the sha256 of `text` built as the file `file` — the sha that unblocks Run — or the
/// refusal as one sentence (a compile failure is rustc's diagnostics VERBATIM) with its rows, each error at its
/// line (u29, `CheckRefused`). The wait is a compile, so it is
/// legitimately minutes. The pre-dial refusals are `build`'s. Signed with
/// this PC's device key (`connect`): the daemon takes a Build from a Control connection only. `sdk` is the
/// toolbar's SDK pick (`None`: as the file says), so a Build compiles against what a Run will. With no pick, a
/// text whose own pin the server no longer builds is MOVED there in memory and that text built (decision 0296's
/// amendment of 2026-12-10): the answer then carries the moved text the sha256 is of, an offer the author takes.
pub fn spawn_backtesthub_build(
    address: HubDial,
    key: Option<HubKeys>,
    file: String,
    text: String,
    sdk: Option<u32>,
) -> Receiver<Result<(String, Option<WireMigratedStrategyFile>), CheckRefused>> {
    spawn_outcome(move || {
        if let Some(why) = build::refusal(&file, &text) {
            return Err(why.into());
        }
        let mut client = connect(&address, key.as_ref()).map_err(|e| e.to_string())?;
        client.build_or_migrate_strategy_file(file.trim(), &text, sdk)
    })
}

/// What a Build answers: the sha256 built, and the moved text it is of when the server moved the pin.
pub(crate) type StudioBuilt = (String, Option<WireMigratedStrategyFile>);

/// **A Migrate of the editor buffer, through the backtesthub, on a worker** (`MigrateStrategyFile`, decision 0296's
/// amendment of 2026-12-10): `text` moved as the file `file` to the newest SDK the server holds, IN MEMORY, each step
/// built there, so the wait is a compile's a step. Nothing is saved: the answer is an offer the author takes and
/// saves. A Control dial with this PC's device key, as a Build.
pub(crate) fn spawn_backtesthub_migrate(
    address: HubDial,
    key: Option<HubKeys>,
    file: String,
    text: String,
) -> Receiver<Result<WireMigratedStrategyFile, String>> {
    spawn_outcome(move || {
        connect(&address, key.as_ref())
            .map_err(|e| e.to_string())?
            .migrate_strategy_file(file.trim(), &text, None)
            .map_err(|e| e.to_string())
    })
}
