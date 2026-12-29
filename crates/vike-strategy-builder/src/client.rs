//! The CLIENT half of `builder.rs`'s wire protocol — the one call that asks this service for a
//! build and waits for its answer.
//!
//! # Why this lives here and not in the caller
//!
//! `builder.rs` owns the server's whole understanding of the exchange (the hubs' ONE handshake, `Hello` →
//! `Welcome{nonce}` → a daemon's `PersonAuth` → `AuthOk`, then `Build` → `BuildOk`/`BuildErr`) plus
//! [`DOMAIN`](crate::builder::DOMAIN),
//! [`PROTO_VERSION`](crate::builder::PROTO_VERSION) and [`required_scope`](crate::builder::required_scope).
//! A client written anywhere else would be a SECOND
//! statement of that exchange, kept in step by nothing — the failure
//! `crates/vike-datahub-client/src/client.rs` avoids by living in the same crate as
//! `crates/vike-datahub-client/src/proto.rs`. So the request/response types are `pub` and this
//! module is the only thing that speaks them from the outside; [`build_remote`](crate::client::build_remote) signs under
//! `builder::DOMAIN` and presents `builder::required_scope()` by CALLING them rather than
//! restating either, so a change to the service's own auth cannot leave a client behind. The handshake's
//! frames are `vike_hub_protocol::handshake`'s (JSON) and its answer `auth_answer`'s, as every hub
//! client's; the frames past it are the service's, msgpack (`vike_hub_protocol::child_pipe::write_message`).
//!
//! # A daemon signs as ITSELF
//!
//! The caller of a build signs with its OWN device key ([`device_key`]: `server/tradehub` for the
//! tradehub, `server/backtesthub` for the backtesthub, `crate::builder::Caller::device`), and the service
//! holds the caller its frame names to that device, so neither can pass itself off as the other.
//!
//! [`device_key`]: crate::client::device_key
//!
//! # The timeout shape, and why the BUILD read is unbounded
//!
//! Mirrors `vike_datahub_client`'s client exactly, for its reasons: `CLIENT_CONNECT_TIMEOUT` and
//! `CLIENT_HANDSHAKE_DEADLINE` bound the two legs a dead host actually stalls on (the TCP connect and
//! the pre-auth exchange), and the read timeout is CLEARED before the `Build` frame goes out. The
//! clearing is load-bearing here in a way it is not even for the datahub: this service answers a
//! `Build` by RUNNING CARGO, so the legitimate wait is a compile — minutes on a cold dependency
//! tree — and any ceiling put here would eventually abort a healthy build and report it as a
//! network fault. What the caller gets instead of a timeout is a worker thread (the backtesthub's
//! connection thread, and behind it Studio's own worker, `crates/vike-studio/src/backend/backtesthub/build.rs`),
//! which is where a wait this long belongs.
//!
//! # `toolchain_fp` is a PARAMETER, and today every caller has the same honest answer: nothing
//!
//! [`Request::Build`](crate::builder::Request::Build)'s own doc records that the field rides the wire and is CHECKED against
//! nothing. It is a parameter here rather than a value this module invents, because the value that
//! would eventually be correct is the BACKTEST SERVER's fingerprint — the host that will `dlopen`
//! the artifact — and this client runs in a daemon built under its own toolchain, profile and target,
//! not the sandboxed child that loads the artifact. Sending this process's own
//! `vike_rust_strategy::fingerprint::FINGERPRINT` would therefore be a confident wrong answer the day
//! the check lands, which is worse than an empty one.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use vike_hub_protocol::access::DeviceKey;
use vike_hub_protocol::child_pipe::{read_message, write_message};
use vike_hub_protocol::frame::{connect_bounded, read_frame_raw_capped, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply, auth_answer};
use vike_hub_protocol::limits::SERVER_HANDSHAKE_MAX_FRAME_LEN;
use vike_hub_protocol::refusal::HubRefusal;

use vike_rust_strategy::sdk::Sdk;
use vike_utility::errors::CarriedRefusal;

use crate::builder::{self, Asker, Caller, PROTO_VERSION, RefusalBuilderDevice, Request, Response};

/// Write bound once the handshake is over. A `Build` body is a source file — kilobytes — so a
/// value large enough to matter is one that only ever fires on a peer that stopped reading.
const REQUEST_WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// What the builder answered for a build (`Response::BuildOk`, decision 0296): the sha256 naming the
/// artifact (a study's, `crate::render::study_sha`), the numbered SDK it was built against (`None`: SDK
/// dev, a checkout's) and its build folder. [`Built::artifact`] is where it lies. `cpu_ms` is the CPU of the build
/// its caller is chargeable for, in milliseconds (0: a cache hit, or a work directory's first build).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    pub sha: String,
    pub sdk: Option<u32>,
    pub folder: String,
    pub cpu_ms: u64,
}

