//! `vike-trader connect https://…` — **this box attached to the research cloud's door** (the research-cloud plan's row
//! 11.3). No ssh and no tradehub: the door serves the backtest and data hubs of the cloud, at `backtester`, for the
//! person who registered this box.
//!
//! 1. The local preconditions `connect` always checks (a settings directory, its store), then `vike-cloud-tunnel` beside
//!    this program (`vike_client::attach::cloud_tunnel::cloud_tunnel_beside`): every release ships the two together, and
//!    its absence is a refusal naming that, before anything runs.
//! 2. This box's device key (`vike_client::attach::invitation::this_device`, made once and kept in its store).
//! 3. The cloud tunnel started (`vike_client::attach::cloud_tunnel::cloud_tunnel_raise`): this box's backtest and data
//!    hub ports carried to the door's tunnels. `config.backtest_addr` and `config.datahub_addr` are written to those
//!    ports, so this program, the desktop and `vike-mcp` dial the cloud as they dial any hub.
//! 4. The proof: a signed round trip to the backtest hub through the cloud tunnel (`Request::Quota`, a read), which
//!    names the user the door works for. A door that does not know this key yet answers `access denied`; then the key
//!    is REGISTERED (`vike-cloud-tunnel register`: the person opens the page it prints, signs in on the site and
//!    confirms the code) and the round trip runs again.
//! 5. The datahub's word through the cloud tunnel ([`report_cloud_datahub`]): its own `Status` block, a read the door's
//!    `backtester` may send. Never the ssh path's `GatewayStatus` (`super::connect`'s `report_datahub`, the
//!    `trade health` read), which the door refuses at this role and which read as "no datahub answered".
//!
//! The device key's private half never leaves this process: the cloud tunnel carries the handshake this process signs,
//! and the registration carries its public half and a signature made here
//! (`vike_hub_protocol::access::registration_proof`).

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::job::{QuotaPeriodWire, QuotaWire, TariffLeftWire};
use vike_backtesthub_client::price::REFERENCE;
use vike_client::attach::cloud_tunnel::{
    cloud_tunnel_beside, cloud_tunnel_ports, cloud_tunnel_raise, dial_rows, register_args,
};
use vike_client::attach::invitation::this_device;
use vike_datahub_client::DatahubClient;
use vike_hub_protocol::access::{ACCESS_DENIED, DeviceKey, registration_proof};
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;

use super::connect::PRINTED;
use super::{Context, open_store};
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliCloud;

