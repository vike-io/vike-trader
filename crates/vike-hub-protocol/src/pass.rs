//! **The signed pass the door admits a person by** (the research-cloud plan's row 10.3, the owner's answers of
//! 2026-12-11): a JWT (RFC 7519) signed with Ed25519 (`alg: EdDSA`, RFC 8037). The SITE issues it as the OAuth access
//! token of the claude.ai connector, after its own login. The door (`vike-accesshub`, row 10.1) never works for the
//! install's own user, so no pass may name it and a `local` key's pass is refused (the owner's ruling of 2026-12-13,
//! decision 0320's amendment of that day). The door checks a pass OFFLINE: one signature under a public key of
//! `config.accesshub_pass_issuers`, no network. It never reaches a hub: the door dials the hubs with its own device key
//! and names the pass's user and tariff there (row 10.4).
//!
//! It lives in this crate, not in the door, because two crates on two sides of the layer ladder must agree on it:
//! the CLI (layer 35) revokes a key, the door (above it) checks, and the settings model validates the key row at its
//! write. The crate below all three is this one, which already holds the Ed25519 device keys (`crate::access`).
//!
//! # What a pass is, and every rule a check refuses by its own id ([`RefusalPass`])
//!
//! * At most [`MAX_PASS_BYTES`]; three base64url parts, no padding.
//! * Header: exactly `alg` and `kid`, and `typ` if it likes. Any other field (`jku`, `jwk`, `x5u`, `crit`) or any
//!   `alg` but `EdDSA` (`none` included) is refused, so neither `alg: none` nor a key carried in the pass is a door.
//! * Claims: `iss`, `aud`, `sub`, `tariff` (optional), `iat`, `nbf` (optional), `exp`, `jti`, and NOTHING else: a
//!   `role` (or any unknown claim) is refused, so no pass can ask for more than the door's one role, `backtester`.
//!   ONE route takes two more and requires both: a device confirmation (`/v1/device/confirm`,
//!   [`Route::DeviceConfirm`], the cloud plan's row 11.3) names the device key it registers (`dev`, its key id) and the
//!   code the person read (`user_code`), [`DeviceClaim`]. Every other route refuses either, as any unknown claim.
//! * `aud` is the door's public URL (`config.accesshub_public_url`); `sub` a user id a home can be named by
//!   (`vike_paths::state_path::user_home`'s rule); `tariff` a name ([`crate::access::valid_name`]).
//! * The key (`kid`) is on the door's list, tagged `site` or `local` ([`Issuer`]). Only a `site` key's pass passes,
//!   and never one for the install's own user in any ASCII case ([`crate::access::reserved_user_id`]; a stolen site
//!   key does not reach the owner's home). A `local` key (one `vike-trader access pass` minted before 2026-12-13) signs
//!   for `local` alone, which the door never works for, so its every pass is refused.
//! * Time, with [`CLOCK_SKEW_S`] either way: `iat` and `nbf` not ahead, `exp` not behind. Its life (`exp − iat`) is
//!   bounded by its route ([`Route`]): at most [`SITE_MCP_LIFETIME_S`] on `/mcp` (the site's OAuth refreshes it), at
//!   most [`WS_LIFETIME_S`] on `/v1/ws` and on `/v1/device/confirm`. A revoke is the key's entry leaving the row
//!   ([`LiveJudge`] sees it at once).
//! * Never in the address (`/mcp/<pass>`): only a `local` pass rode there, behind a flag the 2026-12-13 ruling
//!   retired with it. ⚠ A client may still put one there, and an address lands in proxy and access logs: a door logs
//!   a path through [`redacted_path`] alone.
//!
//! # Replay
//!
//! On `/mcp` a pass is a plain bearer token, sent again with every request (the MCP spec): a short life, `aud` and
//! the session's binding hold it ([`Caller::binds`]: another user is refused, another tariff ends the session). On
//! `/v1/ws` and `/v1/device/confirm` it is single use: [`ReplayLog`] keeps each `jti` until its `exp`, at most
//! [`REPLAY_LOG_MAX`] at once.
//!
//! # What the door calls (the seam, row 10.1)
//!
//! [`Judge`] (built from the rows; [`LiveJudge`] rebuilds it when the settings store commits), [`Judge::bearer`]
//! and [`Judge::check`]; [`ReplayLog::admit`] on `/v1/ws`; [`Caller::binds`] per request of a session;
//! [`challenge`] for a 401 and [`resource_metadata`] for `/.well-known/oauth-protected-resource`; [`redacted_path`]
//! for every logged path. No clock is read here: every check takes `now_s`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::access::{reserved_user_id, valid_name, valid_user_id};