impl Built {
    /// The artifact under `builds` (`<builds>/sdk-N/<folder>/<sha>.so`,
    /// `vike_rust_strategy::artifact::artifact_path`); `builds` empty gives it relative, as a parent hands
    /// a sandboxed child (`vike_strategy_sandbox::artifact_of` checks its shape).
    #[must_use]
    pub fn artifact(&self, builds: &Path) -> PathBuf {
        let sdk = self.sdk.map_or(Sdk::Dev, Sdk::Number);
        vike_rust_strategy::artifact::artifact_path(builds, sdk, &self.folder, &self.sha)
    }

    /// **The hub's check of the answer** (decision 0296): `Ok` when this build is of the SDK `wanted`
    /// names (a run's explicit override, else the file's `[strategy] sdk` pin, `crate::render::pin_of`), or
    /// `wanted` names none, or the builder built a development checkout ("SDK dev", which ignores a pin
    /// and says so on its stderr). Otherwise the refusal, naming both: a build of another SDK compiles,
    /// loads and runs that SDK's code, so it is never run in place of the one asked for, whatever builder
    /// answered (one started on another SDK's tree, an older one).
    ///
    /// # Errors
    /// [`RefusalBuilderBuildRequest::OtherSdkBuilt`], carried: a carrier hands it on, its id kept.
    pub fn of_the_sdk(&self, wanted: Option<u32>) -> Result<(), CarriedRefusal> {
        match (wanted, self.sdk) {
            (Some(asked), Some(built)) if asked != built => {
                Err(RefusalBuilderBuildRequest::OtherSdkBuilt { asked, built }.carried())
            }
            _ => Ok(()),
        }
    }

    /// [`Built::artifact`] relative to the builds directory, `/`-separated whatever the host's
    /// separator: the argument a hub hands its sandboxed child.
    #[must_use]
    pub fn relative_artifact(&self) -> String {
        let path = self.artifact(Path::new(""));
        path.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join("/")
    }
}

vike_errors::error_enum! {
    /// Why a build request did not come back with a usable build, each with its id
    /// (`vike_errors::error_enum!`, decision 0301).
    ///
    /// The variants are separated by WHOSE problem each one is, because the Studio renders them
    /// differently: [`RefusalBuilderBuildRequest::Compile`] is the builder's answer about the user's own source and
    /// belongs in front of them verbatim, while the other three are the operator's deployment.
    /// [`BuildFileError`]'s `Display` is the bare words a hub hands on.
    #[derive(Debug, Clone)]
    pub enum RefusalBuilderBuildRequest with ids RefusalBuilderBuildRequestId {
        /// The socket could not be opened, or the address resolved to nothing.
        Connect { why: String } => "strategy.builder.unreachable":
            "connect to the strategy builder failed: {why}",
        /// The peer answered, but not with what this protocol says comes next — a version skew, a
        /// truncated frame, a different service on that port.
        Protocol { why: String } => "strategy.builder.protocol_mismatch": "strategy-builder protocol error: {why}",
        /// The service refused this connection's handshake: a device key it does not list (minted since it
        /// started, a throwaway, a person's), or a signature made for a sibling service's domain. `reason` is
        /// the service's own word.
        AuthDenied { reason: String } => "strategy.builder.auth_denied":
            "the strategy builder refused this connection: {reason}. A daemon signs with its OWN device key \
             (`server/tradehub`, `server/backtesthub`) under the builder's own domain separator, and the \
             builder admits the keys its access list held when it started: after `vike-trader backend \
             mint-missing` minted one, restart the builder.",
        /// The builder refused the Build (`Response::BuildErr`). Carries its refusal frame VERBATIM — the
        /// compiler's words for the user's own source, or another refusal (`crate::render::RefusalBuilderBuild`'s id and
        /// bare words, the builder's answer): this variant only forwards it, so the builder's id shows.
        Compile { refusal: HubRefusal } => carries refusal,
            "strategy.builder.build_refused": "{refusal}",
        /// The builder built another SDK than the one asked for ([`Built::of_the_sdk`]): never run in its place.
        OtherSdkBuilt { asked: u32, built: u32 } => "strategy.builder.other_sdk_built":
            "SDK {asked} was asked for (a run's `sdk`, or the file's `[strategy] sdk`), and the \
             strategy builder built SDK {built}: it is not run in its place. Start the builder on \
             the installed SDKs (`--sdk-root <project>/vendor/vike-strategy-source`), or move the \
             file to SDK {built} (`vike-trader strategy migrate <FILE> --to {built}`)",
    }
}

