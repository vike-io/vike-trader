//! The operator's RESTART of ONE account (decision 0314): one fresh [`Scope::Write`] connection, one
//! [`Request::AccountRestart`], one [`Response::AccountRestart`].
//!
//! A WRITE, so it authenticates under the control key and the node re-reads the device's role before it acts.
//! The reply is read under `crate::liveness::ONE_SHOT_REPLY_TIMEOUT` (armed by `crate::handshake::one_shot_handshake`),
//! and the node bounds its own wait for the account watcher below that, answering
//! [`AccountRestartWire::StillWorking`] past it, so a slow venue login comes back as the node's words and not as this
//! call's timeout.

use vike_hub_protocol::frame::HubAddress;

use crate::handshake::{Refusal, ReplyWords, ask, one_shot_handshake, require_feature};
use crate::proto::{AccountRestartWire, FEATURE_ACCOUNT_RESTART, Request, Response};
use vike_hub_protocol::access::Signer;
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::call::HubCallError;

const RESTART: ReplyWords = ReplyWords {
    name: "account restart",
    expected: "AccountRestart",
    error_word: "refused",
    auth_denied: true,
};
/// What an older node's refusal names (`Refusal::OlderHub`'s subject); the caller decides on the typed
/// `HubCallError::NotOffered`, never on these words.
const RESTART_SUBJECT: &str = "the account restart is";
const RESTART_REFUSED: Refusal = Refusal::OlderHub(RESTART_SUBJECT);

/// Ask a node to restart ONE account ([`Request::AccountRestart`] → [`Response::AccountRestart`]): `venue`'s `account`
/// (`DEFAULT` for the unlabelled one, else its label), its ENGINE too when `engine` (the node refuses that while the
/// account holds anything).
///
/// **Feature-negotiated on [`FEATURE_ACCOUNT_RESTART`], refused CLIENT-SIDE** ([`HubCallError::NotOffered`], nothing
/// sent after the handshake). Every refusal the NODE makes (the rows do not run the account, it holds something, the
/// node does not follow its account rows, the gatewayhub cannot restart a session) is its [`Response::Error`],
/// surfaced as [`HubCallError::Refused`] carrying the operator's sentence.
///
/// # Errors
/// The handshake's errors; [`HubCallError::NotOffered`]; [`HubCallError::Refused`] for the node's no;
/// [`HubCallError::OutcomeUnknown`] once the request began to leave and no answer came.
pub fn account_restart<'k, A: HubAddress>(
    addr: A,
    control_key: impl Into<Signer<'k>>,
    venue: &str,
    account: &str,
    engine: bool,
) -> Result<AccountRestartWire, HubCallError> {
    let (mut stream, features) = one_shot_handshake(addr, control_key, Scope::Write)?;
    require_feature(&features, FEATURE_ACCOUNT_RESTART, RESTART_REFUSED)?;
    let restart =
        Request::AccountRestart { venue: venue.to_string(), account: account.to_string(), engine };
    match ask(&mut stream, &features, &restart)? {
        Response::AccountRestart(outcome) => Ok(outcome),
        other => Err(RESTART.mismatch(other)),
    }
}
