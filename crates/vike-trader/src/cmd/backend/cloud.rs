//! `vike-trader connect https://…` — **this box attached to the research cloud's door** (the research-cloud plan's row
//! 11.3). The body is `vike_client::attach::cloud`'s, which the desktop's Server line runs too (its module doc says what
//! each step does and why); this verb keeps what is its own: the local preconditions `connect` always checks (a
//! settings directory, its store) and the two dial rows, journalled under this program's actor between the cloud tunnel
//! and the proof, as `backend connect` files its own.

use vike_client::attach::cloud::{cloud_attach, cloud_verify};
use vike_client::attach::cloud_tunnel::dial_rows;

use super::connect::PRINTED;
use super::{Context, open_store};
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliCloud;

/// Run `connect` to the door at `door` (`vike_hub_protocol::device::door_base`'s form).
pub(super) fn run_connect_cloud(door: &str, ctx: &Context<'_>) -> CommandResult<()> {
    let (Some(_), Some(state_dir)) = (ctx.settings_dir, ctx.state_dir) else {
        return Err(CliError::failed(RefusalCliCloud::NoProject.rendered()));
    };
    let dir = super::settings_dir(ctx);
    open_store(&dir, ctx.scope)?;
    let attached = cloud_attach(door, &dir, state_dir, ctx.now_ms, &PRINTED)?;
    println!("settings:");
    for (row, value) in dial_rows(attached.port) {
        super::set_setting_journalled(ctx, row, &value)?;
    }
    cloud_verify(door, &attached, ctx.now_ms, &PRINTED)?;
    Ok(())
}
