//! `vike-backend accesshub` — **the program**: the boot (whose last step closes the door's fence), the rows it reads,
//! the start checks, then the accept loop on the main thread until the process is stopped.
//!
//! ```text
//! vike-backend accesshub
//! ```
//!
//! # What it reads (rows of `<project>/settings/db/vike.db`)
//!
//! - `config.accesshub_addr`: where it listens. No row, no door: it says so and exits 0.
//! - `config.accesshub_tls_cert` (ONE PEM file: the certificate chain, then its private key): TLS. Required on a
//!   public address, optional on loopback (plain HTTP there, for a tunnel). `config.accesshub_tls_client_ca`: a client
//!   must present a certificate that CA signed (a proxy in front proving it is the proxy).
//! - `config.accesshub_public_url`: the URL clients reach it at, for the 401's challenge, the resource metadata and
//!   every pass's audience. `config.accesshub_auth_server`: the metadata's authorization server.
//! - `config.accesshub_pass_issuers`: the pass check's keys. It and `config.accesshub_public_url` are read again
//!   whenever the settings store commits ([`live_judge`]), so a revoked key's pass is refused from the next request.
//! - `config.accesshub_allowed_origins`: the browser origins it takes (comma-separated); none, a request with an
//!   `Origin` is refused, and so is every `/v1/ws` upgrade (a page's WebSocket always carries its origin).
//! - `config.datahub_addr`, `config.backtest_addr`: the two research hubs every session dials, as the device
//!   `server/accesshub` (its `device_key` row, read once before the fence closes) acting for the pass's user and
//!   tariff ([`session_keys`]); `config.accesshub_datahub_slots`: how many datahub connections all sessions share.
//! - `config.accesshub_device_page`: the site's page a PC's device registration sends its person to (row 11.3); no
//!   row, no registration (`/v1/device/*` is 404). A registration is recorded in `<state>/accesshub/devices.db`
//!   (`vike_secrets::cloud_devices`, the one folder of the state root the fence lets the door write), which every
//!   PC's tunnel (`/v1/tunnel/<hub>`) is admitted by, whatever that row says.
//!
//! # A public address (decision 0320)
//!
//! An address `vike_hub_protocol::bind::bind_exposure` calls public opens only with TLS loaded, the fence CLOSED
//! (whatever `flags.fence_required` says) and a pass check that holds keys; each missing one is its own refusal.
//!
//! # Exit codes
//!
//! - `0`: no `config.accesshub_addr` row (the door is off).
//! - `2`: the command line refused.
//! - `vike_utility::cli::OPERATOR_NEEDED_EXIT` (78): the boot refused, or a start check did
//!   ([`crate::refusals::RefusalAccesshubStart`]). A restart meets the same rows again.
//!
//! No stop handler: the door keeps nothing to flush, and a run a session started is a job of the backtesthub, which
//! outlives it. SIGTERM ends it where it stands.

use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use vike_boot::fence::FenceState;
use vike_client::resolved::{
    Resolved, backtesthub_dial_address, datahub_dial_address, datahub_keyring_for,
};
use vike_config::Settings;
use vike_config::config::DEFAULT_ACCESSHUB_DATAHUB_SLOTS;
use vike_hub_protocol::access::ACCESSHUB_DEVICE;
use vike_hub_protocol::auth::HubKeys;
use vike_hub_protocol::bind::{BindExposure, bind_exposure};
use vike_hub_protocol::pass::{Caller, Judge, LiveJudge, parse_pass_issuers};
use vike_hub_protocol::slots::DialSlots;
use vike_transport::tls::TlsServer;
use vike_utility::cli::{OPERATOR_NEEDED_EXIT, Program};

use crate::device::Registrations;
use crate::door::{self, Door};
use crate::pass::PassCheck;
use crate::refusals::RefusalAccesshubStart;
use crate::tunnel::Tunnels;
use crate::ws::WsHubs;

/// The name a stderr line and a usage line open with.
const BIN: &str = "vike-backend accesshub";

/// The line logged once the door listens: the deploy's readiness value for its unit.
pub const READY_LINE: &str = "vike-accesshub: ready";

/// The program's command line: nothing but `--help` and `--version`; everything else is a row.
#[derive(clap::Parser, Debug)]
#[command(about = "The door: MCP over HTTPS for the research cloud's users", long_about = None)]
struct AccesshubArgs {}

