//! **The research cloud's PC wire** (the cloud plan's row 11.3): the door's address as a PC names it, the tunnel's
//! paths, and the device registration's requests and answers (RFC 8628's device flow, in JSON). Three programs must
//! agree on it: the door (`vike-accesshub`) serves it, `vike-cloud-tunnel` speaks it from the PC, and `vike-trader
//! connect` reads the address the person typed. It lives here, below all three, as the signed pass does (`crate::pass`).
//!
//! # The flow
//!
//! 1. `POST /v1/device/start` [`StartRequest`]: the PC's device key's PUBLIC half, its device name and a proof that it
//!    holds the private half (`crate::access::registration_proof`). Answered [`StartAnswer`]: a secret `device_code`
//!    for the PC, a short `user_code` for the person, and the site's page (`config.accesshub_device_page`) to confirm
//!    it on, plain and with the code (`verification_uri_complete`).
//! 2. The person opens the page, signs in on the site and confirms. The site signs a pass naming the user, the device
//!    key (`dev`) and the code (`user_code`), living at most two minutes (`crate::pass::Route::DeviceConfirm`), and the
//!    page sends it: `POST /v1/device/confirm` [`ConfirmRequest`], answered [`Registered`]. The door records the key
//!    for that user (`<state>/accesshub/devices.db`).
//! 3. The PC asks `POST /v1/device/token` [`TokenRequest`] every [`POLL_INTERVAL_S`] until it is answered
//!    [`Registered`] (or a refusal that ends the flow).
//!
//! Every refusal is a JSON [`Refused`]: RFC 6749's `error` word ([`error`]) and a sentence. A tunnel
//! (`/v1/tunnel/<hub>`, [`TUNNEL_HUBS`]) is a WebSocket carrying a hub connection's bytes, its handshake the hub's own.

use serde::{Deserialize, Serialize};

/// The tunnel's path, before the hub's word ([`TUNNEL_HUBS`]).
pub const TUNNEL_PATH_PREFIX: &str = "/v1/tunnel/";
/// The hubs a tunnel reaches: the backtest hub and the data hub, never the trading hub.
pub const TUNNEL_HUBS: [&str; 2] = ["backtesthub", "datahub"];
/// Where a registration starts.
pub const DEVICE_START_PATH: &str = "/v1/device/start";
/// Where the site's page confirms one.
pub const DEVICE_CONFIRM_PATH: &str = "/v1/device/confirm";
/// Where the PC asks whether it was confirmed.
pub const DEVICE_TOKEN_PATH: &str = "/v1/device/token";
/// How long a started registration waits to be confirmed, in seconds.
pub const DEVICE_CODE_LIFE_S: u64 = 600;
/// How often the PC asks, in seconds.
pub const POLL_INTERVAL_S: u64 = 5;
/// How long a confirmed registration lasts, in days: renewing it is the same step in the browser.
pub const REGISTRATION_DAYS: i64 = 30;

/// `POST /v1/device/start`'s body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRequest {
    /// The device key's 32 public bytes, 64 lower-case hex characters.
    pub public_key: String,
    /// The PC's device name (`crate::access::valid_name`).
    pub device: String,
    /// When the proof was signed, in Unix seconds.
    pub issued_at: i64,
    /// `crate::access::registration_proof`, 128 lower-case hex characters.
    pub proof: String,
}

/// `POST /v1/device/start`'s answer (RFC 8628 section 3.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartAnswer {
    /// The PC's secret for [`TokenRequest`].
    pub device_code: String,
    /// The code the person reads and the page shows, `XXXX-XXXX`.
    pub user_code: String,
    /// The site's page (`config.accesshub_device_page`).
    pub verification_uri: String,
    /// The page with the code, the key and the device in its query: what the PC opens.
    pub verification_uri_complete: String,
    /// Seconds until the code expires.
    pub expires_in: u64,
    /// Seconds between two token requests.
    pub interval: u64,
}

/// `POST /v1/device/token`'s body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRequest {
    /// [`StartAnswer::device_code`].
    pub device_code: String,
}