impl std::error::Error for RefusalBuilderBuildRequest {}

impl RefusalBuilderBuildRequest {
    /// What this failure means for the build, in the four words every caller decides on. A refused Build
    /// is its id's ([`crate::render::RefusalBuilderBuildId::failure_outcome`]; an id this build does not know, an
    /// older or newer builder's, is `Refused`, as a compile is). A connection the builder refused or never
    /// took (`Connect`, `AuthDenied`, both before the Build is written) did not send it; a `Protocol`
    /// fault may come after it was, so its outcome is unknown; another SDK built is `Refused`.
    #[must_use]
    pub fn failure_outcome(&self) -> vike_utility::errors::FailureOutcome {
        use vike_utility::errors::FailureOutcome;
        match self {
            RefusalBuilderBuildRequest::Compile { refusal } => {
                crate::render::RefusalBuilderBuildId::from_number(
                    vike_hub_protocol::catalog_id::number_of(&refusal.id),
                )
                .map_or(
                    FailureOutcome::Refused,
                    crate::render::RefusalBuilderBuildId::failure_outcome,
                )
            }
            RefusalBuilderBuildRequest::Connect { .. }
            | RefusalBuilderBuildRequest::AuthDenied { .. } => FailureOutcome::NotSent,
            RefusalBuilderBuildRequest::Protocol { .. } => FailureOutcome::OutcomeUnknown,
            RefusalBuilderBuildRequest::OtherSdkBuilt { .. } => FailureOutcome::Refused,
        }
    }
}

/// The service's default address — `127.0.0.1` plus [`builder::DEFAULT_PORT`], both read from
/// [`builder::bind_address`] rather than spelled again here, so the client and the service cannot
/// disagree about where this protocol lives.
#[must_use]
pub fn default_address() -> String {
    builder::bind_address(builder::DEFAULT_PORT).to_string()
}

/// Ask the builder at `addr` to compile the strategy FILE at `path` (relative to the project's
/// `strategies/` folder, `trend/momentum.rs`) whose text is `text`, for `asker` (who asks and how urgently,
/// [`Asker`]), and return what it built: the sha256 of that text, which names the artifact, the SDK and the
/// build folder ([`Built`]).
///
/// **BLOCKING, and legitimately for minutes** — the answer is on the far side of a `cargo build`.
/// Call it from a worker thread, never from a frame.
///
/// Performs the hubs' whole handshake, `key` signing [`builder::required_scope`] under [`builder::DOMAIN`]
/// and the connection's own nonce, so the signature cannot be replayed onto another connection or against
/// a sibling service. `key` must be `asker`'s caller's own device ([`device_key`]): the service refuses a
/// caller the signing device is not.
///
/// `Ok` is the design's Flow step 3/4 answer, and it is the whole of what travels onward: the
/// artifact stays on the builder's box and the caller names it to the sandboxed child by its path
/// ([`Built::artifact`]), never sending a file.
///
/// `sdk` is an explicit SDK override (`Request::Build`'s `sdk`: a backtest profile's `[strategy] sdk`, a
/// Studio's pick); `None` builds as the text says.
pub fn build_remote(
    addr: &str,
    key: &DeviceKey,
    asker: &Asker,
    path: &str,
    text: &str,
    sdk: Option<u32>,
    toolchain_fp: &str,
) -> Result<Built, RefusalBuilderBuildRequest> {
    let request = Request::Build {
        asker: asker.clone(),
        path: path.to_string(),
        text: text.to_string(),
        sdk,
        toolchain_fp: toolchain_fp.to_string(),
    };
    ask(addr, key, &request)
}

/// [`build_remote`] for a research STUDY file (owner's rule, 2026-11-15: a study is a FILE, built like
/// a strategy file): the study's folder name and its `.rs` files as `(file name, text)`; what it
/// built, its sha the one its artifact is named by (`crate::render::study_sha`).
pub fn build_study_remote(
    addr: &str,
    key: &DeviceKey,
    asker: &Asker,
    name: &str,
    files: &[(String, String)],
) -> Result<Built, RefusalBuilderBuildRequest> {
    let request = Request::BuildStudy {
        asker: asker.clone(),
        name: name.to_string(),
        files: files.to_vec(),
        // Unchecked, as `Build`'s (the module doc's last section).
        toolchain_fp: String::new(),
    };
    ask(addr, key, &request)
}