/// Run `connect` to the door at `door` (`vike_hub_protocol::device::door_base`'s form). The order is the module doc's.
pub(super) fn run_connect_cloud(door: &str, ctx: &Context<'_>) -> CommandResult<()> {
    let (Some(_), Some(state_dir)) = (ctx.settings_dir, ctx.state_dir) else {
        return Err(CliError::failed(RefusalCliCloud::NoProject.rendered()));
    };
    let dir = super::settings_dir(ctx);
    open_store(&dir, ctx.scope)?;
    let exe = std::env::current_exe().map_err(|e| {
        CliError::failed(RefusalCliCloud::OwnPath { why: e.to_string() }.rendered())
    })?;
    let tunnel = cloud_tunnel_beside(&exe).map_err(CliError::failed)?;

    let (key, device) = this_device(&dir, &PRINTED)?;
    cloud_tunnel_raise(&tunnel, door, state_dir, ctx.now_ms, &PRINTED)?;
    println!("settings:");
    for (row, value) in dial_rows() {
        super::set_setting_journalled(ctx, row, &value)?;
    }

    let [backtest, data] = cloud_tunnel_ports().map(|port| format!("127.0.0.1:{port}"));
    let quota = match verify(&backtest, &key) {
        Err(HubCallError::AccessDenied(why)) if why.ends_with(ACCESS_DENIED) => {
            println!("the door at {door} does not know this box's key yet: registering it");
            register(&tunnel, door, &key, &device, ctx.now_ms)?;
            verify(&backtest, &key)
        }
        other => other,
    }
    .map_err(|e| refused(door, &key, &e))?;
    println!();
    let tariff = quota.tariff.as_ref().map_or_else(|| "no tariff".to_string(), tariff_line);
    println!("verified: the cloud at {door} works for user {} ({tariff})", quota.user);
    println!(
        "  device key id {} ({device}) — `vike-trader backend disconnect` stops the cloud tunnel",
        key.key_id()
    );
    if quota.tariff.is_some() {
        print_reference();
    }
    report_cloud_datahub(&data, &HubKeys::of_device(key));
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
fn print_reference() {
    println!("  what typical runs spend (1 unit = 1 CPU-second):");
    for row in REFERENCE {
        let units = if row.units_min == row.units_max {
            row.units_min.to_string()
        } else {
            format!("{}-{}", row.units_min, row.units_max)
        };
        println!("    {units:>5}  {}", row.example.words());
    }
}

/// How long the cloud's datahub has to answer its status block: `vike_client::health`'s wait for the same read.
const CLOUD_DATAHUB_WAIT: Duration = Duration::from_secs(10);

/// The datahub's own `Status` block (`vike_datahub_client::DatahubClient::daemon_status`, `Request::Status`) through the
/// cloud tunnel at `dial`: the module doc's step 5, a read open to `backtester`.
fn report_cloud_datahub(dial: &str, keys: &HubKeys) {
    let status = DatahubClient::connect_with_keys(dial, Some(keys), Scope::Read)
        .map_err(|e| e.to_string())
        .and_then(|mut client| {
            client.set_reply_timeout(Some(CLOUD_DATAHUB_WAIT));
            client.daemon_status()
        });
    match status {
        Ok(_) => println!("datahub reached at {dial}"),
        Err(why) => println!("⚠ no datahub answered at {dial}: {why}. `data` reads wait for one."),
    }
}

/// One signed read through the cloud tunnel: the backtest hub's word on whom this connection works for.
fn verify(addr: &str, key: &DeviceKey) -> Result<QuotaWire, HubCallError> {
    BacktesthubClient::connect_authed(addr, &HubKeys::of_device(key.clone()), Scope::Read)?.quota()
}

/// `vike-cloud-tunnel register`, its words on this terminal: the person confirms the code it prints. The proof is
/// signed here, at `now_ms`, with this box's key.
fn register(
    tunnel: &Path,
    door: &str,
    key: &DeviceKey,
    device: &str,
    now_ms: i64,
) -> CommandResult<()> {
    let issued_at = now_ms / 1000;
    let proof = registration_proof(key, device, issued_at);
    let status = Command::new(tunnel)
        .args(register_args(door, device, &key.public_key(), issued_at, &proof))
        .status()
        .map_err(|e| {
            let path = tunnel.display().to_string();
            CliError::connect(RefusalCliCloud::TunnelNotRun { path, why: e.to_string() }.rendered())
        })?;
    let door = door.to_string();
    match status.code() {
        Some(0) => Ok(()),
        Some(3) => Err(CliError::connect(RefusalCliCloud::RegisterUnreached { door }.rendered())),
        _ => Err(CliError::failed(RefusalCliCloud::RegisterRefused { door }.rendered())),
    }
}

/// A round trip that failed, on its rung: a door that answered no is FAILED, one never reached is CONNECT.
fn refused(door: &str, key: &DeviceKey, e: &HubCallError) -> CliError {
    let (door, why) = (door.to_string(), e.to_string());
    match e {
        HubCallError::AccessDenied(_) => {
            let refused = RefusalCliCloud::Refused { door, why, key_id: key.key_id() };
            CliError::failed(refused.rendered())
        }
        HubCallError::NotSent(_) => {
            CliError::connect(RefusalCliCloud::Unreached { door, why }.rendered())
        }
        _ => CliError::failed(RefusalCliCloud::Answered { door, why }.rendered()),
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