/// The longest pass a door reads, in bytes: a pass is a few hundred, and a larger one is refused unparsed.
pub const MAX_PASS_BYTES: usize = 2048;
/// How far the door's clock and the issuer's may disagree, in seconds, either way.
pub const CLOCK_SKEW_S: i64 = 60;
/// The longest life of a SITE pass on `/mcp`, in seconds: the site's OAuth refreshes a short one.
pub const SITE_MCP_LIFETIME_S: i64 = 3600;
/// The longest life of any pass on `/v1/ws`, in seconds: a page's pass is single use.
pub const WS_LIFETIME_S: i64 = 120;
/// The most single-use `jti`s [`ReplayLog`] holds at once; past it a `/v1/ws` pass is answered "ask again shortly".
pub const REPLAY_LOG_MAX: usize = 100_000;
/// The MCP endpoint's path, whose pass rides in `Authorization: Bearer`.
pub const MCP_PATH: &str = "/mcp";
/// The OAuth protected-resource metadata's path (RFC 9728); `<it>/mcp` describes the `/mcp` resource.
pub const RESOURCE_METADATA_PATH: &str = "/.well-known/oauth-protected-resource";

/// The header fields a pass may carry, and nothing else.
const HEADER_FIELDS: [&str; 3] = ["alg", "kid", "typ"];
/// The claims a pass may carry, and nothing else: no role.
const CLAIMS: [&str; 8] = ["iss", "aud", "sub", "tariff", "iat", "nbf", "exp", "jti"];
/// The claims a device confirmation's pass carries ([`Route::DeviceConfirm`]): [`CLAIMS`] and the device's two.
const DEVICE_CLAIMS: [&str; 10] =
    ["iss", "aud", "sub", "tariff", "iat", "nbf", "exp", "jti", "dev", "user_code"];
/// The one signature algorithm a pass is signed with.
const ALG: &str = "EdDSA";

