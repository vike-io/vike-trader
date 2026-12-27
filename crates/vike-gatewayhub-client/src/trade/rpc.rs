//! The stateless trade-scope one-shots: the arming table, the preflight legs and the two key-material writes the
//! tradehub forwards (row 1.3). Each dials a fresh `Scope::Trade` connection (a loopback dial plus one HMAC), asks
//! one question and drops the connection - the positional seams' rule (`crate::client`'s module doc) - so a daemon
//! that is down is one `Err` naming the address, and nothing is held between assemblies.
//!
//! Each failure is a [`HubCallError`] (`crate::client`'s module doc says which phase builds which
//! variant): a daemon-side refusal is `Refused` with the daemon's text (and its id, from a refusal frame), a missing
//! feature string `NotOffered`, a daemon that is not there `NotSent`.
//!
//! No credential travels back: the arming table is words and static facts, the preflight legs are observations
//! (`proto/backend_dto.rs`), a key write answers its store's path and a registration its outcome. The one value that
//! travels OUT is [`credential_write`]'s, inside a `Secret` (`crate::proto::Request::CredentialWrite`).

use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::handshake::Registration;
use vike_hub_protocol::refusal::HubRefusal;

use crate::client::{GatewayClient, GatewayLink, unexpected};
use crate::proto::{
    ActorWire, ArmingTableWire, FEATURE_GATEWAY_ARMING, FEATURE_GATEWAY_CREDENTIAL_WRITE,
    FEATURE_GATEWAY_PREFLIGHT, FEATURE_GATEWAY_REGISTER_INVITE, InviteOutcome, PreflightAnswer,
    PreflightStep, Request, Response,
};

/// Every venue's static facts and every account's arming row, as the daemon computes them from its own
/// account table and credential store. Fetched ONCE per assembly. A daemon that does not advertise
/// `gateway_arming` is refused locally (nothing sent); a daemon-side refusal keeps the daemon's text.
pub fn arming_table(link: &GatewayLink) -> Result<ArmingTableWire, HubCallError> {
    let mut client = GatewayClient::connect(link, Scope::Trade)?;
    client.require_feature(FEATURE_GATEWAY_ARMING)?;
    match client.exchange(&Request::ArmingQuery)? {
        Response::ArmingTable(table) => Ok(*table),
        Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
        other => Err(unexpected(link.addr(), "ArmingTable", &other)),
    }
}

/// One preflight question of `venues`, measured at the daemon (`step` says which: the caller owns the
/// schedule, the daemon only measures). One dial per question, so a resample is a second call.
pub fn preflight(
    link: &GatewayLink,
    venues: &[vike_model::Venue],
    step: PreflightStep,
) -> Result<PreflightAnswer, HubCallError> {
    let mut client = GatewayClient::connect(link, Scope::Trade)?;
    client.require_feature(FEATURE_GATEWAY_PREFLIGHT)?;
    match client.exchange(&Request::PreflightQuery { venues: venues.to_vec(), step })? {
        Response::PreflightLegs { legs, plan } => Ok(PreflightAnswer { legs, plan }),
        Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
        other => Err(unexpected(link.addr(), "PreflightLegs", &other)),
    }
}

/// **Write `value` under the deployment name `key` into the gatewayhub's store**, recorded under `actor`
/// (`Request::CredentialWrite`). `Ok` is the store's path. A daemon that does not advertise `gateway_credential_write`
/// is refused locally and nothing is sent; its refusal (a name it may not write, no store) is `Refused`, and nothing
/// was written.
pub fn credential_write(
    link: &GatewayLink,
    key: &str,
    value: vike_model::secret::Secret<String>,
    actor: ActorWire,
) -> Result<String, HubCallError> {
    let mut client = GatewayClient::connect(link, Scope::Trade)?;
    client.require_feature(FEATURE_GATEWAY_CREDENTIAL_WRITE)?;
    let request = Request::CredentialWrite { key: key.to_string(), value, actor };
    match client.exchange(&request)? {
        Response::CredentialWritten { store } => Ok(store),
        other => Err(refused_or_unexpected(link, "CredentialWritten", other)),
    }
}

/// The `registration` the tradehub's invitation door checked and forwards (`Request::RegisterInvite`), under the
/// `key_id` the door computed: the gatewayhub's one transaction, the proof checked there over `nonce` and
/// `proto_version`, the door's connection's. `Ok` is what it came to (only `InviteOutcome::Registered` wrote
/// anything); a daemon that does not advertise `gateway_register_invite` is refused locally and nothing is sent.
pub fn register_invite(
    link: &GatewayLink,
    registration: Registration,
    nonce: &[u8; 32],
    proto_version: u32,
    key_id: &str,
) -> Result<InviteOutcome, HubCallError> {
    let mut client = GatewayClient::connect(link, Scope::Trade)?;
    client.require_feature(FEATURE_GATEWAY_REGISTER_INVITE)?;
    let Registration { invite, proof, device, public_key, ssh_key } = registration;
    let request = Request::RegisterInvite {
        invite,
        proof,
        nonce: *nonce,
        proto_version,
        device,
        public_key,
        key_id: key_id.to_string(),
        ssh_key,
    };
    match client.exchange(&request)? {
        Response::Registration { outcome } => Ok(outcome),
        other => Err(refused_or_unexpected(link, "Registration", other)),
    }
}

/// A key write's reply that is not its answer: the daemon's refusal (its frame, or the `Error` an older form carries),
/// or a reply of another verb.
fn refused_or_unexpected(link: &GatewayLink, wanted: &str, got: Response) -> HubCallError {
    match got {
        Response::Refused(HubRefusal { id, text, error, .. }) => {
            HubCallError::Refused { id: Some(id), text, error }
        }
        Response::Error(text) => HubCallError::Refused { id: None, text, error: None },
        other => unexpected(link.addr(), wanted, &other),
    }
}
