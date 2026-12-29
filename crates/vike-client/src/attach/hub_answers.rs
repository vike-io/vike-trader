//! **An ssh connect's proof: the server's three hubs, each asked once with this device's key, one line each, and the
//! ONE judge of what they come to** (the owner's «yes» of 2026-12-27). `vike-trader backend connect` (and
//! `vike-trader connect`), `vike-trader backend status` and the desktop's Server group all end on [`hubs_verify`].
//!
//! - The tradehub is asked `Request::StrategyStatus` under the OBSERVE scope (read-only, unable to place or change
//!   anything), the datahub and the backtesthub for their signed handshake alone, each once, in that order.
//! - [`connect_verdict`] judges: a hub that answered and refused this device's KEY is an error whatever the others
//!   said (the registration went wrong); otherwise ONE hub that answered is enough, so a server whose tradehub is not
//!   running still has its tunnel, its rows and its backtests, and its line says so with no error. Only when no hub
//!   answers does the connect fail, on the CONNECT rung.
//! - ⚠ "Not running" (nothing listens, nothing greets, or still starting) and "refused my key" are two answers, never
//!   one: [`HubAnswer::of_error`] is the one rule a hub's failure is read by.
//! - The lines are said here, through [`Words`], so the CLI and the desktop show the same ones ([`hubs_lines`]).

use std::net::SocketAddr;

use vike_backtesthub_client::BacktesthubClient;
use vike_datahub_client::DatahubClient;
use vike_hub_protocol::access::DeviceKey;
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;
use vike_tradehub_client::node_words::running_tiers;
use vike_tradehub_client::wire::{CoreSnapshotWire, StrategyStatusWire};
use vike_utility::errors::FailureOutcome;

use super::{AttachError, AttachResult, Attached, Words};
use crate::refusals::RefusalClientConnect;
use crate::resolved::hub_dial;

/// What one hub answered this device's signed connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubAnswer {
    /// It admitted this device. The tradehub's names the node ([`node_line`]); the other two say nothing more.
    Admitted(Option<String>),
    /// It answered, but not as asked (an older hub, a version skew, a refusal of the read): it runs.
    Answered(String),
    /// It answered and refused this device's KEY (never registered, or revoked).
    KeyRefused(String),
    /// Nothing answered: nothing listens there, nothing greets, or it is still starting.
    NotRunning(String),
}

impl HubAnswer {
    /// The answer a hub's failure is, alike for the three. PURE.
    pub fn of_error(e: &HubCallError) -> Self {
        let why = e.to_string();
        match (e, e.failure_outcome()) {
            (HubCallError::AccessDenied(_), _) => HubAnswer::KeyRefused(why),
            (_, FailureOutcome::Refused) => HubAnswer::Answered(why),
            _ => HubAnswer::NotRunning(why),
        }
    }

    /// The answer a call's result is.
    fn of(result: Result<Option<String>, HubCallError>) -> Self {
        result.map_or_else(|e| HubAnswer::of_error(&e), HubAnswer::Admitted)
    }
}

/// What a connect's hub answers come to: [`connect_verdict`]'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectVerdict {
    /// A hub answered and none refused this device's key.
    Connected,
    /// A hub refused this device's key: an error whatever the others said.
    KeyRefused,
    /// No hub answered.
    NoHubAnswered,
}

/// **THE judge of a connect's result**, every surface's: a refused key first, then whether any hub answered. PURE.
pub fn connect_verdict(answers: &[HubAnswer]) -> ConnectVerdict {
    if answers.iter().any(|a| matches!(a, HubAnswer::KeyRefused(_))) {
        ConnectVerdict::KeyRefused
    } else if answers.iter().all(|a| matches!(a, HubAnswer::NotRunning(_))) {
        ConnectVerdict::NoHubAnswered
    } else {
        ConnectVerdict::Connected
    }
}