/// Ask the builder at `addr` for its STATUS BLOCK ([`Request::Status`]): the one block every hub daemon answers. The
/// reply is read under the handshake's bound (no compile follows), so a builder that stalls fails the call.
pub fn status_remote(
    addr: &str,
    key: &DeviceKey,
) -> Result<vike_hub_protocol::status::DaemonStatus, RefusalBuilderBuildRequest> {
    let mut stream = authenticated(addr, key)?;
    write_message(&mut stream, &Request::Status).map_err(proto)?;
    match read_message::<_, Response>(&mut stream).map_err(proto)? {
        Response::Status(status) => Ok(*status),
        other => Err(RefusalBuilderBuildRequest::Protocol {
            why: format!("expected Status, got {}", response_kind(&other)),
        }),
    }
}

/// A connection past the hubs' whole handshake: dialled, `Welcome` checked, `PersonAuth` answered `AuthOk`.
fn authenticated(addr: &str, key: &DeviceKey) -> Result<TcpStream, RefusalBuilderBuildRequest> {
    let mut stream = connect_bounded(addr).map_err(|e| RefusalBuilderBuildRequest::Connect {
        why: format!(
            "{addr}: {e} — the service is `vike-strategy-builder` (default {})",
            default_address()
        ),
    })?;

    let (nonce, features) = handshake(&mut stream)?;

    let scope = builder::required_scope();
    let answer =
        auth_answer(key.into(), builder::DOMAIN, &nonce, PROTO_VERSION, scope, &features, None)
            .map_err(|e| RefusalBuilderBuildRequest::Protocol { why: e.to_string() })?;
    write_frame(&mut stream, &answer).map_err(proto)?;
    match read_reply(&mut stream)? {
        HandshakeReply::AuthOk { .. } => Ok(stream),
        HandshakeReply::AuthDenied { reason } => {
            Err(RefusalBuilderBuildRequest::AuthDenied { reason })
        }
        other => Err(RefusalBuilderBuildRequest::Protocol {
            why: format!("expected AuthOk/AuthDenied, got {}", other.kind()),
        }),
    }
}

/// One build request, the whole handshake first; what was built, or the refusal.
fn ask(
    addr: &str,
    key: &DeviceKey,
    request: &Request,
) -> Result<Built, RefusalBuilderBuildRequest> {
    let mut stream = authenticated(addr, key)?;

    // The handshake is over: stop bounding the read, because what follows is a compile. See the
    // module header for why a ceiling here would abort healthy builds.
    arm_request_timeouts(&stream).map_err(proto)?;

    write_message(&mut stream, request).map_err(proto)?;

    match read_message::<_, Response>(&mut stream).map_err(proto)? {
        Response::BuildOk { sha, sdk, folder, cpu_ms } => Ok(Built { sha, sdk, folder, cpu_ms }),
        Response::BuildErr(refusal) => Err(RefusalBuilderBuildRequest::Compile { refusal }),
        other => Err(RefusalBuilderBuildRequest::Protocol {
            why: format!("expected BuildOk/BuildErr, got {}", response_kind(&other)),
        }),
    }
}

/// Why [`build_file`] came back without a sha: this daemon's device key could not be read here, or the
/// request failed ([`RefusalBuilderBuildRequest`], whose [`RefusalBuilderBuildRequest::Compile`] is the file's
/// own fault). `Display` is the refusal's words, the same either way.
#[derive(Debug, Clone)]
pub enum BuildFileError {
    /// [`device_key`] refused: no device key of the caller in the settings database, or a store that will not
    /// open. Nothing was dialled.
    Key(RefusalBuilderDevice),
    /// The request itself failed.
    Request(RefusalBuilderBuildRequest),
}

/// The BARE words a hub hands on (the refusal's `Display`, never its `rendered()`): the surface that shows them adds
/// the one id (`vike_utility::errors`'s module doc).
impl std::fmt::Display for BuildFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildFileError::Key(refusal) => write!(f, "{refusal}"),
            BuildFileError::Request(refusal) => write!(f, "{refusal}"),
        }
    }
}

impl std::error::Error for BuildFileError {}

impl BuildFileError {
    /// The refusal handed on, its one id kept (a refused Build's, the builder's own), with the rows of a refused
    /// Build's frame (`vike_hub_protocol::refusal::HubRefusal::diagnostics`): what a hub's builder seam returns.
    #[must_use]
    pub fn carried(&self) -> CarriedRefusal {
        match self {
            BuildFileError::Key(refusal) => refusal.carried(),
            BuildFileError::Request(
                refusal @ RefusalBuilderBuildRequest::Compile { refusal: frame },
            ) => refusal.carried().with_diagnostics(frame.diagnostics.clone()),
            BuildFileError::Request(refusal) => refusal.carried(),
        }
    }
}

