//! The two KEY-MATERIAL writes the tradehub forwards (row 1.3): this daemon is the one that opens `keys.db`
//! (decision 0164), so the tradehub, which judged the person, hands it the write and opens no key file itself.
//!
//! * `Request::CredentialWrite`: a deployment key's value the tradehub's account plane accepted from a device whose
//!   role is admin, behind its typed confirm. The name is asked again by the SAME rule
//!   (`vike_venues::credential_keys::is_settable_credential_key`), a box with no store is refused, never created, and
//!   the write is ONE call of `vike_secrets::save_credentials_to_store`, its change-journal record under the actor the
//!   request carries (the person, decision 0288 item 5) and this process.
//! * `Request::RegisterInvite`: an invitation's registration the tradehub's door checked (loopback, shapes, key id).
//!   The shapes are asked again here, the boundary of the store, and the transaction is ONE call of
//!   `vike_secrets::access::register_access`, the proof checked there over the nonce and version of the tradehub
//!   connection it was made on (`vike_hub_protocol::access::invite_proof_verifies`). The tradehub records the grant.
//!
//! Both arrive on a `Scope::Trade` connection only (`vike_gatewayhub_client::proto::required_scope`): the Trade key is
//! the tradehub's alone, so the datahub's link and a desktop's key reach neither. Every refusal is
//! `RefusalGatewayhubKeyWrite`'s, and none wrote anything. The credential value lives on this connection's thread for
//! one call, inside a `Secret`: no log line, refusal or reply carries it.

use std::path::Path;

use vike_change_journal::{ChangeActor, ChangeProcess};
use vike_gatewayhub_client::proto::{ActorWire, InviteOutcome, Response};
use vike_gatewayhub_client::refusals::RefusalGatewayhubKeyWrite;
use vike_hub_protocol::access::{invite_proof_verifies, valid_name, valid_ssh_key};
use vike_hub_protocol::auth::key_fingerprint;
use vike_model::secret::Secret;
use vike_secrets::access::{RegisterOutcome, register_access};

/// A refusal of a key-material write, as the frame.
fn refused(refusal: RefusalGatewayhubKeyWrite) -> Response {
    Response::Refused(refusal.into())
}

/// `Request::CredentialWrite` against the store under `settings_dir` (the module doc).
pub fn credential_write(
    settings_dir: Option<&Path>,
    key: &str,
    value: &Secret<String>,
    actor: &ActorWire,
) -> Response {
    let Some(dir) = settings_dir else {
        return refused(RefusalGatewayhubKeyWrite::NoKeyStore);
    };
    if !vike_venues::credential_keys::is_settable_credential_key(key) {
        return refused(RefusalGatewayhubKeyWrite::NameNotSettable { key: key.to_string() });
    }
    // An ABSENT store is refused, never created: `vike-trader secrets init` is its one creator (decision 0036).
    if matches!(vike_secrets::backend_in(dir), vike_secrets::StoreBackend::Absent) {
        let remedy = vike_secrets::CREATE_STORE_REMEDY;
        return refused(RefusalGatewayhubKeyWrite::NoCredentialStore { remedy });
    }
    // The cells the tradehub's account plane wrote when it wrote itself: a deployment name belongs to no venue and
    // no tier.
    let stamp = vike_secrets::ChangeStampCredential {
        actor: change_actor(actor),
        venue: vike_change_journal::VENUE_MULTI,
        tier: vike_change_journal::ChangeCredentialTier::Untiered,
        process: change_process().clone(),
        now_ms: vike_model::now_ms(),
    };
    let written = vike_secrets::save_credentials_to_store(
        dir,
        vike_secrets::StoreTable::Credential,
        &[(key.to_string(), value.expose().clone())],
        vike_secrets::CredentialUpsertIntent::Add,
        stamp,
    );
    let (backend, journal_error) = match written {
        Ok(done) => done,
        Err(e) => return refused(RefusalGatewayhubKeyWrite::StoreRefused { why: e.to_string() }),
    };
    if let Some(err) = &journal_error {
        tracing::error!(
            error = %err.source,
            dir = %err.dir.display(),
            "vike-gatewayhub: credential write NOT recorded to the change journal (the write DID land)"
        );
    }
    let store = match backend {
        vike_secrets::StoreBackend::Database(db) => db,
        // The writer refuses with no database, and the guard above refused first.
        vike_secrets::StoreBackend::Absent => vike_secrets::db_path_in(dir),
    };
    tracing::info!(
        key,
        person = actor.person.as_deref(),
        store = %store.display(),
        "vike-gatewayhub: a credential written for the tradehub's account plane"
    );
    Response::CredentialWritten { store: store.display().to_string() }
}

/// `Request::RegisterInvite` against the store under `settings_dir` (the module doc).
pub fn register_invite(
    settings_dir: Option<&Path>,
    invite: &str,
    proof: &[u8],
    nonce: &[u8; 32],
    proto_version: u32,
    device: &str,
    public_key: &[u8],
    key_id: &str,
    ssh_key: &str,
) -> Response {
    let Some(dir) = settings_dir else {
        return refused(RefusalGatewayhubKeyWrite::NoKeyStore);
    };
    // The door checked these; the store's boundary asks again, because the ssh key lands in `authorized_keys`.
    let malformed = if !valid_name(device) {
        Some("the device name")
    } else if !valid_ssh_key(ssh_key) {
        Some("the ssh key")
    } else if public_key.len() != 32 {
        Some("the device key")
    } else if key_fingerprint(public_key) != key_id {
        Some("the key id")
    } else {
        None
    };
    if let Some(what) = malformed {
        return refused(RefusalGatewayhubKeyWrite::RegistrationMalformed { what });
    }
    let outcome = register_access(
        dir,
        invite,
        device,
        public_key,
        key_id,
        ssh_key,
        vike_model::now_ms(),
        |auth_secret| invite_proof_verifies(auth_secret, nonce, proto_version, proof),
    );
    let outcome = match outcome {
        Ok(RegisterOutcome::Registered { person, role }) => {
            InviteOutcome::Registered { person, role }
        }
        Ok(RegisterOutcome::Unknown) => InviteOutcome::Unknown,
        Ok(RegisterOutcome::Expired) => InviteOutcome::Expired,
        Ok(RegisterOutcome::AlreadyRegistered) => InviteOutcome::AlreadyRegistered,
        Ok(RegisterOutcome::WrongProof) => InviteOutcome::WrongProof,
        Ok(RegisterOutcome::DeviceTaken) => InviteOutcome::DeviceTaken,
        Err(e) => return refused(RefusalGatewayhubKeyWrite::StoreRefused { why: e.to_string() }),
    };
    Response::Registration { outcome }
}

/// The journal's actor for `actor`: the tradehub connection's wire actor, cell for cell.
fn change_actor(actor: &ActorWire) -> ChangeActor {
    ChangeActor::wire(
        actor.peer.as_deref(),
        actor.scope.as_deref(),
        actor.key_id.as_deref(),
        actor.person.as_deref().zip(actor.device.as_deref()),
    )
}

/// This process's identity on every record it writes, read once (`ChangeProcess::current` reads `current_exe`).
fn change_process() -> &'static ChangeProcess {
    static PROCESS: std::sync::OnceLock<ChangeProcess> = std::sync::OnceLock::new();
    PROCESS.get_or_init(|| ChangeProcess::current(env!("CARGO_PKG_VERSION")))
}
