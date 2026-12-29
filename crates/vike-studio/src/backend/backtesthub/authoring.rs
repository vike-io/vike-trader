//! The Rhai strategy questions the Studio asks the backtest server (the owner's ruling of 2026-11-25: the desktop is
//! a thin client, so a script is judged by the engine and the version that will run it, never by a copy linked here):
//! the editor buffer's check with its `param()` knobs (`BacktesthubClient::check_rhai`), and the parameters of a
//! `.rhai` strategy file the server holds. The strategy catalogue (the starters and the indicators a strategy can
//! call there) rides the toolbar's server check instead (`super::spawn_backtesthub_check`), so it is read once per
//! connection. A server that predates the verbs (`FEATURE_RHAI_AUTHORING`) is refused by the client, nothing sent,
//! and the Studio asks its server check again by itself until it serves them (`StudioState::tick_server_recheck`).

use std::sync::mpsc::Receiver;

use vike_backtesthub_client::refusals::CheckRefused;
use vike_hub_protocol::auth::HubKeys;
use vike_hub_protocol::frame::HubDial;
use vike_studio_core::spawn_outcome;

use super::{connect, connect_observe};

/// What the backtest server said about one Rhai text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StudioRhaiAnswer {
    /// It compiles and its top level ran: its `param(name, default)` knobs, in declaration order.
    Compiles(Vec<(String, f64)>),
    /// It does not compile, or its top level failed: the server engine's own words, and the row of where (u29).
    Fails(CheckRefused),
    /// No server checked it: why (unreachable, a refusal of this PC's device key, a server that predates the check).
    Unchecked(String),
}

impl StudioRhaiAnswer {
    /// The client's answer (`Ok(Ok)` checked and compiles, `Ok(Err)` checked and fails, `Err` not checked) by name.
    fn of(answer: Result<Result<Vec<(String, f64)>, CheckRefused>, String>) -> Self {
        match answer {
            Ok(Ok(params)) => Self::Compiles(params),
            Ok(Err(why)) => Self::Fails(why),
            Err(why) => Self::Unchecked(why),
        }
    }
}

/// Check `script` on the backtest server at `address`, on a worker. A WRITE dial with this PC's device key
/// ([`connect`]): the server runs the script's top level, a Control verb as a Run is.
pub(crate) fn spawn_backtesthub_rhai_check(
    address: HubDial,
    key: Option<HubKeys>,
    script: String,
) -> Receiver<StudioRhaiAnswer> {
    spawn_outcome(move || {
        let checked = connect(&address, key.as_ref()).map_err(|e| e.to_string());
        StudioRhaiAnswer::of(
            checked.and_then(|mut client| client.check_rhai(&script).map_err(|e| e.to_string())),
        )
    })
}

/// A strategy's parameters as the Param scan pane's rows take them, `(name, default as text)` in declaration
/// order: a header's (`crate::panes::param_scan::header_params`) or a script's as the server read them.
pub(crate) type StudioDeclaredParams = Vec<(String, String)>;

/// The parameters of the server's strategy file `file`, `(name, default as text)` in declaration order, on a worker:
/// its text is read (a Read dial) and `header` reads them off its header; a `.rhai` file `header` cannot read is a
/// script, checked on the server (a Write dial, as [`spawn_backtesthub_rhai_check`]'s). `Ok(None)`: neither reads
/// (a script that does not compile, a `.rs` file without a header), and the rows stay as they are.
pub(crate) fn spawn_backtesthub_file_params(
    address: HubDial,
    keys: Option<HubKeys>,
    file: String,
    header: fn(&str) -> Option<StudioDeclaredParams>,
) -> Receiver<Result<Option<StudioDeclaredParams>, String>> {
    spawn_outcome(move || {
        let mut client = connect_observe(&address, keys.as_ref()).map_err(|e| e.to_string())?;
        let text = client.read_strategy_file(&file).map_err(|e| e.to_string())?;
        if let Some(rows) = header(&text) {
            return Ok(Some(rows));
        }
        if !file.ends_with(".rhai") {
            return Ok(None);
        }
        let mut client = connect(&address, keys.as_ref()).map_err(|e| e.to_string())?;
        let found = client.check_rhai(&text).map_err(|e| e.to_string())?.ok();
        Ok(found.map(|knobs| knobs.into_iter().map(|(n, d)| (n, format!("{d}"))).collect()))
    })
}