/// **The device key `caller` signs its builds with** (row 7.1): its own server device's row
/// ([`Caller::device`]: `server/tradehub`, `server/backtesthub`). A FENCED daemon hands the read its boot made
/// before `keys.db` closed (`booted`, row 1.3: `vike_boot::Booted::device_key`, a fault kept as its words), and no
/// store is opened. Otherwise (`None`: an unfenced daemon, a one-shot run) the row of the settings database `vars`
/// locates (`$VIKE_SETTINGS_DIR` when the caller's one environment sweep carries it, else the working directory's
/// project walk, `vike_secrets::open_credential_store`) is read afresh at every build, so a key `vike-trader backend
/// mint-missing` mints is used from the next one. No other device stands in for it: the service would refuse the
/// caller it names, so a boot read of another row (the backtesthub's falls back to this box's first) is none.
///
/// # Errors
/// [`RefusalBuilderDevice::KeyMissing`] when there is no store or it holds no such row;
/// [`RefusalBuilderDevice::Unreadable`] when the store is there and will not open, or the row does not parse.
pub fn device_key(
    vars: &std::collections::HashMap<String, String>,
    booted: Option<&Result<Option<vike_secrets::access::DeviceKeyRow>, String>>,
    caller: &Caller,
) -> Result<DeviceKey, RefusalBuilderDevice> {
    let unreadable =
        |e: &dyn std::fmt::Display| RefusalBuilderDevice::Unreadable { why: e.to_string() };
    let own = caller.device();
    let missing = |store: String| RefusalBuilderDevice::KeyMissing {
        device: format!("{}/{}", own.person, own.device),
        store,
    };
    let row = if let Some(read) = booted {
        read.clone()
            .map_err(|why| RefusalBuilderDevice::Unreadable { why })?
            .filter(|row| row.person == own.person && row.device == own.device)
            .ok_or_else(|| missing("the keys this daemon's boot read".to_string()))?
    } else {
        let located = vike_secrets::open_credential_store(vars).map_err(|e| unreadable(&e))?;
        let Some(location) = located.location() else {
            return Err(missing("the settings database (none located)".to_string()));
        };
        let dir = location.settings_dir();
        vike_secrets::access::device_key_named(dir, own.person, own.device)
            .map_err(|e| unreadable(&e))?
            .ok_or_else(|| {
                missing(format!(
                    "the settings database {}",
                    vike_secrets::db_path_in(dir).display()
                ))
            })?
    };
    DeviceKey::from_pkcs8(&row.private_key).map_err(|e| unreadable(&e))
}

/// **A hub's whole ask** (plan 2b §3: the process that needs a file built asks the builder): the
/// caller's own device key as its boot read it (`booted`), else read from the settings database `vars` locates
/// ([`device_key`]), then
/// [`build_remote`] at [`default_address`] for `asker`. `Ok` is what was built: the sha256, the SDK and the
/// build folder naming the artifact ([`Built`]); `Err` is the refusal ([`BuildFileError`]: a missing device
/// key, an unreachable service, the compiler's diagnostics, an SDK the file cannot build against). `sdk` is
/// [`build_remote`]'s override. Blocking for as long as the build takes.
pub fn build_file(
    vars: &std::collections::HashMap<String, String>,
    booted: Option<&Result<Option<vike_secrets::access::DeviceKeyRow>, String>>,
    asker: &Asker,
    path: &str,
    text: &str,
    sdk: Option<u32>,
) -> Result<Built, BuildFileError> {
    let key = device_key(vars, booted, &asker.caller).map_err(BuildFileError::Key)?;
    // The fingerprint rides the wire unchecked (the module doc's last section): nothing true to send yet.
    build_remote(&default_address(), &key, asker, path, text, sdk, "")
        .map_err(BuildFileError::Request)
}

/// [`build_file`] for a research STUDY file: the caller's device key read the same way, then
/// [`build_study_remote`] at [`default_address`]. `Ok` is what was built ([`Built`]).
pub fn build_study(
    vars: &std::collections::HashMap<String, String>,
    booted: Option<&Result<Option<vike_secrets::access::DeviceKeyRow>, String>>,
    asker: &Asker,
    name: &str,
    files: &[(String, String)],
) -> Result<Built, BuildFileError> {
    let key = device_key(vars, booted, &asker.caller).map_err(BuildFileError::Key)?;
    build_study_remote(&default_address(), &key, asker, name, files)
        .map_err(BuildFileError::Request)
}

/// A builder's `Welcome` as ANY version spells it: only its number, which every version has sent first (a
/// builder before `PROTO_VERSION` 6 sent no `features`, so the shared `HandshakeReply` cannot decode it).
#[derive(Deserialize)]
enum AnyWelcome {
    Welcome { proto_version: u32 },
}