vike_errors::error_enum! {
    /// Why a pass (or the key row) was refused: one id per rule (the module doc).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalPass with ids RefusalPassId {
        /// The request carries no pass.
        Missing => "accesshub.pass.missing": "no pass: send `Authorization: Bearer <pass>`",
        /// Over [`MAX_PASS_BYTES`].
        TooLong { bytes: usize } => "accesshub.pass.too_long":
            "the pass is {bytes} bytes, over the 2048 a pass may be",
        /// Not three base64url parts of JSON objects of the right types, or an `exp` not after its `iat`.
        Malformed { why: &'static str } => "accesshub.pass.malformed": "the pass is not a signed pass: {why}",
        /// A header field other than `alg`, `kid` and `typ`.
        HeaderField { field: String } => "accesshub.pass.header_field":
            "the pass's header carries `{field}`; a pass header holds alg, kid and typ alone",
        /// Signed with anything but `EdDSA`, `none` included.
        Alg { alg: String } => "accesshub.pass.alg":
            "the pass is signed with `{alg}`; a pass is signed with EdDSA (Ed25519) alone",
        /// The header's key is not on the door's list: unknown, or revoked.
        UnknownKey { kid: String } => "accesshub.pass.unknown_key":
            "the pass key `{kid}` is not on this door's list (config.accesshub_pass_issuers): unknown or revoked",
        /// The signature does not verify under the key.
        Signature => "accesshub.pass.signature": "the pass's signature does not verify under its key",
        /// A claim no pass carries: a `role` among them.
        UnknownField { field: String } => "accesshub.pass.unknown_field":
            "the pass carries `{field}`, which no pass holds: a pass names a user and a tariff, never a role",
        /// `aud` is another server's, or this door knows no public URL.
        Audience => "accesshub.pass.audience":
            "the pass is for another server (aud), or this door has no public URL (config.accesshub_public_url)",
        /// `sub` is no user id a home can be named by.
        Subject => "accesshub.pass.subject":
            "the pass names no user id: 1 to 64 ASCII letters, digits, `_` or `-`",
        /// `tariff` is no name.
        Tariff => "accesshub.pass.tariff":
            "the pass names no tariff: a lower-case letter or digit, then up to 31 of a-z, 0-9, `_` and `-`",
        /// A `site` key signed for the install's own user, in some spelling.
        SiteSignsLocal => "accesshub.pass.site_signs_local":
            "a site key signed a pass for the install's own user `local`, which no pass may name: the door never \
             works for it",
        /// A `local` key signed the pass: the door takes none (the owner's ruling of 2026-12-13).
        LocalSignsUser => "accesshub.pass.local_signs_user":
            "a local key signed this pass, and the door takes no local pass: it never works for the install's own \
             user `local`",
        /// `iat` is ahead of the door's clock by more than the skew.
        FromFuture => "accesshub.pass.from_future":
            "the pass was issued more than 60 s ahead of this door's clock (iat)",
        /// `nbf` is ahead of the door's clock by more than the skew.
        NotYet => "accesshub.pass.not_yet": "the pass is not valid yet: nbf is more than 60 s ahead of this door's clock",
        /// `exp` is behind the door's clock by more than the skew.
        Expired => "accesshub.pass.expired": "the pass expired (exp, with 60 s of clock skew)",
        /// `exp − iat` over what its route allows.
        Lifetime { seconds: i64, limit: i64 } => "accesshub.pass.lifetime":
            "the pass lives {seconds} s; a pass of its key on this route lives at most {limit} s",
        /// A single-use pass (`/v1/ws`) seen before.
        Replayed => "accesshub.pass.replayed": "this pass was used already: a pass for this route is single use",
        /// [`REPLAY_LOG_MAX`] single-use passes are live at once.
        ReplayFull => outcome NotNow, "accesshub.pass.replay_full":
            "the door holds too many single-use passes right now; ask again shortly",
        /// A request of a session carries a pass of another user.
        OtherUser => "accesshub.session.other_user": "the pass names another user than this session's",
        /// A request of a session carries a pass of another tariff: the session ends, the client opens a new one.
        OtherTariff => "accesshub.session.other_tariff":
            "the pass names another tariff than this session's: open a new session",
        /// An entry of `config.accesshub_pass_issuers` that is not `kid:site|local:<32-byte key, base64url>`.
        IssuersEntry { entry: String, why: &'static str } => "accesshub.pass_issuers.entry":
            "has the entry `{entry}`, which is no pass key ({why}): write each key as `kid:site:<key>` or \
             `kid:local:<key>`, its 32 public bytes in base64url without padding, the entries joined by single commas",
        /// A key id named twice in `config.accesshub_pass_issuers`.
        IssuersTwice { kid: String } => "accesshub.pass_issuers.twice":
            "names the pass key `{kid}` twice: a key id names one key",
        /// A device confirmation's pass that does not name both the device key (`dev`) and the code (`user_code`).
        DeviceClaim => "accesshub.pass.device_claim":
            "a device confirmation's pass names the device key it registers (dev, its key id) and the code the \
             person read (user_code), both",
    }
}

/// Who holds a pass key's private half, the tag of its entry in `config.accesshub_pass_issuers`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issuer {
    /// The site: signs for its users, never for the install's own, [`crate::access::LOCAL_USER_ID`].
    Site,
    /// This install: a key `vike-trader access pass` minted before 2026-12-13, which signed for
    /// [`crate::access::LOCAL_USER_ID`] alone.
    /// The door refuses its every pass; `vike-trader access pass-revoke` takes it off the row.
    Local,
}

impl Issuer {
    /// The entry's tag.
    pub const fn word(self) -> &'static str {
        match self {
            Issuer::Site => "site",
            Issuer::Local => "local",
        }
    }
}

/// One entry of `config.accesshub_pass_issuers`: a PUBLIC key (not a secret, so a settings row, not `keys.db`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassKey {
    /// The id a pass's header names it by: 1 to 64 of ASCII letters, digits, `.`, `_` and `-`.
    pub kid: String,
    /// Whose key it is.
    pub issuer: Issuer,
    /// The 32 public bytes.
    pub public_key: [u8; 32],
}

impl PassKey {
    /// The entry as the row writes it: `kid:issuer:<base64url>`.
    pub fn entry(&self) -> String {
        format!("{}:{}:{}", self.kid, self.issuer.word(), URL_SAFE_NO_PAD.encode(self.public_key))
    }
}

