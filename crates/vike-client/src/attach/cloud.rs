//! **A cloud connect: this box attached to the research cloud's door** (the research-cloud plan's row 11.3). No ssh and
//! no tradehub: the door serves the backtest and data hubs of the cloud, at `backtester`, for the person who registered
//! this box. ONE body for `vike-trader connect https://…` and the desktop's Server line, which runs it in its own
//! process (decision 0320's amendment of 2026-12-27).
//!
//! 1. The caller's local preconditions (a settings directory, its store), then [`cloud_attach`]: this box's device key
//!    (`super::invitation::this_device`, made once and kept in its store) and the cloud tunnel started
//!    (`super::cloud_tunnel::cloud_tunnel_raise`): this program launched again in its hidden cloud-tunnel mode, carrying
//!    each connection to its ONE local SOCKS5 port to the door's tunnel of the hub it names (decision 0342).
//! 2. The caller files `config.backtest_addr` and `config.datahub_addr`, each hub as the door's server names it, and
//!    `config.hub_proxy`, that port (`super::cloud_tunnel::dial_rows`), so `vike-trader`, the desktop and `vike-mcp` dial
//!    the cloud as they dial any hub, through it (`crate::resolved::hub_dial`).
//! 3. [`cloud_verify`], the proof: a signed round trip to the backtest hub through the cloud tunnel (`Request::Quota`, a
//!    read), which names the user the door works for. A door that does not know this key yet answers `access denied`;
//!    then the key is REGISTERED (this program in the mode's `register`: the person opens the page it prints, signs in on
//!    the site and confirms the code) and the round trip runs again. Last the datahub's word through the cloud tunnel
//!    (`report_cloud_datahub`): its own `Status` block, a read the door's `backtester` may send. Never the ssh path's
//!    `GatewayStatus` (the `trade health` read), which the door refuses at this role and which read as "no datahub
//!    answered".
//!
//! The device key's private half never leaves this process: the cloud tunnel carries the handshake this process signs,
//! and the registration carries its public half and a signature made here
//! (`vike_hub_protocol::access::registration_proof`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::job::{QuotaPeriodWire, QuotaWire, TariffLeftWire};
use vike_backtesthub_client::price::REFERENCE;
use vike_config::config::{DEFAULT_BACKTEST_PORT, DEFAULT_DATAHUB_PORT};
use vike_datahub_client::DatahubClient;
use vike_hub_protocol::access::{ACCESS_DENIED, DeviceKey, registration_proof};
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::frame::HubDial;

use super::cloud_tunnel::{CLOUD_TUNNEL_MODE, cloud_tunnel_raise, register_args};
use super::invitation::this_device;
use super::{AttachError, AttachResult, Words, tunnel_hub};
use crate::refusals::RefusalClientCloud;

/// What [`cloud_attach`] leaves for [`cloud_verify`]: this program's own path (the cloud tunnel's and the
/// registration's), this box's device key, its device name and the cloud tunnel's port.
pub struct CloudAttached {
    /// This program, which the registration runs again in its cloud-tunnel mode.
    pub exe: PathBuf,
    /// The key every dial of this box signs with.
    pub key: DeviceKey,
    /// This box's device name.
    pub device: String,
    /// The cloud tunnel's ONE local SOCKS5 port (`super::tunnel_port`), which the dial rows name
    /// (`super::cloud_tunnel::dial_rows`).
    pub port: u16,
}

/// The module doc's step 1 for the door at `door` (`vike_hub_protocol::device::door_base`'s form): this box's device key,
/// then the cloud tunnel, recorded under `state_dir` at `now_ms`.
///
/// # Errors
/// This program's own path unread, the device key, or the cloud tunnel, each on its rung.
pub fn cloud_attach(
    door: &str,
    settings_dir: &Path,
    state_dir: &Path,
    now_ms: i64,
    words: &Words<'_>,
) -> AttachResult<CloudAttached> {
    let exe = own_path()?;
    let (key, device) = this_device(settings_dir, words)?;
    let port = cloud_tunnel_raise(&exe, door, state_dir, now_ms, words)?;
    Ok(CloudAttached { exe, key, device, port })
}

/// This program's own path, which the cloud tunnel and the registration run again.
///
/// # Errors
/// A path the system would not give, on the FAILED rung.
pub(super) fn own_path() -> AttachResult<PathBuf> {
    std::env::current_exe().map_err(|e| {
        AttachError::failed(RefusalClientCloud::OwnPath { why: e.to_string() }.rendered())
    })
}

/// The module doc's step 3: the signed round trip (registering this box first when the door does not know its key), its
/// verdict said, then the datahub's word.
///
/// # Errors
/// A registration or a round trip that failed: a door that answered no is FAILED, one never reached is CONNECT.
pub fn cloud_verify(
    door: &str,
    attached: &CloudAttached,
    now_ms: i64,
    words: &Words<'_>,
) -> AttachResult<()> {
    let CloudAttached { exe, key, device, port } = attached;
    let [backtest, data] =
        [DEFAULT_BACKTEST_PORT, DEFAULT_DATAHUB_PORT].map(|hub_port| tunnel_hub(*port, hub_port));
    let quota = match verify(&backtest, key) {
        Err(HubCallError::AccessDenied(why)) if why.ends_with(ACCESS_DENIED) => {
            (words.say)(&format!(
                "the door at {door} does not know this box's key yet: registering it"
            ));
            register(exe, door, key, device, now_ms, words)?;
            verify(&backtest, key)
        }
        other => other,
    }
    .map_err(|e| refused(door, key, &e))?;
    (words.say)("");
    let tariff = quota.tariff.as_ref().map_or_else(|| "no tariff".to_string(), tariff_line);
    (words.say)(&format!("verified: the cloud at {door} works for user {} ({tariff})", quota.user));
    (words.say)(&format!(
        "  device key id {} ({device}) — `vike-trader backend disconnect` stops the cloud tunnel",
        key.key_id()
    ));
    if quota.tariff.is_some() {
        say_reference(words);
    }
    report_cloud_datahub(&data, &HubKeys::of_device(key.clone()), words);
    Ok(())
}