/// The multicall's entry point. `args` is the tail after the verb.
pub fn run(env: &HashMap<String, String>, cwd: Option<&Path>, args: &[String]) -> ExitCode {
    // A catalog id crosses our wires as its number (`vike_hub_protocol::catalog_id`): this process words it, and
    // answers the catalog verb from its own table.
    vike_errors_table::teach_catalog();
    let version = vike_buildinfo::version_line(env!("CARGO_PKG_NAME"));
    let _: AccesshubArgs = match Program::new(BIN, &version).try_parse_from(args) {
        Ok(cli) => cli,
        Err(exit) => exit.emit(),
    };
    let booted = match boot(env, cwd) {
        Ok(booted) => booted,
        Err(e) => {
            eprintln!("{BIN}: {e}");
            return ExitCode::from(OPERATOR_NEEDED_EXIT);
        }
    };
    let _log_guards = vike_log::init(vike_log::LogConfig {
        file_prefix: "vike-accesshub".to_string(),
        file_level: booted.settings.preferences.log_file_level.clone(),
        project_dir: booted.log_home.clone(),
        ..Default::default()
    });
    tracing::info!("{}", booted.identity_line);
    booted.fence.report(BIN);
    let pass = live_judge(booted.settings_dir.clone());
    let plan = match plan(&booted.settings, &booted.fence, &pass) {
        Ok(Some(plan)) => plan,
        Ok(None) => {
            tracing::info!(
                "vike-accesshub: the door is OFF (no config.accesshub_addr row); nothing was bound"
            );
            return ExitCode::SUCCESS;
        }
        Err(refusal) => return refuse(&refusal),
    };
    let allowed_origins = booted.settings.config.accesshub_allowed_origins.clone();
    let public_url = booted.settings.config.accesshub_public_url.clone();
    let auth_server = booted.settings.config.accesshub_auth_server.clone();
    let datahub_slots =
        booted.settings.config.accesshub_datahub_slots.unwrap_or(DEFAULT_ACCESSHUB_DATAHUB_SLOTS);
    let device_page = booted.settings.config.accesshub_device_page.clone();
    let devices = booted.state_dir.as_deref().map(vike_secrets::cloud_devices::devices_path);
    let resolved = Resolved::from_booted(booted, env.clone(), BIN);
    let (person, device) = (ACCESSHUB_DEVICE.person, ACCESSHUB_DEVICE.device);
    let Some(keys) = datahub_keyring_for(&resolved, BIN, person, device) else {
        return refuse(&RefusalAccesshubStart::NoDeviceKey);
    };
    let backtest = backtesthub_dial_address(None, resolved.backtest_addr.as_deref());
    let datahub = datahub_dial_address(None, resolved.datahub_addr.as_deref());
    let slots = Arc::new(DialSlots::new(datahub_slots as usize));
    let ws = ws_hubs(backtest.clone(), datahub.clone(), keys.clone(), Arc::clone(&slots));
    let tunnels = devices.clone().map(|devices| {
        Tunnels::new(backtest.clone(), datahub.clone(), keys.clone(), Arc::clone(&slots), devices)
    });
    let registrations =
        device_page.zip(devices).map(|(page, devices)| Registrations::new(page, devices));
    let open_server = session_server(backtest, datahub, keys, slots);
    let listener = match TcpListener::bind(&plan.addresses[..]) {
        Ok(listener) => listener,
        Err(e) => {
            return refuse(&RefusalAccesshubStart::Bind { addr: plan.addr, why: e.to_string() });
        }
    };
    let door = Door::new(
        Box::new(pass),
        open_server,
        allowed_origins.as_deref(),
        public_url.as_deref(),
        auth_server.as_deref(),
    )
    .with_ws(ws);
    let door = Arc::new(with_cloud_devices(door, tunnels, registrations));
    tracing::info!(addr = %plan.addr, tls = plan.tls.is_some(), "{READY_LINE}; serving MCP at /mcp, pages at /v1/ws, PCs at /v1/tunnel");
    door::serve(&listener, &door, plan.tls.as_ref());
    ExitCode::SUCCESS
}

/// `door` serving PCs' tunnels over `tunnels` (no state root, none) and their registrations over `registrations` (no
/// `config.accesshub_device_page` row, none).
fn with_cloud_devices(
    door: Door,
    tunnels: Option<Tunnels>,
    registrations: Option<Registrations>,
) -> Door {
    let door = match tunnels {
        Some(tunnels) => door.with_tunnels(tunnels),
        None => door,
    };
    match registrations {
        Some(registrations) => door.with_registrations(registrations),
        None => door,
    }
}