/// **The ONE grammar of `config.accesshub_pass_issuers`**: `kid:site|local:<base64url>` entries joined by single commas,
/// no blanks; the empty row is no key (every pass refused). The settings model refuses a row by it at the write,
/// the door at its load.
///
/// # Errors
/// [`RefusalPass::IssuersEntry`] for an entry that is no key, [`RefusalPass::IssuersTwice`] for a key id named twice.
pub fn parse_pass_issuers(row: &str) -> Result<Vec<PassKey>, RefusalPass> {
    let mut keys: Vec<PassKey> = Vec::new();
    if row.is_empty() {
        return Ok(keys);
    }
    for entry in row.split(',') {
        let refused = |why| RefusalPass::IssuersEntry { entry: entry.to_string(), why };
        let [kid, issuer, key] = entry.split(':').collect::<Vec<_>>()[..] else {
            return Err(refused("not three parts joined by `:`"));
        };
        let kid_shaped = (1..=64).contains(&kid.len())
            && kid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !kid_shaped {
            return Err(refused("its id is not 1 to 64 of letters, digits, `.`, `_` and `-`"));
        }
        let issuer = match issuer {
            "site" => Issuer::Site,
            "local" => Issuer::Local,
            _ => return Err(refused("its tag is neither `site` nor `local`")),
        };
        let public_key = URL_SAFE_NO_PAD
            .decode(key)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or_else(|| refused("its key is not 32 bytes of base64url without padding"))?;
        if keys.iter().any(|k| k.kid == kid) {
            return Err(RefusalPass::IssuersTwice { kid: kid.to_string() });
        }
        keys.push(PassKey { kid: kid.to_string(), issuer, public_key });
    }
    Ok(keys)
}

/// The row [`parse_pass_issuers`] reads back as `keys`.
pub fn pass_issuers_row(keys: &[PassKey]) -> String {
    keys.iter().map(PassKey::entry).collect::<Vec<_>>().join(",")
}

/// Where a pass arrived, which bounds its life and says whether it is single use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// `/mcp`, in `Authorization: Bearer`.
    Mcp,
    /// `/v1/ws`'s first message: single use ([`ReplayLog`]).
    Ws,
    /// `/v1/device/confirm`'s body (the cloud plan's row 11.3): single use, and its two device claims required
    /// ([`DeviceClaim`]).
    DeviceConfirm,
}

/// What a device confirmation's pass names besides its user ([`Route::DeviceConfirm`]): the device key the person
/// registers and the code they read, which the door holds against the registration that code belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceClaim {
    /// The device key's id (`crate::access::DeviceKey::key_id`), the `dev` claim.
    pub dev: String,
    /// The code the person read on the page, the `user_code` claim, as signed.
    pub user_code: String,
}

/// Who a pass speaks for: what the door's session keys name in every hub handshake (row 10.4). No role: the door's
/// every session is `backtester`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// The site's user id, never a reserved one ([`crate::access::reserved_user_id`]).
    pub sub: String,
    /// The tariff whose limits the backtesthub holds the runs to (`config.tariff_limits`); `None` = no quota.
    pub tariff: Option<String>,
}

impl Caller {
    /// **Whether a request of a session opened by `session` may go on under this pass.** The same user and tariff:
    /// yes. Another user: [`RefusalPass::OtherUser`] (a 403). Another tariff: [`RefusalPass::OtherTariff`] (a 404 of
    /// the session; the client opens a new one under the new tariff, which never changes inside a session).
    ///
    /// # Errors
    /// As above.
    pub fn binds(&self, session: &Caller) -> Result<(), RefusalPass> {
        if self.sub != session.sub {
            return Err(RefusalPass::OtherUser);
        }
        if self.tariff != session.tariff {
            return Err(RefusalPass::OtherTariff);
        }
        Ok(())
    }

    /// The user and tariff the door's session keys act for: the pair the door hands `HubKeys::acting_for(user, tariff)`
    /// (`crates/vike-accesshub/src/accesshub_cli.rs`'s `session_keys`), which the handshake carries (`PersonAuth`'s
    /// `user` and `tariff`) and the backtesthub hands to row 4.6's quota (`StudyDirs::with_tariff`).
    pub fn acting_for(&self) -> (&str, Option<&str>) {
        (&self.sub, self.tariff.as_deref())
    }
}