/// A tariff in words (decision 0330: CPU units, 1 unit = 1 CPU-second of the cloud): «tariff plus: 2940 of 3000 units a
/// month left, 2 jobs at once, 600 a job».
fn tariff_line(t: &TariffLeftWire) -> String {
    let per = match t.period {
        QuotaPeriodWire::Day => "day",
        QuotaPeriodWire::Month => "month",
    };
    let jobs = if t.at_once == 1 { "job" } else { "jobs" };
    format!(
        "tariff {}: {} of {} units a {per} left, {} {jobs} at once, {} a job",
        t.name, t.units_left, t.units_per_credit, t.at_once, t.cap
    )
}

/// The reference table every user sees (`vike_backtesthub_client::price::REFERENCE`): what typical runs spend.
fn say_reference(words: &Words<'_>) {
    (words.say)("  what typical runs spend (1 unit = 1 CPU-second):");
    for row in REFERENCE {
        let units = if row.units_min == row.units_max {
            row.units_min.to_string()
        } else {
            format!("{}-{}", row.units_min, row.units_max)
        };
        (words.say)(&format!("    {units:>5}  {}", row.example.words()));
    }
}

/// How long the cloud's datahub has to answer its status block: `crate::health`'s wait for the same read.
const CLOUD_DATAHUB_WAIT: Duration = Duration::from_secs(10);

/// The datahub's own `Status` block (`vike_datahub_client::DatahubClient::daemon_status`, `Request::Status`) through the
/// cloud tunnel at `dial`: the module doc's last read, open to `backtester`.
fn report_cloud_datahub(dial: &HubDial, keys: &HubKeys, words: &Words<'_>) {
    let status = DatahubClient::connect_with_keys(dial, Some(keys), Scope::Read)
        .map_err(|e| e.to_string())
        .and_then(|mut client| {
            client.set_reply_timeout(Some(CLOUD_DATAHUB_WAIT));
            client.daemon_status()
        });
    let at = &dial.target;
    match status {
        Ok(_) => (words.say)(&format!("datahub reached at {at} through the cloud tunnel")),
        Err(why) => (words.say)(&format!(
            "⚠ no datahub answered at {at} through the cloud tunnel: {why}. `data` reads wait for one."
        )),
    }
}

/// One signed read through the cloud tunnel: the backtest hub's word on whom this connection works for.
fn verify(addr: &HubDial, key: &DeviceKey) -> Result<QuotaWire, HubCallError> {
    BacktesthubClient::connect_authed(addr, &HubKeys::of_device(key.clone()), Scope::Read)?.quota()
}

/// The registration: `exe` in the cloud-tunnel mode's `register`, its words where `words` puts a child's (the CLI's
/// terminal; the desktop's screen, line by line as they come): the person confirms the code it prints. The proof is
/// signed here, at `now_ms`, with this box's key.
fn register(
    exe: &Path,
    door: &str,
    key: &DeviceKey,
    device: &str,
    now_ms: i64,
    words: &Words<'_>,
) -> AttachResult<()> {
    let issued_at = now_ms / 1000;
    let proof = registration_proof(key, device, issued_at);
    let mut command = Command::new(exe);
    command.arg(CLOUD_TUNNEL_MODE).args(register_args(
        door,
        device,
        &key.public_key(),
        issued_at,
        &proof,
    ));
    let status = words.run(command, None).map_err(|e| {
        let path = exe.display().to_string();
        AttachError::connect(
            RefusalClientCloud::TunnelNotRun { path, why: e.to_string() }.rendered(),
        )
    })?;
    let door = door.to_string();
    match status.code() {
        Some(0) => Ok(()),
        Some(3) => {
            Err(AttachError::connect(RefusalClientCloud::RegisterUnreached { door }.rendered()))
        }
        _ => Err(AttachError::failed(RefusalClientCloud::RegisterRefused { door }.rendered())),
    }
}

/// A round trip that failed, on its rung: a door that answered no is FAILED, one never reached is CONNECT.
fn refused(door: &str, key: &DeviceKey, e: &HubCallError) -> AttachError {
    let (door, why) = (door.to_string(), e.to_string());
    match e {
        HubCallError::AccessDenied(_) => {
            let refused = RefusalClientCloud::Refused { door, why, key_id: key.key_id() };
            AttachError::failed(refused.rendered())
        }
        HubCallError::NotSent(_) => {
            AttachError::connect(RefusalClientCloud::Unreached { door, why }.rendered())
        }
        _ => AttachError::failed(RefusalClientCloud::Answered { door, why }.rendered()),
    }
}

#[cfg(test)]
mod tests {
    use vike_datahub_client::proto::{Request, command_roles};
    use vike_hub_protocol::access::{Role, role_may};

    /// The cloud's probe (`report_cloud_datahub`: `daemon_status`, which sends `Request::Status`) is a verb the door's
    /// `backtester` may send, and the ssh path's `GatewayStatus` is not: the false "no datahub answered" a registered
    /// box printed. MUTATION PROOF: open `GatewayStatus` to the role, or close `Status`, and an assertion fails.
    #[test]
    fn the_cloud_probe_asks_a_verb_a_backtester_may_send() {
        let may = |request: Request| role_may(Role::Backtester, command_roles(&request));
        assert!(may(Request::Status), "the cloud's probe");
        assert!(!may(Request::GatewayStatus), "the ssh path's probe, refused at the door's role");
    }
}
