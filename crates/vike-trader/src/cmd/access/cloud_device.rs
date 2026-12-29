//! `vike-trader access cloud-device ls|revoke KEY_ID` — on the SERVER's box: list the PCs registered at the research
//! cloud's door, or take one back (the research-cloud plan's row 11.3).
//!
//! A PC registers its device key through the browser (`/v1/device/confirm`), and the door records it in its own file,
//! `<state>/accesshub/devices.db` (`vike_secrets::cloud_devices`), for 30 days. `ls` reads that file read only and
//! prints each registration, never a key. Revoking marks a row: the door admits the key at no later tunnel handshake
//! and never registers it again, and a tunnel already open ends with its connection. The site takes a person's access
//! back by no longer renewing it; this verb is the owner's at once. The revoke is one `access` record in the change
//! journal, as every other verb here.
//!
//! A state root without the door's file is refused (`cli.cloud_device.no_devices_file`): it is not the server's
//! project, and "nothing to revoke" there would read as done.

use std::path::PathBuf;

use vike_hub_protocol::device::REGISTRATION_DAYS;
use vike_secrets::cloud_devices::{CloudDevice, devices_path, find, list, revoke};

use super::{journal, when};
use crate::cmd::backend::Context;
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliCloud;

/// The door's file under the state root: refused with no state root, or with no file there.
fn devices_file(ctx: &Context<'_>) -> CommandResult<PathBuf> {
    let Some(state_dir) = ctx.state_dir else {
        return Err(CliError::failed(RefusalCliCloud::NoStateDir.rendered()));
    };
    let path = devices_path(state_dir);
    if !path.exists() {
        let refusal = RefusalCliCloud::NoDevicesFile { path: path.display().to_string() };
        return Err(CliError::failed(refusal.rendered()));
    }
    Ok(path)
}

/// `cloud-device ls`.
pub(super) fn run_ls(ctx: &Context<'_>) -> CommandResult<()> {
    let path = devices_file(ctx)?;
    let rows = list(&path).map_err(CliError::failed)?;
    for line in ls_lines(&rows, ctx.now_ms) {
        println!("{line}");
    }
    Ok(())
}

/// `ls`'s lines at `now_ms`: one per registration, its key id, device, user, tariff, when it was registered (its end
/// less the registration's days), its end and its state. Never a key. PURE.
fn ls_lines(rows: &[CloudDevice], now_ms: i64) -> Vec<String> {
    if rows.is_empty() {
        return vec!["no PC is registered at the door".to_string()];
    }
    let days_ms = REGISTRATION_DAYS * 24 * 3600 * 1000;
    rows.iter()
        .map(|row| {
            let state = match (row.revoked, row.expires_ms <= now_ms) {
                (true, _) => "revoked",
                (false, true) => "expired",
                (false, false) => "live",
            };
            format!(
                "{}  {}  {}  {}  registered {}  expires {}  {state}",
                row.key_id,
                row.device,
                row.sub,
                row.tariff.as_deref().unwrap_or("no tariff"),
                when(row.expires_ms.saturating_sub(days_ms)),
                when(row.expires_ms),
            )
        })
        .collect()
}