/// A pass that passed: who it speaks for, its id and when it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    /// Who it speaks for.
    pub caller: Caller,
    /// Its `jti`: a single-use pass's identity in [`ReplayLog`].
    pub jti: String,
    /// Its `exp`, in Unix seconds.
    pub exp_s: i64,
    /// Whose key signed it.
    pub issuer: Issuer,
    /// The device it confirms: on [`Route::DeviceConfirm`] alone, `None` on every other route.
    pub device: Option<DeviceClaim>,
}

/// The pass's header: exactly these fields ([`HEADER_FIELDS`]).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    alg: String,
    kid: String,
    /// Allowed, and says nothing.
    #[serde(default, rename = "typ")]
    _typ: Option<String>,
}

/// The pass's claims: exactly these ([`CLAIMS`]).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    /// Required, and decides nothing: the KEY says who signed.
    #[serde(rename = "iss")]
    _iss: String,
    aud: String,
    sub: String,
    #[serde(default)]
    tariff: Option<String>,
    iat: i64,
    #[serde(default)]
    nbf: Option<i64>,
    exp: i64,
    jti: String,
    /// [`Route::DeviceConfirm`]'s alone: every other route refuses the field before this struct is read.
    #[serde(default)]
    dev: Option<String>,
    /// Likewise.
    #[serde(default)]
    user_code: Option<String>,
}

/// One base64url part of a pass, decoded.
fn part(text: &str) -> Result<Vec<u8>, RefusalPass> {
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| RefusalPass::Malformed { why: "a part is not base64url" })
}

/// A part's JSON object, refused by its first field outside `allowed` (`unknown`), then read as `T`: so a `role`
/// claim is named by its own id, and a duplicate or mistyped field is malformed.
fn object<T: for<'de> Deserialize<'de>>(
    bytes: &[u8],
    allowed: &[&str],
    unknown: fn(String) -> RefusalPass,
) -> Result<T, RefusalPass> {
    let fields: Map<String, Value> = serde_json::from_slice(bytes)
        .map_err(|_| RefusalPass::Malformed { why: "a part is not a JSON object" })?;
    if let Some(field) = fields.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(unknown(field.clone()));
    }
    serde_json::from_slice(bytes).map_err(|_| RefusalPass::Malformed {
        why: "a field is missing, named twice or of the wrong type",
    })
}

/// A `jti`: 1 to 128 visible ASCII characters (a UUID, a hex id).
fn valid_jti(jti: &str) -> bool {
    (1..=128).contains(&jti.len()) && jti.bytes().all(|b| b.is_ascii_graphic())
}

/// The longest life a (site) pass may have on `route`, in seconds.
const fn max_life(route: Route) -> i64 {
    match route {
        Route::Ws | Route::DeviceConfirm => WS_LIFETIME_S,
        Route::Mcp => SITE_MCP_LIFETIME_S,
    }
}

/// **The door's judge of a pass**: its keys (`config.accesshub_pass_issuers`) and its audience
/// (`config.accesshub_public_url`). The default judges every pass refused.
#[derive(Debug, Clone, Default)]
pub struct Judge {
    keys: Vec<PassKey>,
    audience: Option<String>,
}

impl Judge {
    /// A judge over the door's two rows, already read (a library reads no settings: the door's root does).
    pub fn new(keys: Vec<PassKey>, audience: Option<String>) -> Judge {
        Judge { keys, audience }
    }

    /// Whether it holds a key a pass could be signed with: a public door does not start without one.
    pub fn has_keys(&self) -> bool {
        !self.keys.is_empty()
    }