/// **The server each session gets**: `vike_mcp::Server::for_user`, the `user` ring's research tools at `backtester`
/// with no node, whoever the caller is (the seven locks' second: no branch here reads a role), dialling the two
/// research hubs at `backtest` and `datahub` with [`session_keys`].
///
/// Every session of one user issues and confirms its previews in ONE store (`vike_mcp::PreviewTokens`), kept here by
/// the pass's user while a token of it can still be confirmed: a client that keeps no MCP session gets a session per
/// call (`crate::door`), and its confirm must find the token its preview minted in the call before. ⚠ Keyed by the
/// user and nothing wider: a token is no secret, so one user's store must never answer another's confirm.
pub(crate) fn session_server(
    backtest: String,
    datahub: String,
    keys: HubKeys,
    slots: Arc<DialSlots>,
) -> Box<dyn Fn(&Caller) -> vike_mcp::Server + Send + Sync> {
    let previews: Mutex<HashMap<String, vike_mcp::PreviewTokens>> = Mutex::default();
    Box::new(move |caller| {
        let keys = session_keys(&keys, &slots, caller);
        let tokens = {
            let mut previews = vike_utility::mutex::lock(&previews);
            previews.retain(|_, tokens| !tokens.idle());
            previews.entry(caller.acting_for().0.to_string()).or_default().clone()
        };
        vike_mcp::Server::for_user(backtest.clone(), datahub.clone(), keys).sharing_previews(tokens)
    })
}

/// **What a page's `/v1/ws` requests dial** (row 10.6): the same two research hubs a session dials, under the same
/// [`session_keys`] (the door's device acting for the pass's user and tariff, the process's dial slots).
pub(crate) fn ws_hubs(
    backtest: String,
    datahub: String,
    keys: HubKeys,
    slots: Arc<DialSlots>,
) -> WsHubs {
    WsHubs { backtest, datahub, keys: Box::new(move |caller| session_keys(&keys, &slots, caller)) }
}

/// **The keys a session of `caller` dials the research hubs with**: the door's own (`keys`), naming the pass's user
/// and tariff in every handshake (row 10.4's `PersonAuth`; the backtesthub holds the runs to that tariff's quota), each
/// connection holding one of the process's dial `slots` (row 10.5), within the user's share of them
/// (`DialSlots::for_user`).
pub(crate) fn session_keys(keys: &HubKeys, slots: &DialSlots, caller: &Caller) -> HubKeys {
    let (user, tariff) = caller.acting_for();
    let slots = Arc::new(slots.for_user(user));
    keys.clone().acting_for(user, tariff.map(str::to_string)).with_dial_slots(slots)
}

/// **The pass check as the settings store holds it now** (row 10.3's `LiveJudge`): rebuilt whenever the store commits,
/// from the same layers the boot applied. A read that does not come back clean, or a key row the door cannot parse,
/// fails CLOSED (every pass refused) and is tried again at the next request; so is a store whose commits cannot be
/// watched, read again at every request.
fn live_judge(settings_dir: Option<PathBuf>) -> LiveJudge {
    let mut watch = settings_dir.as_deref().and_then(|dir| {
        vike_secrets::StoreWatch::begin(&vike_secrets::db_path_in(dir))
            .map_err(|e| {
                tracing::warn!(error = %e, "vike-accesshub: the settings store cannot be watched; its pass rows are read again at every request");
            })
            .ok()
    });
    let changed = Box::new(move || watch.as_mut().is_none_or(|w| w.changed().unwrap_or(true)));
    let load = Box::new(move || judge_of(&fresh_settings(settings_dir.as_deref()?)?));
    LiveJudge::new(changed, load)
}

/// The settings as the store holds them now, read as the boot read them; `None` (said) when the read is not clean.
fn fresh_settings(dir: &Path) -> Option<Settings> {
    let read = vike_secrets::read_settings_in(dir);
    let mut refusal = String::new();
    let source = vike_config::StoreLayer::of(Some(&read), &mut refusal);
    match vike_config::load_with_source(Some(dir), source, &vike_config::CliOverrides::default()) {
        Ok(settings) if settings.store_refusal.is_none() && settings.seal_refusal.is_none() => {
            Some(settings)
        }
        Ok(settings) => {
            tracing::error!(
                refusal = ?settings.store_refusal.as_deref().or(settings.seal_refusal.as_deref()),
                "vike-accesshub: the settings store did not read cleanly; every pass is refused until it does"
            );
            None
        }
        Err(e) => {
            tracing::error!(error = %e, "vike-accesshub: the settings could not be loaded; every pass is refused until they can");
            None
        }
    }
}

/// The pass check over `settings`' two rows; `None` (said) when the key row does not parse.
pub(crate) fn judge_of(settings: &Settings) -> Option<Judge> {
    let row = settings.config.accesshub_pass_issuers.as_deref().unwrap_or_default();
    let keys = parse_pass_issuers(row)
        .map_err(|e| {
            tracing::error!(
                "vike-accesshub: config.accesshub_pass_issuers {}; every pass is refused",
                e.rendered()
            );
        })
        .ok()?;
    let audience = settings.config.accesshub_public_url.clone();
    Some(Judge::new(keys, audience))
}