/// `POST /v1/device/confirm`'s body: the pass the site signed for this confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmRequest {
    /// The pass (`crate::pass::Route::DeviceConfirm`).
    pub pass: String,
}

/// A confirmed registration: `/v1/device/confirm`'s answer, and `/v1/device/token`'s once confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registered {
    /// The device key's id.
    pub key_id: String,
    /// The PC's device name.
    pub device: String,
    /// The site user it works for.
    pub sub: String,
    /// The tariff that user works under.
    pub tariff: Option<String>,
    /// When it ends, in Unix seconds.
    pub expires_at: i64,
}

/// **The cloud tunnel's record** (`<state>/node/cloud_tunnel.json`, `vike_config::config::CLOUD_TUNNEL_RECORD`): the
/// door the cloud tunnel `vike-trader connect` started carries to, and its one local port. `vike-trader` writes it
/// before it starts the cloud tunnel and removes it to stop it; the cloud tunnel exits once the file is gone or names
/// another door or port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudTunnelRecord {
    /// The door ([`door_base`]).
    pub door: String,
    /// When it was started, in Unix milliseconds.
    pub raised_ms: i64,
    /// The cloud tunnel's ONE local SOCKS5 port, on `127.0.0.1` (decision 0342); 0 in a record written before it had
    /// one, which names no running tunnel.
    #[serde(default)]
    pub port: u16,
}

/// Every refusal's body (RFC 6749 section 5.2's shape).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// One of [`error`]'s words.
    pub error: String,
    /// What a person reads.
    pub error_description: String,
}

/// The refusals' `error` words.
pub mod error {
    /// 404: this door takes no registration (no `config.accesshub_device_page` row).
    pub const REGISTRATION_OFF: &str = "registration_off";
    /// 400: a body that is not the request, a key or a device name that is none, a proof that does not verify or is
    /// not fresh.
    pub const INVALID_REQUEST: &str = "invalid_request";
    /// 503: too many registrations wait at once: ask again shortly.
    pub const TEMPORARILY_UNAVAILABLE: &str = "temporarily_unavailable";
    /// 400 (token): not confirmed yet: ask again after the interval.
    pub const AUTHORIZATION_PENDING: &str = "authorization_pending";
    /// 400 (token, confirm): the code expired: start again.
    pub const EXPIRED_TOKEN: &str = "expired_token";
    /// 400 (token): no registration has this device code.
    pub const INVALID_GRANT: &str = "invalid_grant";
    /// 401 (confirm): the pass was refused; the sentence names the rule (an id such as `accesshub.pass.expired`).
    pub const INVALID_PASS: &str = "invalid_pass";
    /// 400 (confirm): no registration waits under this code.
    pub const INVALID_USER_CODE: &str = "invalid_user_code";
    /// 400 (confirm): the pass's device key is not the one this code registers.
    pub const DEVICE_MISMATCH: &str = "device_mismatch";
    /// 409 (confirm): this code was confirmed already.
    pub const ALREADY_CONFIRMED: &str = "already_confirmed";
    /// 500: the door could not record it.
    pub const SERVER_ERROR: &str = "server_error";
}