/// `Hello` → `Welcome`, returning the connection's nonce and the service's features. A protocol-version skew
/// fails HERE, naming BOTH numbers, rather than desyncing on the first frame that does not decode — a builder
/// of an older version included, whose `Welcome` is read for its number alone ([`AnyWelcome`]).
fn handshake<S: Read + Write>(
    stream: &mut S,
) -> Result<([u8; 32], Vec<String>), RefusalBuilderBuildRequest> {
    write_frame(stream, &HandshakeFrame::Hello { proto_version: PROTO_VERSION }).map_err(proto)?;
    let body = read_frame_raw_capped(stream, SERVER_HANDSHAKE_MAX_FRAME_LEN).map_err(proto)?;
    let skew = |theirs: u32| RefusalBuilderBuildRequest::Protocol {
        why: format!(
            "protocol version mismatch: this client speaks {PROTO_VERSION}, the builder speaks {theirs} — one \
             of the two binaries is stale"
        ),
    };
    match serde_json::from_slice::<HandshakeReply>(&body) {
        Ok(HandshakeReply::Welcome { proto_version, .. }) if proto_version != PROTO_VERSION => {
            Err(skew(proto_version))
        }
        Ok(HandshakeReply::Welcome { nonce: Some(nonce), features, .. }) => Ok((nonce, features)),
        Ok(HandshakeReply::AuthDenied { reason }) => {
            Err(RefusalBuilderBuildRequest::AuthDenied { reason })
        }
        Ok(other) => Err(RefusalBuilderBuildRequest::Protocol {
            why: format!("expected a keyed Welcome, got {}", other.kind()),
        }),
        Err(e) => match serde_json::from_slice::<AnyWelcome>(&body) {
            Ok(AnyWelcome::Welcome { proto_version }) if proto_version != PROTO_VERSION => {
                Err(skew(proto_version))
            }
            _ => Err(RefusalBuilderBuildRequest::Protocol {
                why: format!("expected a Welcome, got a frame that does not decode: {e}"),
            }),
        },
    }
}

/// One handshake reply off `stream`, read under the handshake's frame ceiling.
fn read_reply<S: Read>(stream: &mut S) -> Result<HandshakeReply, RefusalBuilderBuildRequest> {
    let body = read_frame_raw_capped(stream, SERVER_HANDSHAKE_MAX_FRAME_LEN).map_err(proto)?;
    serde_json::from_slice(&body).map_err(|e| RefusalBuilderBuildRequest::Protocol {
        why: format!("expected a handshake reply, got a frame that does not decode: {e}"),
    })
}

fn proto(e: io::Error) -> RefusalBuilderBuildRequest {
    RefusalBuilderBuildRequest::Protocol { why: e.to_string() }
}

/// A name for a response that arrived out of turn — never its contents, which on this protocol
/// could be a whole rustc diagnostic dump in a message about frame ordering.
fn response_kind(r: &Response) -> &'static str {
    match r {
        Response::BuildOk { .. } => "BuildOk",
        Response::BuildErr(_) => "BuildErr",
        Response::Status(_) => "Status",
    }
}