/// Ask the tradehub, the datahub and the backtesthub at `at` (in that order, each through `proxy` when a tunnel's
/// connect filed one: `crate::resolved::hub_dial`), each once, signed with `key`.
pub fn hubs_ask(at: [&str; 3], proxy: Option<SocketAddr>, key: &DeviceKey) -> [HubAnswer; 3] {
    let [tradehub, datahub, backtesthub] = at.map(|address| hub_dial(address, proxy));
    let keys = HubKeys::of_device(key.clone());
    let node = vike_tradehub_client::strategy_status(&tradehub, key).map(|status| {
        // A second read, for what the node runs: an account with no strategy mounted has no mount row. A node that
        // does not answer it is still admitted, and its mount rows speak instead.
        let frame = vike_tradehub_client::snapshot_once(&tradehub, key).ok();
        Some(node_line(&status, frame.as_ref()))
    });
    [
        HubAnswer::of(node),
        HubAnswer::of(DatahubClient::connect_authed(&datahub, &keys, Scope::Read).map(|_| None)),
        HubAnswer::of(
            BacktesthubClient::connect_authed(&backtesthub, &keys, Scope::Read).map(|_| None),
        ),
    ]
}

/// What the tradehub's admission says of the node: its name, what it runs, its build and its mounts. PURE.
pub fn node_line(status: &StrategyStatusWire, frame: Option<&CoreSnapshotWire>) -> String {
    let id = &status.identity;
    let runs = running_tiers(frame, &status.mounts);
    format!("node {} — {runs} — build {}, {} mount(s)", id.name, id.build, status.mounts.len())
}

/// One line per hub, the tradehub's, the datahub's and the backtesthub's, asked at `at`: what each answered, and what a
/// hub that is not running leaves this box without. PURE.
pub fn hubs_lines(at: [&str; 3], answers: &[HubAnswer; 3]) -> [String; 3] {
    let backtests = if matches!(answers[2], HubAnswer::Admitted(_)) {
        "trading unavailable, backtests work"
    } else {
        "trading unavailable"
    };
    let down = [backtests, "`data` reads wait for one", "backtests unavailable"];
    let name = ["tradehub", "datahub", "backtesthub"];
    std::array::from_fn(|i| {
        let (name, at) = (name[i], at[i]);
        match &answers[i] {
            HubAnswer::Admitted(Some(node)) => format!("{name}: {node}, reached at {at}"),
            HubAnswer::Admitted(None) => format!("{name}: reached at {at}"),
            HubAnswer::Answered(why) => {
                format!("{name}: ⚠ answered at {at}, but not as asked: {why}")
            }
            HubAnswer::KeyRefused(why) => {
                format!("{name}: ⚠ refused this device's key at {at}: {why}")
            }
            HubAnswer::NotRunning(_) => format!("{name}: not running at {at} — {}", down[i]),
        }
    })
}

/// **The proof every connect ends on**: the three hubs asked ([`hubs_ask`]), one line each and this device's key id
/// said, then [`connect_verdict`]'s verdict.
///
/// # Errors
/// A hub refused this device's key, on the FAILED rung; no hub answered, on the CONNECT rung.
pub fn hubs_verify(
    at: [&str; 3],
    proxy: Option<SocketAddr>,
    key: &DeviceKey,
    words: &Words<'_>,
) -> AttachResult<()> {
    let answers = hubs_ask(at, proxy, key);
    (words.say)("");
    for line in hubs_lines(at, &answers) {
        (words.say)(&line);
    }
    let id = key.key_id();
    (words.say)(&format!(
        "  device key id {id} — the server's `vike-trader access ls` shows it beside this device"
    ));
    match connect_verdict(&answers) {
        ConnectVerdict::Connected => Ok(()),
        ConnectVerdict::KeyRefused => {
            let refused = RefusalClientConnect::HubsKeyRefused { key_id: id };
            Err(AttachError::failed(refused.rendered()))
        }
        ConnectVerdict::NoHubAnswered => {
            let why = match &answers[0] {
                HubAnswer::NotRunning(why) => why.clone(),
                _ => String::new(),
            };
            let refused =
                RefusalClientConnect::HubsNoneAnswered { tradehub: at[0].to_string(), why };
            Err(AttachError::connect(refused.rendered()))
        }
    }
}

impl Attached {
    /// [`hubs_verify`] over the three hubs this connect attached, through its port, signed with its device key:
    /// `vike-trader backend connect`'s last step and the desktop's Server group's.
    ///
    /// # Errors
    /// [`hubs_verify`]'s.
    pub fn hubs_verify(&self, words: &Words<'_>) -> AttachResult<()> {
        let at = [&*self.dial, &self.datahub_dial, &self.backtest_dial];
        hubs_verify(at, self.proxy, &self.device, words)
    }
}

#[cfg(test)]
#[path = "hub_answers_tests.rs"]
mod hub_answers_tests;