    /// **The check** (the module doc's rules, in that order) of `pass` arriving on `route` at `now_s`.
    ///
    /// # Errors
    /// The [`RefusalPass`] of the first rule it breaks.
    pub fn check(&self, pass: &str, route: Route, now_s: i64) -> Result<Pass, RefusalPass> {
        if pass.len() > MAX_PASS_BYTES {
            return Err(RefusalPass::TooLong { bytes: pass.len() });
        }
        let [head, body, sig] = pass.split('.').collect::<Vec<_>>()[..] else {
            return Err(RefusalPass::Malformed { why: "not three parts joined by `.`" });
        };
        let header: Header =
            object(&part(head)?, &HEADER_FIELDS, |field| RefusalPass::HeaderField { field })?;
        if header.alg != ALG {
            return Err(RefusalPass::Alg { alg: header.alg });
        }
        let key = self
            .keys
            .iter()
            .find(|k| k.kid == header.kid)
            .ok_or(RefusalPass::UnknownKey { kid: header.kid })?;
        let signed = &pass[..head.len() + 1 + body.len()];
        UnparsedPublicKey::new(&ED25519, &key.public_key)
            .verify(signed.as_bytes(), &part(sig)?)
            .map_err(|_| RefusalPass::Signature)?;
        // Only a signed body is parsed further: what an unsigned one says is never acted on.
        let allowed: &[&str] = if route == Route::DeviceConfirm { &DEVICE_CLAIMS } else { &CLAIMS };
        let claims: Claims =
            object(&part(body)?, allowed, |field| RefusalPass::UnknownField { field })?;
        if self.audience.as_deref() != Some(claims.aud.as_str()) {
            return Err(RefusalPass::Audience);
        }
        if !valid_user_id(&claims.sub) {
            return Err(RefusalPass::Subject);
        }
        if claims.tariff.as_deref().is_some_and(|t| !valid_name(t)) {
            return Err(RefusalPass::Tariff);
        }
        if !valid_jti(&claims.jti) {
            return Err(RefusalPass::Malformed {
                why: "its jti is not 1 to 128 visible characters",
            });
        }
        // No pass names the install's own user, in any spelling (`Local` is `local`'s home on a case-insensitive
        // filesystem); a local key signed for it alone, so the door takes none of its passes (the owner's ruling of
        // 2026-12-13).
        match key.issuer {
            Issuer::Local => return Err(RefusalPass::LocalSignsUser),
            Issuer::Site if reserved_user_id(&claims.sub) => {
                return Err(RefusalPass::SiteSignsLocal);
            }
            Issuer::Site => {}
        }
        let limit = max_life(route);
        if claims.iat > now_s + CLOCK_SKEW_S {
            return Err(RefusalPass::FromFuture);
        }
        if claims.nbf.is_some_and(|nbf| nbf > now_s + CLOCK_SKEW_S) {
            return Err(RefusalPass::NotYet);
        }
        if claims.exp <= now_s - CLOCK_SKEW_S {
            return Err(RefusalPass::Expired);
        }
        let seconds = claims.exp - claims.iat;
        if seconds <= 0 {
            return Err(RefusalPass::Malformed { why: "its exp is not after its iat" });
        }
        if seconds > limit {
            return Err(RefusalPass::Lifetime { seconds, limit });
        }
        let device = match (route, claims.dev, claims.user_code) {
            (Route::DeviceConfirm, Some(dev), Some(user_code))
                if valid_jti(&dev) && valid_jti(&user_code) =>
            {
                Some(DeviceClaim { dev, user_code })
            }
            (Route::DeviceConfirm, ..) => return Err(RefusalPass::DeviceClaim),
            _ => None,
        };
        Ok(Pass {
            caller: Caller { sub: claims.sub, tariff: claims.tariff },
            jti: claims.jti,
            exp_s: claims.exp,
            issuer: key.issuer,
            device,
        })
    }

    /// `/mcp`'s pass: the `Authorization` header's value, `Bearer <pass>` (the scheme in any case).
    ///
    /// # Errors
    /// [`RefusalPass::Missing`] with no header, another scheme or no pass after it; else [`Judge::check`]'s.
    pub fn bearer(&self, authorization: Option<&str>, now_s: i64) -> Result<Pass, RefusalPass> {
        let pass = authorization
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, pass)| pass.trim())
            .filter(|pass| !pass.is_empty())
            .ok_or(RefusalPass::Missing)?;
        self.check(pass, Route::Mcp, now_s)
    }
}

/// **A path as a log may hold it**: `/mcp/<pass>…` becomes `/mcp/<pass>` (the pass and anything after it gone);
/// every other path is itself. The door logs no path but through this.
pub fn redacted_path(path: &str) -> Cow<'_, str> {
    match path.strip_prefix(MCP_PATH).and_then(|rest| rest.strip_prefix('/')) {
        Some(rest) if !rest.is_empty() => Cow::Owned(format!("{MCP_PATH}/<pass>")),
        _ => Cow::Borrowed(path),
    }
}