/// `cloud-device revoke KEY_ID`.
pub(super) fn run_revoke(ctx: &Context<'_>, key_id: &str) -> CommandResult<()> {
    let path = devices_file(ctx)?;
    let Some(row) = find(&path, key_id).map_err(CliError::failed)? else {
        // Not an error, as `access revoke` of a person with no live row is none: the state asked for holds.
        println!(
            "{key_id}: no registration of this device key at the door ({}); nothing to revoke",
            path.display()
        );
        return Ok(());
    };
    revoke(&path, key_id).map_err(CliError::failed)?;
    journal(
        ctx,
        "cloud-device-revoke",
        &row.sub,
        Some(&row.device),
        Some("backtester"),
        Some(key_id),
    );
    println!(
        "{key_id}: revoked ({} / {}); the door admits it at no later tunnel and never registers it again, and an \
         open one ends with its connection",
        row.sub, row.device
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use vike_secrets::cloud_devices::record;

    use super::*;

    /// A context whose state root is `state`.
    fn ctx<'a>(
        state: Option<&'a std::path::Path>,
        keys: &'a vike_client::hubkeys::HubKeyring,
    ) -> Context<'a> {
        Context {
            settings_dir: None,
            settings_dir_override: None,
            state_dir: state,
            node_addr: None,
            keys,
            backtest_addr: None,
            datahub_addr: None,
            datahub_keys: None,
            hub_proxy: None,
            scope: vike_secrets::CredentialScope::Full,
            now_ms: 0,
        }
    }

    fn registration() -> CloudDevice {
        CloudDevice {
            key_id: "nk-0011223344556677".into(),
            public_key: vec![0xab; 32],
            device: "laptop".into(),
            sub: "u42".into(),
            tariff: None,
            expires_ms: i64::MAX,
            revoked: false,
        }
    }

    /// A registered key is revoked and journalled; an unknown one revokes nothing and is no error; no state root is
    /// refused.
    #[test]
    fn a_registration_is_revoked_by_its_key_id() {
        let state = tempfile::tempdir().expect("a state root");
        let path = devices_path(state.path());
        let row = registration();
        record(&path, &row).expect("recorded");
        let keys = vike_client::hubkeys::HubKeyring::default();
        let ctx = ctx(Some(state.path()), &keys);
        run_revoke(&ctx, "nk-ffffffffffffffff").expect("an unknown key is no error");
        assert!(!find(&path, &row.key_id).unwrap().unwrap().revoked);
        run_revoke(&ctx, &row.key_id).expect("revoked");
        assert!(find(&path, &row.key_id).unwrap().unwrap().revoked);
        let journal =
            std::fs::read_dir(state.path().join("changes")).map(|d| d.count()).unwrap_or(0);
        assert!(journal > 0, "the revoke is journalled");
        let none = Context { state_dir: None, ..ctx };
        run_revoke(&none, &row.key_id).expect_err("no state root");
    }

    /// **A state root without the door's file is not the server's project**: `revoke` and `ls` there are refused by
    /// their own id and a non-zero exit, and create nothing.
    #[test]
    fn a_project_without_the_doors_file_is_refused() {
        let state = tempfile::tempdir().expect("a state root");
        let keys = vike_client::hubkeys::HubKeyring::default();
        let ctx = ctx(Some(state.path()), &keys);
        for refused in [run_revoke(&ctx, "nk-0011223344556677"), run_ls(&ctx)] {
            let refused = refused.expect_err("no door's file");
            assert_eq!(refused.exit, crate::exit::Exit::Failed);
            let said = &refused.message;
            assert!(said.contains("cli.cloud_device.no_devices_file"), "{said}");
        }
        assert!(!devices_path(state.path()).exists(), "and nothing was created");
    }

    /// `ls` reads the door's file and names each registration's key id, device, user, tariff, times and state, and
    /// never its key.
    #[test]
    fn the_list_names_each_registration_and_never_a_key() {
        let state = tempfile::tempdir().expect("a state root");
        let path = devices_path(state.path());
        let expires_ms = REGISTRATION_DAYS * 24 * 3600 * 1000 + 61_000;
        let live = CloudDevice { tariff: Some("pro".into()), expires_ms, ..registration() };
        let revoked = CloudDevice { key_id: "nk-8899aabbccddeeff".into(), ..live.clone() };
        for row in [&live, &revoked] {
            record(&path, row).expect("recorded");
        }
        revoke(&path, &revoked.key_id).expect("revoked");
        let keys = vike_client::hubkeys::HubKeyring::default();
        run_ls(&ctx(Some(state.path()), &keys)).expect("listed");

        let rows = list(&path).expect("read");
        let text = ls_lines(&rows, 0).join("\n");
        assert!(
            text.contains(
                "nk-0011223344556677  laptop  u42  pro  registered 1970-01-01 00:01  expires 1970-01-31 \
                 00:01  live"
            ),
            "{text}"
        );
        assert!(text.contains("nk-8899aabbccddeeff  laptop  u42  pro") && text.contains("revoked"));
        assert!(ls_lines(&rows, i64::MAX).iter().all(|l| !l.ends_with("live")), "past its end");
        assert!(!text.contains("abab"), "a key leaked: {text}");
        assert_eq!(ls_lines(&[], 0), ["no PC is registered at the door"]);
    }
}