/// Clear the read bound and widen the write one, once the handshake has completed.
fn arm_request_timeouts(stream: &TcpStream) -> io::Result<()> {
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(Some(REQUEST_WRITE_TIMEOUT))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_hub_protocol::access::{AccessEntry, AccessList, Hub, TRADEHUB_DEVICE, verify_person};
    use vike_hub_protocol::auth::Scope;

    /// The client presents the scope the SERVICE requires by calling it, so the two cannot drift.
    #[test]
    fn the_client_presents_the_scope_the_service_requires() {
        assert_eq!(builder::required_scope(), Scope::Read);
    }

    /// The hub's check of an answer (`Built::of_the_sdk`): a build of another SDK than the one asked for
    /// (a run's override, else the file's pin) is refused naming both and never run; a build of the SDK
    /// asked for, an answer to a file that asked for none, and a development checkout's build (which
    /// ignores a pin) pass.
    #[test]
    fn a_build_of_another_sdk_than_asked_for_is_refused_at_the_hub() {
        let built =
            |sdk| Built { sha: "ab".repeat(32), sdk, folder: "0123abcd".to_string(), cpu_ms: 0 };
        let refused = built(Some(3)).of_the_sdk(Some(5)).expect_err("another SDK");
        let id = vike_utility::errors::Declared::declared_id(&refused);
        assert_eq!(id, Some("strategy.builder.other_sdk_built"), "carried with its id");
        let why = refused.to_string();
        assert!(why.contains("SDK 5 was asked for") && why.contains("built SDK 3"), "{why}");
        assert!(
            why.contains("--sdk-root") && why.contains("migrate <FILE> --to 3"),
            "the fix: {why}"
        );
        assert_eq!(built(Some(3)).of_the_sdk(Some(3)), Ok(()));
        assert_eq!(built(Some(3)).of_the_sdk(None), Ok(()));
        assert_eq!(built(None).of_the_sdk(Some(5)), Ok(()), "SDK dev ignores a pin");
    }

    /// A refused Build is judged by its id (defect D1): the box's passing trouble is asked again later, the
    /// compiler's verdict, the builder's own deterministic fault and an id this build does not know are final;
    /// a builder never reached sent nothing.
    #[test]
    fn a_refused_build_is_judged_by_its_id() {
        use crate::render::RefusalBuilderBuild;
        use vike_utility::errors::FailureOutcome;
        let refused = |e: RefusalBuilderBuild| {
            RefusalBuilderBuildRequest::Compile { refusal: e.into() }.failure_outcome()
        };
        assert_eq!(
            refused(RefusalBuilderBuild::Io { why: "disk full".into() }),
            FailureOutcome::NotNow
        );
        assert_eq!(
            refused(RefusalBuilderBuild::Toolchain { why: "no cargo".into() }),
            FailureOutcome::NotNow
        );
        assert_eq!(
            refused(RefusalBuilderBuild::Compile { diagnostics: "error[E0425]".into() }),
            FailureOutcome::Refused
        );
        assert_eq!(
            refused(RefusalBuilderBuild::Unsandboxed { why: "Linux 6.1".into() }),
            FailureOutcome::Refused
        );
        // A successful cargo that left no cdylib answers the same every time: never cargo again each minute.
        let no_artifact =
            RefusalBuilderBuild::NoArtifact { crate_name: "x".into(), dir: "/t".into() };
        assert_eq!(no_artifact.id().word(), "strategy.build.no_artifact");
        assert_eq!(refused(no_artifact), FailureOutcome::Refused);
        let unknown = HubRefusal::new("strategy.build.from_a_newer_builder", "words");
        assert_eq!(
            RefusalBuilderBuildRequest::Compile { refusal: unknown }.failure_outcome(),
            FailureOutcome::Refused
        );
        assert_eq!(
            RefusalBuilderBuildRequest::Connect { why: "refused".into() }.failure_outcome(),
            FailureOutcome::NotSent
        );
    }

    /// The default address is the service's own bind address, not a second literal.
    #[test]
    fn the_default_address_is_the_services_own_bind_address() {
        assert_eq!(default_address(), builder::bind_address(builder::DEFAULT_PORT).to_string());
        assert!(default_address().starts_with("127.0.0.1:"), "{}", default_address());
    }

    /// The answer this client signs is exactly the one the service's handshake admits for the tradehub's
    /// device, at the builder and nowhere else — proved against the REAL verifier
    /// (`vike_hub_protocol::access::verify_person`) rather than by re-deriving the signature here.
    #[test]
    fn a_signature_this_client_makes_is_one_the_service_admits() {
        let (key, _) = DeviceKey::generate().expect("a device key");
        let row = AccessEntry {
            person: TRADEHUB_DEVICE.person.into(),
            device: TRADEHUB_DEVICE.device.into(),
            role: TRADEHUB_DEVICE.role.stored().into(),
            public_key: key.public_key().to_vec(),
            revoked: false,
        };
        let list = AccessList::new(move |_| Some(row.clone()));
        let (nonce, scope) = ([9u8; 32], builder::required_scope());
        let features = [vike_hub_protocol::access::FEATURE_PERSON_AUTH.to_string()];
        let answer = auth_answer(
            (&key).into(),
            builder::DOMAIN,
            &nonce,
            PROTO_VERSION,
            scope,
            &features,
            None,
        );
        let Ok(HandshakeFrame::PersonAuth { key_id, scope, sig, .. }) = answer else {
            panic!("a device answers PersonAuth")
        };
        let at = |hub| {
            verify_person(&list, builder::DOMAIN, &nonce, PROTO_VERSION, &key_id, scope, &sig, hub)
        };
        assert!(at(Hub::StrategyBuilder).is_ok(), "the builder admits it");
        assert!(at(Hub::Tradehub).is_err(), "and no hub a person reaches does");
    }

    /// A version skew is reported with BOTH numbers and never silently tolerated: the deployed
    /// builder of `PROTO_VERSION` 5 (a deploy's restart window: its `Welcome` carries no `features`, so
    /// only its number is read) and a newer one alike. Driven over an in-memory pair of frames rather than
    /// a socket: the decision is pure.
    #[test]
    fn a_protocol_version_skew_names_both_numbers() {
        assert_eq!(PROTO_VERSION, 9);
        let zeros = [0u8; 32];
        let older = serde_json::json!({ "Welcome": { "proto_version": 5, "nonce": zeros } });
        let newer = serde_json::to_value(HandshakeReply::Welcome {
            proto_version: PROTO_VERSION + 7,
            features: Vec::new(),
            nonce: Some([0u8; 32]),
            catalog: None,
        })
        .expect("json");
        for (theirs, welcome) in [(5, older), (PROTO_VERSION + 7, newer)] {
            let mut framed = Vec::new();
            write_frame(&mut framed, &welcome).expect("frame the planted Welcome");
            let mut s = Scripted { out: Vec::new(), inbox: std::io::Cursor::new(framed) };
            match handshake(&mut s) {
                Err(RefusalBuilderBuildRequest::Protocol { why: msg }) => {
                    assert!(msg.contains("protocol version mismatch"), "{msg}");
                    assert!(msg.contains(&PROTO_VERSION.to_string()), "{msg}");
                    assert!(msg.contains(&theirs.to_string()), "{msg}");
                }
                other => panic!("expected a protocol error naming both versions, got {other:?}"),
            }
        }
    }

    /// An out-of-turn frame is named by KIND and never rendered — a `BuildErr` arriving where an
    /// `AuthOk` was expected must not put a rustc dump inside a frame-ordering message.
    ///
    /// ⚠ **This test has now been vacuous in TWO different shapes, and the second one is the more
    /// instructive.** Version one asserted `!response_kind(..).contains(diagnostics)`, which could
    /// not fail because `response_kind` returns `&'static str` — vacuous by TYPE. Version two
    /// built the error message itself, inside the test body, by copying [`handshake`]'s own arm:
    /// it exercised the copy, so mutating the REAL arm to render `{other:?}` left it green.
    ///
    /// A test that performs the behaviour cannot witness the behaviour; it witnesses its own copy.
    /// That is the same defect [0082](../../../docs/decisions/0082-the-plugin-mechanism-lands-without-the-feature.md)
    /// records at the scale of a whole join, and it is worth one comment here at its smallest
    /// scale, because at this size it reads like ordinary test setup.
    ///
    /// So this calls [`handshake`] — the production function — over a planted stream, exactly as
    /// the skew test above does: the frame does not decode as a handshake reply, and the decode's words
    /// name its variant, never its payload.
    #[test]
    fn an_out_of_turn_frame_is_named_by_kind_and_never_rendered() {
        let diagnostics = "error[E0425]: cannot find value `x`".to_string();
        let out_of_turn =
            Response::BuildErr(HubRefusal::new("strategy.build.compile_failed", &diagnostics));
        assert_eq!(response_kind(&out_of_turn), "BuildErr");

        // The real site: a `BuildErr` where a `Welcome` was expected. `handshake` writes its
        // `Hello` into `out` and reads this planted answer back, so the whole path that BUILDS the
        // message is the production one.
        let mut framed = Vec::new();
        write_frame(&mut framed, &out_of_turn).expect("frame the planted answer");
        let mut s = Scripted { out: Vec::new(), inbox: std::io::Cursor::new(framed) };
        let err = handshake(&mut s).expect_err("the planted frame is out of turn");
        let rendered = err.to_string();
        assert!(rendered.contains("BuildErr"), "it must name the KIND: {rendered}");
        assert!(
            !rendered.contains(&diagnostics),
            "a frame-ordering message must not carry the frame's CONTENTS: {rendered}"
        );
        // ...and the production function genuinely RAN rather than being short-circuited by a
        // read error: it wrote its `Hello` before it read anything. Without this, a `handshake`
        // that failed on the WRITE would produce a `Protocol` error too and the assertions above
        // could pass for a reason that has nothing to do with frame ordering.
        assert!(!s.out.is_empty(), "handshake must send its Hello before reading the answer");
    }

    /// A `Read`/`Write` pair over planted bytes — no socket, no timing. Shared by the two frame
    /// tests, both of which drive the production [`handshake`] over it rather than re-implementing
    /// what it does.
    struct Scripted {
        /// What `handshake` WROTE — its `Hello`. Read by both tests, as the witness that the
        /// production function got as far as its read at all.
        out: Vec<u8>,
        inbox: std::io::Cursor<Vec<u8>>,
    }
    impl Write for Scripted {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.out.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Read for Scripted {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.inbox.read(b)
        }
    }
}