/// **A 401's `WWW-Authenticate` value**: `Bearer`, and with a public URL the metadata's address, from which claude.ai
/// starts the site's OAuth.
pub fn challenge(public_url: Option<&str>) -> String {
    match public_url {
        Some(url) => format!(
            "Bearer resource_metadata=\"{}{RESOURCE_METADATA_PATH}\"",
            url.trim_end_matches('/')
        ),
        None => "Bearer".to_string(),
    }
}

/// **The OAuth protected-resource metadata** (RFC 9728) of the resource `public_url` + `suffix` (`""` at
/// [`RESOURCE_METADATA_PATH`], `"/mcp"` at its `/mcp` form): its authorization server is `config.accesshub_auth_server`.
/// `None` (a 404) without either row: an own install serves none.
pub fn resource_metadata(
    public_url: Option<&str>,
    auth_server: Option<&str>,
    suffix: &str,
) -> Option<String> {
    let (url, auth_server) = (public_url?, auth_server?);
    let document = json!({
        "resource": format!("{}{suffix}", url.trim_end_matches('/')),
        "authorization_servers": [auth_server],
        "bearer_methods_supported": ["header"],
    });
    Some(document.to_string())
}

/// **The single-use log of `/v1/ws`**: each pass's `jti` kept until its `exp` (plus the skew), at most
/// [`REPLAY_LOG_MAX`]. In memory: after a restart of the door the window of a replay is one pass's life, at most
/// [`WS_LIFETIME_S`].
#[derive(Debug, Default)]
pub struct ReplayLog {
    seen: Mutex<HashMap<String, i64>>,
}

impl ReplayLog {
    /// Admit `pass` once: a `jti` seen before is [`RefusalPass::Replayed`]; a full log, its spent entries dropped,
    /// [`RefusalPass::ReplayFull`] (ask again shortly).
    ///
    /// # Errors
    /// As above.
    pub fn admit(&self, pass: &Pass, now_s: i64) -> Result<(), RefusalPass> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.contains_key(&pass.jti) {
            return Err(RefusalPass::Replayed);
        }
        if seen.len() >= REPLAY_LOG_MAX {
            seen.retain(|_, exp_s| *exp_s > now_s - CLOCK_SKEW_S);
        }
        if seen.len() >= REPLAY_LOG_MAX {
            return Err(RefusalPass::ReplayFull);
        }
        seen.insert(pass.jti.clone(), pass.exp_s);
        Ok(())
    }
}

/// What [`LiveJudge`] asks before each check: did the settings store commit since it last asked? The door's root
/// answers it with `vike_secrets::StoreWatch::changed` (an error answered `true`).
pub type StoreChanged = Box<dyn FnMut() -> bool + Send>;
/// What [`LiveJudge`] rebuilds the judge with: the door's root reads the three rows again; `None` (the store could
/// not be read, or a row is refused) judges every pass refused until a read succeeds.
pub type JudgeLoad = Box<dyn FnMut() -> Option<Judge> + Send>;

/// **The judge as the settings store holds it NOW**: rebuilt when the store commits, so a pass whose key left
/// `config.accesshub_pass_issuers` (`vike-trader access pass-revoke`) is refused from the door's next request, with no
/// restart. A failed rebuild fails CLOSED and is tried again at the next request.
pub struct LiveJudge {
    live: Mutex<Live>,
}

struct Live {
    changed: StoreChanged,
    load: JudgeLoad,
    judge: Arc<Judge>,
    stale: bool,
}

impl LiveJudge {
    /// The judge `load` builds now, then rebuilt whenever `changed` says the store committed.
    pub fn new(changed: StoreChanged, mut load: JudgeLoad) -> LiveJudge {
        let loaded = load();
        let stale = loaded.is_none();
        let judge = Arc::new(loaded.unwrap_or_default());
        LiveJudge { live: Mutex::new(Live { changed, load, judge, stale }) }
    }

    /// The judge to check this request with.
    pub fn current(&self) -> Arc<Judge> {
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = (live.changed)();
        if live.stale || changed {
            let loaded = (live.load)();
            live.stale = loaded.is_none();
            live.judge = Arc::new(loaded.unwrap_or_default());
        }
        Arc::clone(&live.judge)
    }
}

impl std::fmt::Debug for LiveJudge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveJudge")
    }
}

#[cfg(test)]
#[path = "pass_tests.rs"]
mod pass_tests;