/// Say `refusal` and exit 78.
fn refuse(refusal: &RefusalAccesshubStart) -> ExitCode {
    tracing::error!("{BIN}: the door does not start: {}", refusal.rendered());
    ExitCode::from(OPERATOR_NEEDED_EXIT)
}

/// Where and how the door listens, as the start checks decided.
pub(crate) struct Plan {
    /// The address row, as written.
    pub(crate) addr: String,
    /// What it resolved to.
    pub(crate) addresses: Vec<SocketAddr>,
    /// TLS, when the rows name it.
    pub(crate) tls: Option<TlsServer>,
}

/// **The start checks**, before anything binds: `Ok(None)` when no address row opens the door; a refusal when the
/// client CA row is set without the certificate row, the TLS file does not load, the address resolves to nothing, or a PUBLIC address lacks TLS, a closed `fence`
/// or a `pass` check that holds keys.
pub(crate) fn plan(
    settings: &Settings,
    fence: &FenceState,
    pass: &dyn PassCheck,
) -> Result<Option<Plan>, RefusalAccesshubStart> {
    let Some(addr) = settings.config.accesshub_addr.as_deref().map(str::trim) else {
        return Ok(None);
    };
    let tls = match (
        settings.config.accesshub_tls_cert.as_deref(),
        settings.config.accesshub_tls_client_ca.as_deref(),
    ) {
        // The chain and its key in one file: rustls reads each kind of PEM section out of it.
        (Some(pem), ca) => Some(
            vike_transport::tls::server_config(pem, pem, ca)
                .map_err(|e| RefusalAccesshubStart::Tls { why: e.to_string() })?,
        ),
        (None, None) => None,
        (None, Some(_)) => return Err(RefusalAccesshubStart::TlsIncomplete),
    };
    let addresses: Vec<SocketAddr> =
        addr.to_socket_addrs().map(Iterator::collect).unwrap_or_default();
    let addr = addr.to_string();
    match bind_exposure(&addresses) {
        BindExposure::Unresolvable => return Err(RefusalAccesshubStart::Unresolvable { addr }),
        BindExposure::Loopback => {}
        BindExposure::Public(_) if tls.is_none() => {
            return Err(RefusalAccesshubStart::PublicWithoutTls { addr });
        }
        BindExposure::Public(_) if !matches!(fence, FenceState::Closed(_)) => {
            return Err(RefusalAccesshubStart::PublicWithoutFence { addr });
        }
        BindExposure::Public(_) if !pass.has_keys() => {
            return Err(RefusalAccesshubStart::PublicWithoutPassKeys { addr });
        }
        BindExposure::Public(_) => {}
    }
    Ok(Some(Plan { addr, addresses, tls }))
}

/// The startup this program needs: the ONE project walk, the settings, its own device key read once, then its fence
/// (`vike_boot::fence`'s `Accesshub` row: the rows, its TLS files, its logs, its port and the two research hubs').
fn boot(env: &HashMap<String, String>, cwd: Option<&Path>) -> Result<vike_boot::Booted, String> {
    vike_boot::boot(&vike_boot::BootSpec {
        fence: vike_boot::Fence::Daemon(vike_boot::FenceSpec {
            daemon: vike_boot::fence::FenceDaemon::Accesshub,
            keys: own_keys(),
            extras: vike_boot::fence::FenceExtras::default(),
        }),
        env,
        cwd,
        identity: vike_boot::Identity { name: env!("CARGO_PKG_NAME") },
        removed_env: vike_boot::RemovedEnv::Refuse,
        settings: vike_boot::SettingsLoad::Load,
        credentials: vike_boot::Credentials::DeferredNoVenueKeys(
            "the door reads no credential: it signs with its own device key (`server/accesshub`, a `device_key` \
             row), and no venue or account credential is reachable at all.",
            &[],
        ),
        log_home: vike_boot::LogHome::UnderSettings,
        disclosure: vike_boot::Disclosure::Skip(
            "`boot_lines` re-reads every settings row for its origin; this process consumes its five rows and the two \
             hub addresses and says which it acted on.",
        ),
    })
}

/// The one key the boot reads for the door before its fence closes: its own device key, `server/accesshub`, by name,
/// never the box's own device key and no hub key (the seven locks' third: the door signs as nothing else).
pub(crate) fn own_keys() -> vike_boot::OwnKeys {
    vike_boot::OwnKeys {
        device: vike_boot::DeviceKeyRead::Named {
            person: ACCESSHUB_DEVICE.person,
            device: ACCESSHUB_DEVICE.device,
        },
        hub: vike_boot::HubKeyRead::None(
            "the door dials the research hubs by its own device key alone",
        ),
    }
}

#[cfg(test)]
#[path = "accesshub_cli_tests.rs"]
mod tests;
