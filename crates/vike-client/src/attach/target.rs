//! **What a connect names, read once**: `vike-trader connect TARGET` and the desktop's Server line both read their
//! text here, so the two accept the same targets and refuse the same ones in the same words.
//!
//! - `user@host:/folder`, the address line `vikectl install` and `vikectl status` print: this box's device key is
//!   registered over ssh in that folder's own `vike-trader access add`, then the tunnel ([`ConnectTarget::Server`],
//!   `crate::attach::Source::Server`).
//! - a bare ssh host: the tunnel, for the device key this box already holds ([`ConnectTarget::Host`],
//!   `crate::attach::Source::Held`).
//! - a web address (`https://HOST`, plain `http://` on loopback alone): the research cloud's door
//!   ([`ConnectTarget::Cloud`], the cloud plan's row 11.3), read by `vike_hub_protocol::device::door_base`, which the
//!   door and the cloud tunnel read by too. `vike-trader connect` and the desktop's Server line both reach it through
//!   `crate::attach::cloud`; [`parse_server_line`], the address line alone, refuses it
//!   (`crate::refusals::RefusalClientConnect::CloudNotAnAddressLine`).

use crate::refusals::RefusalClientConnect;

/// One address line, as `vikectl install` and `vikectl status` print it: `user@host:/project`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendLinkAddress {
    /// The ssh destination (`user@host`), not a secret.
    pub host: String,
    /// The server's project folder, absolute.
    pub project: String,
}

/// What one connect attaches to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectTarget {
    /// The address line: register this box's device key in that folder over ssh, then the tunnel.
    Server(BackendLinkAddress),
    /// A bare ssh host: the tunnel, for the device key this box already holds.
    Host(String),
    /// The research cloud's door, its address as `vike_hub_protocol::device::door_base` answers it: registered through
    /// the browser and reached through the cloud tunnel (`crate::attach::cloud`).
    Cloud(String),
}

/// Read a connect's target. PURE. A web address is the cloud's door; a text with a `:` is an address line
/// ([`parse_server_line`]); one without is a bare ssh host, held to the same host rule.
///
/// # Errors
/// A web address that is no door's, or a text that is neither shape (the typed refusal's rendered line).
pub fn parse_target(text: &str) -> Result<ConnectTarget, String> {
    let text = text.trim();
    if text.contains("://") {
        return vike_hub_protocol::device::door_base(text)
            .map(ConnectTarget::Cloud)
            .map_err(|why| RefusalClientConnect::NotADoor { why: why.to_string() }.rendered());
    }
    if text.contains(':') {
        return parse_server_line(text).map(ConnectTarget::Server);
    }
    if !ssh_host(text) {
        return Err(RefusalClientConnect::NotAnSshHost { target: text.to_string() }.rendered());
    }
    Ok(ConnectTarget::Host(text.to_string()))
}

/// Read an address line. PURE. The folder is held to `crate::attach::remote_command`'s rule (an absolute path of
/// letters, digits, `/`, `.`, `_` and `-`), and a host may not start with `-`, which ssh would read as an option.
///
/// # Errors
/// A URL (the typed refusal's rendered line), or a line that is not `user@host:/folder`.
pub fn parse_server_line(line: &str) -> Result<BackendLinkAddress, String> {
    let line = line.trim();
    // Before the shape: `https://x` splits into a host `https` and a folder `//x`, which is no refusal.
    if line.contains("://") {
        return Err(RefusalClientConnect::CloudNotAnAddressLine.rendered());
    }
    let (host, project) =
        line.rsplit_once(':').ok_or_else(|| RefusalClientConnect::NotAnAddressLine.rendered())?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-');
    if !ssh_host(host) {
        return Err(RefusalClientConnect::HostNotSsh.rendered());
    }
    if !project.starts_with('/') || !project.chars().all(plain) {
        return Err(RefusalClientConnect::FolderNotPlain.rendered());
    }
    Ok(BackendLinkAddress {
        host: host.to_string(),
        project: project.trim_end_matches('/').to_string(),
    })
}

/// An ssh destination this side hands to `ssh` as its host: not empty, no whitespace, and not starting with `-`,
/// which ssh would read as an option.
fn ssh_host(host: &str) -> bool {
    !host.is_empty() && !host.starts_with('-') && !host.chars().any(char::is_whitespace)
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod target_tests;