/// **A door's address as a PC names it**: `https://HOST[:PORT]`, or `http://` on a loopback host (a door reached
/// over an ssh forward), no path but `/`, no query, no fragment, no credentials. Answered without its trailing `/`.
///
/// ⚠ Plain `http://` is refused off loopback: the tunnel carries a hub connection's bytes, and a door reached in
/// plain text could be relayed by whoever sits on the path, the device's signature and all.
///
/// # Errors
/// The [`RefusalDoorAddress`] of the rule the text breaks.
pub fn door_base(text: &str) -> Result<String, RefusalDoorAddress> {
    let text = text.trim().trim_end_matches('/');
    let named = || text.to_string();
    let (scheme, rest) =
        text.split_once("://").ok_or_else(|| RefusalDoorAddress::NotWeb { text: named() })?;
    let scheme = scheme.to_ascii_lowercase();
    if rest.is_empty()
        || rest.contains(['/', '?', '#', '@', '\\'])
        || rest.contains(char::is_whitespace)
    {
        return Err(RefusalDoorAddress::NotABase { text: named() });
    }
    // `[v6]:port`, `host:port` or a bare host.
    let (host, port) = match rest.find(']').filter(|_| rest.starts_with('[')) {
        Some(end) => (&rest[..=end], rest[end + 1..].strip_prefix(':')),
        None => rest.split_once(':').map_or((rest, None), |(host, port)| (host, Some(port))),
    };
    if host.is_empty() || port.is_some_and(|port| port.parse::<u16>().is_err()) {
        return Err(RefusalDoorAddress::NoHost { text: named() });
    }
    let loopback = matches!(host.to_ascii_lowercase().as_str(), "localhost" | "[::1]")
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback());
    match scheme.as_str() {
        "https" => Ok(format!("https://{rest}")),
        "http" if loopback => Ok(format!("http://{rest}")),
        "http" => Err(RefusalDoorAddress::PlainOffLoopback { text: named() }),
        other => Err(RefusalDoorAddress::OtherScheme { text: named(), scheme: other.to_string() }),
    }
}

vike_errors::error_enum! {
    /// Why a text is no door's address ([`door_base`]): `vike-trader connect` and `vike-cloud-tunnel` refuse it before
    /// anything is dialled.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDoorAddress with ids RefusalDoorAddressId {
        /// No scheme at all.
        NotWeb { text: String } => "accesshub.address.not_web": "'{text}' is no web address: give https://HOST",
        /// A path, a query, a fragment, a login or a blank beside the host.
        NotABase { text: String } => "accesshub.address.not_a_base":
            "'{text}' is not a door's address: give https://HOST or https://HOST:PORT, with no path, query or login",
        /// No host, or a port that is none.
        NoHost { text: String } => "accesshub.address.no_host": "'{text}' names no host and port a door listens on",
        /// Plain http to another computer: a relay on the path could carry the device's handshake on.
        PlainOffLoopback { text: String } => "accesshub.address.plain_off_loopback":
            "'{text}' is plain http off this computer: a door is reached over https, or over plain http on a \
             loopback address only",
        /// Another scheme.
        OtherScheme { text: String, scheme: String } => "accesshub.address.other_scheme":
            "'{text}' is a {scheme} address: a door is reached over https",
    }
}

/// The WebSocket address of `door`'s ([`door_base`]) tunnel to `hub` ([`TUNNEL_HUBS`]): `wss://` for `https://`,
/// `ws://` for `http://`.
pub fn tunnel_url(door: &str, hub: &str) -> String {
    let ws = door.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
    format!("{ws}{TUNNEL_PATH_PREFIX}{hub}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A door is https anywhere, plain http on loopback alone, and never carries a path, a query or a login.
    #[test]
    fn a_door_address_is_https_or_loopback_http_and_nothing_more() {
        for (typed, base) in [
            ("https://door.example.org", "https://door.example.org"),
            ("https://door.example.org:8443/", "https://door.example.org:8443"),
            ("HTTPS://door.example.org", "https://door.example.org"),
            ("http://127.0.0.1:7884", "http://127.0.0.1:7884"),
            ("http://localhost:7884", "http://localhost:7884"),
            ("http://[::1]:7884", "http://[::1]:7884"),
        ] {
            assert_eq!(door_base(typed).as_deref(), Ok(base), "{typed}");
        }
        for refused in [
            "http://door.example.org",
            "http://<host>:7884",
            "ftp://door.example.org",
            "https://door.example.org/v1",
            "https://door.example.org?x=1",
            "https://user@door.example.org",
            "https://door.example.org:port",
            "https://",
            "door.example.org",
        ] {
            assert!(door_base(refused).is_err(), "{refused}");
        }
        assert_eq!(
            tunnel_url("https://door.example.org", "datahub"),
            "wss://door.example.org/v1/tunnel/datahub"
        );
        assert_eq!(
            tunnel_url("http://127.0.0.1:7884", "backtesthub"),
            "ws://127.0.0.1:7884/v1/tunnel/backtesthub"
        );
    }
}
