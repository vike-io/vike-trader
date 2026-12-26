//! `vike-trader access pass-revoke KID`: take a LOCAL pass key off `config.accesshub_pass_issuers` (the research-cloud
//! plan's row 10.3; `vike_hub_protocol::pass`).
//!
//! * `access pass`, which minted such a key and its pass for this install's own user, is gone: the door never works
//!   for that user (the owner's ruling of 2026-12-13, decision 0320's amendment of that day), so it refuses a local
//!   key's every pass. A key minted before stays on the row until this verb takes it off; it only parses there.
//! * `pass-revoke` takes that one key's entry out of the row (the row itself when it was the last), through the one
//!   journalled settings write (`crate::cmd::settings_write`). A `site` key is the site's to rotate and is never taken
//!   out here.
//! * The row is read from the settings database just before the write, as `access`' other verbs read the list.

use std::path::Path;

use vike_hub_protocol::pass::{Issuer, PassKey, parse_pass_issuers, pass_issuers_row};

use crate::cmd::backend::{Context, settings_dir};
use crate::cmd::settings_write;
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliAccessPass;

/// The door's pass keys, one `kid:site|local:<key>` entry each.
const PASS_ISSUERS: &str = "config.accesshub_pass_issuers";

/// The door's row as the settings database holds it now (its absence is no key).
#[derive(Debug, Default, PartialEq, Eq)]
struct DoorRows {
    pass_issuers: String,
}

fn rows_refused(why: String) -> CliError {
    CliError::failed(RefusalCliAccessPass::Rows { why }.rendered())
}

/// The door's row, read raw (one JSON scalar). A database that cannot be read is an error, never "no row".
fn door_rows(dir: &Path) -> CommandResult<DoorRows> {
    let source = vike_secrets::read_settings_in(dir).map_err(|e| rows_refused(e.to_string()))?;
    let mut rows = DoorRows::default();
    let Some(stored) = source.rows() else { return Ok(rows) };
    for row in &stored.settings {
        let key = format!("{}.{}", row.section, row.key);
        if key == PASS_ISSUERS {
            let typed = |e: serde_json::Error| rows_refused(format!("{key}: {e}"));
            rows.pass_issuers = serde_json::from_str(&row.value).map_err(typed)?;
        }
    }
    Ok(rows)
}

/// The row's keys; a row the door could not read is refused (the settings write refuses one, so a hand edit only).
fn keys_of(rows: &DoorRows) -> CommandResult<Vec<PassKey>> {
    parse_pass_issuers(&rows.pass_issuers).map_err(|e| rows_refused(format!("{PASS_ISSUERS} {e}")))
}

/// Write `keys` as the row, journalled; no key left takes the row away.
fn write_keys(ctx: &Context<'_>, keys: &[PassKey]) -> CommandResult<()> {
    let write = settings_write::Context {
        settings_dir: ctx.settings_dir,
        state_dir: ctx.state_dir,
        now_ms: ctx.now_ms,
        surface: "vike-trader access",
    };
    if keys.is_empty() {
        settings_write::unset_setting_journalled(&write, PASS_ISSUERS)?;
    } else {
        settings_write::set_setting_journalled(&write, PASS_ISSUERS, &pass_issuers_row(keys))?;
    }
    Ok(())
}

/// `access pass-revoke KID`: take that local key's entry out of the row.
pub(super) fn run_pass_revoke(ctx: &Context<'_>, kid: &str) -> CommandResult<()> {
    let dir = settings_dir(ctx);
    let mut keys = keys_of(&door_rows(&dir)?)?;
    let before = keys.len();
    keys.retain(|k| !(k.kid == kid && k.issuer == Issuer::Local));
    if keys.len() == before {
        let refused = RefusalCliAccessPass::NoSuchKey { kid: kid.to_string() };
        return Err(CliError::refused(refused.rendered()));
    }
    write_keys(ctx, &keys)?;
    println!("pass key {kid} revoked: the door refuses its pass from its next request");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `vike_config::config::check_pass_issuers` (the settings write's validator) and the door's `parse_pass_issuers`
    /// take and refuse the same rows: the settings model cannot name this crate's grammar (`vike-boot`'s floor).
    #[test]
    fn the_settings_check_and_the_doors_grammar_agree() {
        let key = "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg";
        let rows = [
            String::new(),
            format!("site-2026:site:{key}"),
            format!("a:site:{key},b:local:{key}"),
            format!("a:site:{key},a:local:{key}"),
            format!("a:site:{key},"),
            format!(",a:site:{key}"),
            format!("a:site:{key}, b:local:{key}"),
            format!("a:admin:{key}"),
            format!("a:site:{key}="),
            format!("a:site:{}", &key[..42]),
            format!("a:site:{key}A"),
            format!("a:site:{}B", &key[..42]),
            format!("a b:site:{key}"),
            format!("{}:site:{key}", "k".repeat(65)),
            format!("{}:site:{key}", "k".repeat(64)),
            format!("a:site:{}", "+".repeat(43)),
            "a:site".to_string(),
            format!("a:site:{key}:x"),
        ];
        for row in &rows {
            assert_eq!(
                vike_config::config::check_pass_issuers(row).is_ok(),
                parse_pass_issuers(row).is_ok(),
                "{row:?}"
            );
        }
    }
}
