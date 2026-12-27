//! `vike-trader secrets split` — split the settings store into `<project>/settings/rows/settings.db` and
//! `<project>/settings/db/keys.db`, or check a store split before (`vike_secrets::split_store_in`'s module doc:
//! a copy and a check, `vike.db` only read). The server start runs it before any daemon
//! (`deploy/docker/entrypoint.sh`'s `start_server`), `deploy/docker/vikectl` on a deploy's probe copy and
//! `scripts/vike_tradehub_windows.ps1` before it starts one; a refusal is FAILED and nothing is started.

use super::*;
use crate::exit::{CliError, CommandResult};

/// `split` — split, or check, the store of the settings directory the rest of the program uses.
pub(super) fn run_split(ctx: &Context<'_>) -> CommandResult<()> {
    let settings = settings_dir_of(ctx.settings_dir, ctx.settings_dir_override);
    let done =
        vike_secrets::split_store_in(&settings).map_err(|e| CliError::failed(e.to_string()))?;
    println!("{done}");
    Ok(())
}
