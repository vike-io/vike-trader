//! The SHARED node-auth primitive: an HMAC-SHA256 nonce-challenge handshake, generalized over its
//! DOMAIN SEPARATOR so both localhost services (`vike-datahub` and the `vike-tradehub` node) sign
//! with one implementation and two disjoint preimages.
//!
//! `docs/decisions/0025-datahub-remote-posture.md` fixed the shape of the borrow: *"One scheme, not
//! two … the borrow is the module generalized over its domain constant, not a second
//! implementation."* Two copies of a constant-time compare are exactly the duplication that drifts
//! silently. Why the module lives in this crate rather than in either client is [`crate`]'s doc.
//! `hmac`/`sha2` are the EXACT crates `crates/vike-bridge-core/src/signer.rs` already links (the
//! workspace `deny.toml` bans a second crypto stack).
//!
//! # The signed message
//!
//! [`sign`] and [`verify`] agree on ONE domain-separated message layout so the mac binds every
//! security-relevant field of the handshake — a wrong key, a wrong scope, a bumped protocol
//! version, a REPLAYED nonce, **or a tag minted for the other service** all change the bytes that
//! get HMAC'd and therefore fail verification:
//!
//! ```text
//! msg = domain.as_bytes()                  (the NUL-terminated per-service separator)
//!     ++ proto_version.to_be_bytes()       (4 bytes, big-endian u32)
//!     ++ [scope_tag(scope)]                (1 byte: Read=0x00, Write=0x01, Account=0x02, Trade=0x03)
//!     ++ nonce                             (32 bytes, the per-connection challenge)
//! mac = HMAC-SHA256(key, msg)              (32-byte tag)
//! ```
//!
//! The domain separator makes this preimage disjoint from every OTHER HMAC the workspace signs
//! (the venue request signers in `vike-bridge-core`) **and from every other hub's**:
//! [`DATAHUB_DOMAIN`], [`BACKTESTHUB_DOMAIN`] and `vike_tradehub_client::auth::DOMAIN` differ, so a
//! `Write` mac (or a device's signature) captured off one hub cannot be replayed at another that holds
//! the same key (`domain_separators_are_disjoint`). The scope byte binds capability INTO the signature, and
//! each scope signs under its OWN key, so a read-scope key can never yield a valid `Write` mac.
//! The nonce binds the tag to ONE connection: a mac captured off connection A fails against B.
//!
//! # The key FINGERPRINT — [`key_fingerprint`], and what it is NOT
//!
//! [`HubKeys::key_id`] answers *"which configured key authenticated"* with a stable, non-secret,
//! non-reversible string (`nk-<16 hex chars>`), so an audit record
//! (`vike_change_journal::ChangeActor::Wire`'s `key_id`) can name the credential without
//! carrying it — there are no human accounts, so the key is the honest answer to "who". It is
//! the SAME [`sign`] call over its OWN domain [`KEY_ID_DOMAIN`], with every other input pinned to
//! a constant, truncated to [`KEY_ID_TAG_BYTES`] and hex-encoded:
//!
//! ```text
//! id = "nk-" ++ hex(sign(KEY_ID_DOMAIN, key, [0u8; 32], KEY_ID_VERSION, KEY_ID_SCOPE)[..8])
//! ```
//!
//! ⚠ **[`KEY_ID_DOMAIN`] is not an `-auth` domain and must never become one.** A fingerprint that
//! were also a valid auth tag would be a credential leak, so the separator is disjoint from both
//! protocol domains and from every venue signer's preimage — and, structurally, a presented tag
//! must match the connection's FRESH nonce while this one is pinned to all-zero forever.
//! `a_fingerprint_can_never_be_replayed_as_an_auth_tag` is what says so.
//!
//! ⚠ **The nonce and the version are pinned, and pinning them is the whole stability property.**
//! Signing the live `proto_version` would change every id on a protocol bump; signing a real nonce
//! would change it per connection.
//!
//! ⚠ **The id is a pure function of the KEY BYTES — the scope is deliberately NOT folded in**, so
//! one key has one id wherever it is configured. That makes key REUSE visible: two scopes handed the
//! same bytes have destroyed the property [`HubKeys`] exists for, nothing else in this workspace
//! checks for it, and two matching ids in a ledger is the one place it would show.
//!
//! ⚠ **This is NOT a password KDF.** HMAC over a public fixed message costs an attacker one hash
//! per guess, which is exactly what the PLAINTEXT handshake already offers a passive observer
//! (every field of its preimage but the key is on the wire), so the fingerprint widens no attack
//! the wire does not, and an iterated construction was rejected as hardening it past the
//! handshake's own protection. What it widens is the AUDIENCE (a backup or log shipper reading the
//! ledger), tolerable because the ledger and the plaintext hub-key store share a settings tree.
//! **What would reopen this:** shipping the change journal off the box while the hub-key store
//! stays on it.
//!
//! # What this does NOT buy
//!
//! The handshake is PLAINTEXT and authenticates the CONNECTION, not each frame. Confidentiality and
//! integrity still come from the tunnel (or a VPN) in front of it — 0025's "honest limits of B".
//! This is scoped AUTHORIZATION behind that barrier, never a replacement for it.

use std::collections::HashMap;

use hmac::{Hmac, KeyInit, Mac};

use crate::access::{AccessList, DeviceKey};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// The capability ceiling a client authenticates under. The scope is bound INTO the signed auth
/// message (see [`sign`]) and each scope signs under its OWN key ([`HubKeys`]), so a client
/// holding only the read-scope key (the credential store still names it the `observe` key) can
/// never forge a [`Scope::Write`] mac — capability is cryptographic, not a claim the server has to
/// trust.
///
/// ⚠ Defined HERE and named at this path by both hub protocols and every consumer (neither
/// `vike_datahub_client` nor `vike_tradehub_client` re-exports it): [`sign`]/[`verify`] fold the
/// scope TAG into the message, and two `Scope` enums would be two tag tables.
///
/// ⚠ **THE VARIANT NAMES ARE THE WIRE — there are TWO encodings here and only one of them is the
/// byte.** `scope_tag` folds a stable byte (`0x00`/`0x01`/`0x02`/`0x03`) into the signed preimage, but
/// `HandshakeFrame::Auth` carries this type through the derived serde impl, so the VARIANT NAME travels
/// as a string on the frame itself. A rename is therefore a HARD protocol change — the 2026-09-20
/// `Observe`/`Control`/`Admin` → `Read`/`Write`/`Account` rename added no `#[serde(alias)]` (*a
/// symbol has ONE name*), so a client and a node across it fail at the handshake: **both sides
/// update together.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    /// Read-only. On the tradehub: snapshots and subscriptions. On the datahub: the history
    /// and catalog READ verbs — and NOT the backtest verbs, which compile client-supplied Rhai (see
    /// `crates/vike-datahub-client/src/proto/verbs.rs`'s `required_scope`, which is the authority for that
    /// split).
    Read,
    /// Read-write: everything [`Scope::Read`] can do, plus the state-changing and code-executing
    /// verbs.
    Write,
    /// **KEY MATERIAL and the filing around it** — the tradehub's account verbs
    /// (`docs/decisions/0065-accounts-are-managed-and-the-barrier-is-declared.md` §3c part 2).
    ///
    /// ⚠ **It is not a superset of [`Scope::Write`] and must never become one.** The two are
    /// different GRANTS rather than two rungs of one ladder: a [`Scope::Write`] peer can already
    /// place real orders, flatten the book and mount a Rhai script into the live-trading core, and
    /// what it cannot do is reach key material. 0065's reason 4: *"the key every desktop carries to
    /// place orders is NOT the key that writes key material"*; collapsing the two is that record's
    /// own named reopener.
    ///
    /// ⚠ **The DATAHUB never grants it**, and that is structural rather than a check: no datahub
    /// path calls [`HubKeys::with_admin`], so this key stays EMPTY, [`HubKeys::has`] answers `false`
    /// and its handshake refuses the scope before consulting a key.
    Account,
    /// **ORDER and STRATEGY-LANE traffic** (wave 2 of `vike-gatewayhub`): on the gatewayhub the trade
    /// surface (a lease per `(client, account)`, submits, cancels, reconcile); on the datahub only the
    /// strategy lane's `StrategyOpen` / `StratUpdate`. It signs under its OWN key
    /// (`VIKE_GATEWAYHUB_TRADE_KEY` / `VIKE_DATAHUB_TRADE_KEY`), held by the tradehub as a client.
    ///
    /// ⚠ **It is not a superset of [`Scope::Write`] or of [`Scope::Read`], and must never become
    /// one.** A `Trade` peer reaches the trade surface and NOTHING else on the service that verifies
    /// it: not the credentialed fetch, not a history walk, not a backfill, and not key material
    /// ([`Scope::Account`] stays a different grant). The converse holds too: a [`Scope::Write`] key
    /// places no order through the gatewayhub. The scope byte is inside the signed preimage, so a
    /// `Trade` mac cannot satisfy a `Write` challenge (or the reverse) even when two keys hold the
    /// same bytes.
    ///
    /// ⚠ **A service grants it only when it holds the key**: [`HubKeys::new`] and the datahub /
    /// tradehub constructors leave this key EMPTY, [`HubKeys::with_trade`] is the one door, and
    /// [`HubKeys::has`] answering `false` refuses the scope before any key is consulted.
    Trade,
}

impl Scope {
    /// The scope as a lowercase word — `observe` / `control` / `admin` / `trade`, the names an operator reads
    /// in an auth-denied error and in `vike-trader node ping --json`. A match rather than `{scope:?}`:
    /// the `Debug` rendering of a wire enum is not a promised string, and a script reads this one.
    /// The ONE spelling — callers do not carry a private copy of this `match`.
    pub const fn name(self) -> &'static str {
        match self {
            Scope::Read => "observe",
            Scope::Write => "control",
            Scope::Account => "admin",
            Scope::Trade => "trade",
        }
    }
}

/// The scope a VERB requires — the other half of [`Scope`], which a CONNECTION holds. Each hub client
/// maps its own verbs onto these in its exhaustive `required_scope` table (the datahub client's, which
/// the backtesthub enforces too, and the gatewayhub client's), and [`scope_admits`] is the one rule
/// every server applies before any verb's code runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerbScope {
    /// Servable by a connection authenticated under [`Scope::Read`] or [`Scope::Write`].
    Read,
    /// Servable ONLY by a connection authenticated under [`Scope::Write`].
    Write,
    /// Servable ONLY by a connection authenticated under [`Scope::Trade`]: the gatewayhub's trade surface
    /// (a lease per `(client, account)`, submits, cancels, reconcile, the arming and preflight queries
    /// that read the daemon's account table, and the key-material writes the tradehub forwards) and the datahub's
    /// strategy lane (`StrategyOpen`, whose
    /// subscriptions then travel in-band as the tube's `Sub` / `Unsubscribe`), and nothing else. The scope was
    /// declared before those verbs so that no `_` arm decides who may send an order or open the lane.
    Trade,
}

/// Whether a connection authenticated under `authed` may be served a verb that requires `needed` —
/// the ONE answer both hub daemons (and the backtesthub) enforce.
///
/// A handshake frame is not a verb and has no row here: it is how a connection GETS a scope, and a SECOND
/// `Hello`/`Auth` on an established connection is refused before any verb decodes
/// (`crate::handshake::already_authenticated`; a scope that can be re-negotiated after the fact is not a ceiling).
///
/// ⚠ **[`Scope::Account`] admits NOTHING here, deliberately.** It is the TRADEHUB node's scope
/// (`docs/decisions/0065-accounts-are-managed-and-the-barrier-is-declared.md` §3c part 2); a server
/// that holds no key for it refuses the scope at its handshake before any verb. Listing it beside
/// `Write` would grant the backtest verbs and the gatewayhub's credentialed fetch to a capability that
/// cannot be authenticated there — the enum's own *not a superset*.
///
/// ⚠ **[`Scope::Trade`] is not a superset either, in BOTH directions**: it admits
/// [`VerbScope::Trade`] and nothing else (not a read, not the credentialed fetch, not a window fetch),
/// and neither [`Scope::Read`] nor [`Scope::Write`] admits [`VerbScope::Trade`] — a control key places
/// no order through the gatewayhub and cannot open the datahub's strategy lane.
pub fn scope_admits(authed: Scope, needed: VerbScope) -> bool {
    match needed {
        VerbScope::Read => matches!(authed, Scope::Read | Scope::Write),
        VerbScope::Write => matches!(authed, Scope::Write),
        VerbScope::Trade => matches!(authed, Scope::Trade),
    }
}

/// A service's domain separator — the NUL-terminated byte string prefixed to every message it
/// signs. A newtype rather than a bare `&[u8]` so the parameter cannot be confused for the key or
/// the mac at a call site, and so the ONE property that matters — two services never share one —
/// is attached to a named type.
///
/// Each service declares its own next to the protocol it belongs to: the two data-plane hubs'
/// ([`DATAHUB_DOMAIN`], [`BACKTESTHUB_DOMAIN`]) here, beside their shared client half (`crate::conn`),
/// `vike_tradehub_client::auth::DOMAIN` there. Nothing in this module picks a default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Domain(&'static [u8]);

impl Domain {
    /// Declare a service's separator. `const` so each protocol's is a compile-time constant beside
    /// its own wire schema.
    ///
    /// ⚠ The convention is `b"vike-<service>-auth\0"` — NUL-terminated so no separator can be a
    /// PREFIX of another (`b"vike-datahub-auth-v2"` would otherwise extend `b"vike-datahub-auth"`).
    pub const fn new(bytes: &'static [u8]) -> Self {
        Domain(bytes)
    }

    /// The raw separator bytes, as folded into the signed message.
    pub const fn as_bytes(&self) -> &'static [u8] {
        self.0
    }
}

/// The `vike-datahub` data-service separator (18 bytes, NUL-terminated) — datahub's OWN, disjoint
/// from the tradehub's and the backtesthub's, so a tag signed for one surface can never be replayed
/// against another (0025).
pub const DATAHUB_DOMAIN: Domain = Domain::new(b"vike-datahub-auth\0");

/// The `vike-backtesthub` compute-service separator (22 bytes, NUL-terminated) — the backtesthub's
/// OWN, since decision 0288's amendment of 2026-11-16. It shared [`DATAHUB_DOMAIN`] and the protocol
/// version until then, so a client lured to a listener squatting one hub's port could be made to
/// sign a nonce relayed from the other, and that login was accepted there. Each hub verifies under its
/// own separator now, and a signature made for one is refused by every other.
pub const BACKTESTHUB_DOMAIN: Domain = Domain::new(b"vike-backtesthub-auth\0");

/// Advertised when a data-plane hub is KEYED: it holds at least one [`HubKeys`] scope key and therefore
/// REQUIRES an `Auth` before it answers any other verb (`docs/decisions/0025-datahub-remote-posture.md`).
/// Negotiated per decision 0112, and backward-compatible both ways:
///
/// - **Key-LESS server (the default).** No string, and `Welcome.nonce` is `None`, so its handshake
///   bytes are IDENTICAL to the pre-auth protocol and every existing client works unchanged.
///   A SERVED hub is never key-less since decision 0288 item 8: it always holds the access list.
/// - **Keyed server, old client.** The client ignores the unknown string and the `nonce` field,
///   sends a normal verb, and gets a clean refusal naming what is missing.
/// - **Keyed server, new client.** `crate::conn::HubConnection::connect_authed` signs the nonce; the plain
///   `connect` fails at the handshake with an actionable message instead of at the first verb with a
///   confusing one.
pub const FEATURE_AUTH: &str = "auth";

/// The datahub's STRATEGY-LANE key name ([`Scope::Trade`] on the datahub): the key the tradehub holds
/// to open the lane, a daemon key of decision 0164's class that no person holds (decision 0288 item 8).
/// The datahub arms it with [`HubKeys::with_trade`]; [`HubKeys::from_vars_named`] never reads it.
///
/// ⚠ **`concat!`-split, and a second spelling of `vike_venues::credential_keys::PLATFORM_KEYS[9]`:**
/// `crates/vike-trader/tests/cli_verbs/node_cli.rs` holds the two equal by index. The split keeps the settings
/// registry's literal harvest from reading a whole env-shaped literal in this crate as a READ of the
/// variable, which nothing here performs (the datahub reads it, in its own crate, when it serves
/// the lane).
pub const DATAHUB_TRADE_KEY_ENV: &str = concat!("VIKE", "_DATAHUB_TRADE_KEY");

/// The separator [`key_fingerprint`] signs under — **IDENTIFICATION, never authentication.**
///
/// ⚠ It deliberately breaks [`Domain::new`]'s `b"vike-<service>-auth\0"` convention: it names no
/// service and ends in `-key-id`, so it can never be mistaken for (or grown into) a protocol
/// separator. Still NUL-terminated, for the prefix reason [`Domain::new`] gives.
pub const KEY_ID_DOMAIN: Domain = Domain::new(b"vike-node-key-id\0");

/// The FINGERPRINT SCHEME's version, folded in as [`sign`]'s `proto_version`.
///
/// ⚠ **Never the live `PROTO_VERSION`**: a wire-protocol bump must not re-mint every operator's key
/// id. Bump this only to deliberately invalidate every previously-recorded id.
const KEY_ID_VERSION: u32 = 1;

/// The pinned nonce. All-zero, because the id must not vary per connection.
const KEY_ID_NONCE: [u8; 32] = [0u8; 32];

/// The pinned scope tag. **Arbitrary and immaterial**: the id is a pure function of the key bytes
/// and [`KEY_ID_DOMAIN`] already separates this preimage from every auth message; it exists only
/// because [`sign`] is reused verbatim.
const KEY_ID_SCOPE: Scope = Scope::Read;

/// How many bytes of the 32-byte tag survive into the id: **8**, rendered as 16 hex characters.
///
/// Not a security parameter: the id lands in log lines and journal cells a human reads, a
/// truncated tag does not have the SHAPE of a mac, and 64 bits distinguishes a node's few keys by
/// an enormous margin.
pub const KEY_ID_TAG_BYTES: usize = 8;

/// Every key id starts with this, so a bare string in a ledger is self-describing.
pub const KEY_ID_PREFIX: &str = "nk-";

/// The 1-byte scope tag folded into the signed message. Distinct per scope so capability is bound
/// into the signature, not merely asserted alongside it.
fn scope_tag(scope: Scope) -> u8 {
    match scope {
        Scope::Read => 0x00,
        Scope::Write => 0x01,
        // ⚠ A THIRD tag inside the SIGNED preimage, which is what makes this a cryptographic
        // capability rather than a claim: a `Write` mac cannot satisfy an `Account` challenge even
        // when both scopes hold the same key bytes. It needs no `NODE_PROTO_VERSION` bump — the
        // version is folded into the same preimage, so a bump would break the handshake against
        // every running node, and the scope byte carries this capability on its own.
        Scope::Account => 0x02,
        // ⚠ The fourth tag, for the same reason: a `Trade` mac cannot satisfy a `Write` or an
        // `Account` challenge (nor the reverse) even when the key bytes are equal. Not a
        // `PROTO_VERSION` bump either: the scope byte carries the capability on its own.
        Scope::Trade => 0x03,
    }
}

/// Build the exact domain-separated challenge message [`sign`]/[`verify`] both HMAC over. Kept
/// private and shared so the two sides can never drift.
pub(crate) fn message(
    domain: Domain,
    nonce: &[u8; 32],
    proto_version: u32,
    scope: Scope,
) -> Vec<u8> {
    let mut msg = Vec::with_capacity(domain.as_bytes().len() + 4 + 1 + 32);
    msg.extend_from_slice(domain.as_bytes());
    msg.extend_from_slice(&proto_version.to_be_bytes());
    msg.push(scope_tag(scope));
    msg.extend_from_slice(nonce);
    msg
}

/// Compute the HMAC-SHA256 tag a client presents in its protocol's `Auth` request, binding the
/// service `domain`, the per-connection `nonce`, the `proto_version`, and the `scope` under `key`.
/// `key` is the scope's hub key (see [`HubKeys::key_for`]). Returns the 32-byte tag.
pub fn sign(
    domain: Domain,
    key: &[u8],
    nonce: &[u8; 32],
    proto_version: u32,
    scope: Scope,
) -> Vec<u8> {
    // HMAC accepts a key of any length (it internally pads/hashes), so this never fails.
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(&message(domain, nonce, proto_version, scope));
    mac.finalize().into_bytes().to_vec()
}

/// Constant-time verify a client-presented `mac` against the server-held `key` for `scope`, over the
/// connection's `nonce`, `proto_version` and service `domain`. Returns `true` iff the mac is valid.
/// Uses the [`Mac`] trait's `verify_slice`, which is constant-time — NEVER a byte-wise `==` — so a
/// near-miss forgery leaks no timing signal (and no `subtle` dependency is needed). A wrong key,
/// wrong scope, bumped version, replayed/foreign nonce, or a tag minted under the OTHER service's
/// domain all fail here.
pub fn verify(
    domain: Domain,
    key: &[u8],
    nonce: &[u8; 32],
    proto_version: u32,
    scope: Scope,
    mac: &[u8],
) -> bool {
    let mut h = HmacSha256::new_from_slice(key).expect("hmac accepts any key length");
    h.update(&message(domain, nonce, proto_version, scope));
    h.verify_slice(mac).is_ok()
}

/// 32 fresh random bytes for ONE connection's auth challenge — what makes a captured handshake
/// transcript unreplayable against a later connection.
///
/// ⚠ **It lives here, below the servers, because that placement is forced:**
/// `vike_backtesthub::backtesthub_server` is one of its callers, and
/// `crates/vike-ops/tests/architecture/clock_pin/ratchet.rs`'s `no_scoped_crate_declares_an_rng_dependency`
/// forbids the DETERMINISM-CRITICAL `vike-backtest` from naming an RNG at all. `rand`'s OS-backed
/// default generator, the same call `vike_tradehub::server::handshake`'s own `fresh_nonce` makes.
pub fn fresh_nonce() -> [u8; 32] {
    use rand::Rng; // rand 0.10 core trait — provides `fill_bytes` (formerly `RngCore` in rand 0.8)
    let mut nonce = [0u8; 32];
    rand::rng().fill_bytes(&mut nonce);
    nonce
}

/// The stable, non-secret, non-reversible id for one raw key — `nk-` plus [`KEY_ID_TAG_BYTES`]
/// hex-encoded bytes of [`sign`]'s tag under [`KEY_ID_DOMAIN`].
///
/// Safe to log, to journal and to print: recovering `key` from the result means inverting
/// HMAC-SHA256 (the module doc states the one residual: this is not a password KDF). Same key ⇒
/// same id, in this process and the next; different keys ⇒ different ids.
///
/// ⚠ An EMPTY key is not identified — [`HubKeys::key_id`] is the form every caller should reach
/// for. This free function is the seam for a caller that holds raw bytes and no `HubKeys`; what an
/// absent key means belongs on the carrier.
pub fn key_fingerprint(key: &[u8]) -> String {
    let tag = sign(KEY_ID_DOMAIN, key, &KEY_ID_NONCE, KEY_ID_VERSION, KEY_ID_SCOPE);
    let mut out = String::with_capacity(KEY_ID_PREFIX.len() + KEY_ID_TAG_BYTES * 2);
    out.push_str(KEY_ID_PREFIX);
    out.push_str(&vike_utility::hex::hex_lower(&tag[..KEY_ID_TAG_BYTES]));
    out
}

/// A node's per-scope signing keys, loaded from the credential store. Each scope signs under its
/// OWN key so a read-scope (`observe`-named) credential can never forge a [`Scope::Write`] mac.
/// An EMPTY key means that capability is ABSENT (the credential-is-the-gate idiom):
/// [`HubKeys::has`] answers `false` and the node does not offer the scope (the empty key itself
/// guards nothing — see [`HubKeys::key_for`]).
///
/// HARD: the raw key bytes never reach `Debug`/`Display`/any log line — the manual
/// [`std::fmt::Debug`] impl below shows only presence (mirrors
/// `vike_secrets::credentials::Credentials`).
///
/// The type is SERVICE-AGNOSTIC: which key NAMES fill it is each daemon's own decision (the
/// gatewayhub's keys, the datahub's strategy lane; no person holds a shared key since decision 0288),
/// and which DOMAIN the keys sign under is a [`sign`]/[`verify`] argument, which is why the domain is
/// not optional at the signing site.
#[derive(Clone)]
pub struct HubKeys {
    observe: Vec<u8>,
    control: Vec<u8>,
    /// [`Scope::Account`]'s key. EMPTY unless a caller used [`HubKeys::with_admin`], which is what
    /// makes the datahub's refusal of that scope structural rather than a check.
    admin: Vec<u8>,
    /// [`Scope::Trade`]'s key. EMPTY unless a caller used [`HubKeys::with_trade`], so every other
    /// constructor produces keys whose trade capability is absent.
    trade: Vec<u8>,
    /// A CLIENT's own device key ([`HubKeys::with_device`]): with it, a dial to a hub that advertises
    /// [`crate::access::FEATURE_PERSON_AUTH`] signs `PersonAuth` instead of an HMAC `Auth`.
    device: Option<DeviceKey>,
    /// A SERVER's access list ([`HubKeys::with_access`]): with it, the hub advertises
    /// [`crate::access::FEATURE_PERSON_AUTH`] and admits a device by [`crate::access::verify_person`].
    access: Option<AccessList>,
    /// The user and the tariff a DOOR's connection works for ([`HubKeys::acting_for`]), named in its `PersonAuth`.
    /// Boxed: only the door sets it, and every desktop dial carries these keys inline (one pointer, not 48 bytes).
    acting: Option<Box<(String, Option<String>)>>,
    /// The dial slots a client shares with every other session of its process ([`HubKeys::with_dial_slots`]).
    slots: Option<std::sync::Arc<crate::slots::DialSlots>>,
}

impl HubKeys {
    /// Construct from raw key bytes (an empty `Vec` = that capability absent). The keys are the
    /// UTF-8 bytes of the credential-store values [`HubKeys::from_vars_named`] reads.
    pub fn new(observe: Vec<u8>, control: Vec<u8>) -> Self {
        HubKeys {
            observe,
            control,
            admin: Vec::new(),
            trade: Vec::new(),
            device: None,
            access: None,
            acting: None,
            slots: None,
        }
    }

    /// …and THIS device's key, for a CLIENT (decision 0288): it signs `PersonAuth` where the hub advertises
    /// `person-auth`. A person's client holds no shared scope key ([`HubKeys::of_device`]).
    #[must_use]
    pub fn with_device(mut self, device: DeviceKey) -> Self {
        self.device = Some(device);
        self
    }

    /// The keys of a client that signs with its device key ALONE (decision 0288 item 8): no shared scope key.
    #[must_use]
    pub fn of_device(device: DeviceKey) -> Self {
        HubKeys::new(Vec::new(), Vec::new()).with_device(device)
    }

    /// …and the access list, for a SERVER (decision 0288): every serve path that carries the keys carries the list,
    /// so no serve signature names it.
    #[must_use]
    pub fn with_access(mut self, access: AccessList) -> Self {
        self.access = Some(access);
        self
    }

    /// The device key a client signs `PersonAuth` with, when it holds one.
    pub fn device(&self) -> Option<&DeviceKey> {
        self.device.as_ref()
    }

    /// …and the user (and the tariff) every connection of these keys works for: the research cloud's DOOR, one set of
    /// keys per session (the cloud plan's row 10.4). Its `PersonAuth` names them (`crate::handshake::auth_answer`),
    /// so no call site can forget the user; a hub admits them only for a row that acts for users
    /// (`crate::access::acting_for`). A dial whose hub does not advertise `person-auth`, or with no device key, is
    /// refused before anything is sent: never a fallback to a shared key, which names no user.
    #[must_use]
    pub fn acting_for(mut self, user: impl Into<String>, tariff: Option<String>) -> Self {
        self.acting = Some(Box::new((user.into(), tariff)));
        self
    }

    /// The user and the tariff these keys work for ([`HubKeys::acting_for`]); `None`: the device's own user.
    pub fn acts_for(&self) -> Option<(&str, Option<&str>)> {
        self.acting.as_deref().map(|(user, tariff)| (user.as_str(), tariff.as_deref()))
    }

    /// …and the dial SLOTS these keys share with every other session of the process (the cloud plan's row 10.5):
    /// each connection of them to the datahub or the backtesthub holds one slot of that hub for its life, so a door
    /// serving a hundred sessions holds no more connections than its slots (`crate::slots`).
    #[must_use]
    pub fn with_dial_slots(mut self, slots: std::sync::Arc<crate::slots::DialSlots>) -> Self {
        self.slots = Some(slots);
        self
    }

    /// The dial slots these keys share ([`HubKeys::with_dial_slots`]); `None`: dial without one.
    pub fn dial_slots(&self) -> Option<&std::sync::Arc<crate::slots::DialSlots>> {
        self.slots.as_ref()
    }

    /// The access list a server admits devices by, when it holds one.
    pub fn access(&self) -> Option<&AccessList> {
        self.access.as_ref()
    }

    /// …and the [`Scope::Account`] key beside them.
    ///
    /// ⚠ **A separate constructor rather than a third parameter on [`HubKeys::new`]**, so every
    /// other caller — the datahub's server and CLI included — produces keys whose admin capability
    /// is absent without stating a value for it. No shipped daemon passes a non-empty key here (an
    /// admin is a device whose role is `admin`, decision 0288): only a test that builds a hub's keys
    /// by hand does.
    #[must_use]
    pub fn with_admin(mut self, admin: Vec<u8>) -> Self {
        self.admin = admin;
        self
    }

    /// …and the [`Scope::Trade`] key beside them.
    ///
    /// ⚠ **A separate constructor, for [`HubKeys::with_admin`]'s reason**: every other caller produces
    /// keys whose trade capability is absent without stating a value for it. The callers that pass a
    /// non-empty key are the gatewayhub daemon (the gatewayhub's trade surface) and the datahub (its
    /// strategy lane), each only when its store holds the key; the TRADEHUB passes none (it HOLDS the
    /// two trade keys as a client and verifies nothing with them).
    #[must_use]
    pub fn with_trade(mut self, trade: Vec<u8>) -> Self {
        self.trade = trade;
        self
    }

    /// The signing key for `scope`. An EMPTY slice means the scope has no configured key.
    ///
    /// ⚠ **The empty slice is NOT self-guarding.** The free [`verify`] builds
    /// `HmacSha256::new_from_slice(key)`, which accepts a zero-length key, so a peer that signs
    /// with the empty key produces a mac that VERIFIES against it. **What closes the gate is
    /// [`HubKeys::verify`]**, which refuses an absent or empty scope key before the HMAC is built;
    /// every server verifies through it. Cite that, never this.
    pub fn key_for(&self, scope: Scope) -> &[u8] {
        match scope {
            Scope::Read => &self.observe,
            Scope::Write => &self.control,
            Scope::Account => &self.admin,
            Scope::Trade => &self.trade,
        }
    }

    /// `true` iff `scope` has a non-empty configured key (the capability is available at all).
    pub fn has(&self, scope: Scope) -> bool {
        !self.key_for(scope).is_empty()
    }

    /// **Verify a client's `mac` for `scope` against THIS server's key for it** — the free
    /// [`verify`] with the closed gate built in: `false` when `scope` has no key or an EMPTY one,
    /// before any HMAC is computed, so a peer signing with the empty key is refused even by a
    /// server that forgot to ask [`HubKeys::has`] first.
    ///
    /// Otherwise exactly [`verify`] over [`HubKeys::key_for`]: constant-time, under the service's
    /// own `domain`, the connection's `nonce` and `proto_version`.
    #[must_use]
    pub fn verify(
        &self,
        domain: Domain,
        scope: Scope,
        nonce: &[u8; 32],
        proto_version: u32,
        mac: &[u8],
    ) -> bool {
        self.has(scope) && verify(domain, self.key_for(scope), nonce, proto_version, scope, mac)
    }

    /// The stable, non-secret [`key_fingerprint`] of `scope`'s key — the string an audit record
    /// names the authenticating credential by (`vike_change_journal::ChangeActor::Wire`'s
    /// `key_id`).
    ///
    /// ⚠ **`None` for an ABSENT key, and that is not a convenience**: a fingerprint of nothing is a
    /// stable string that would appear in a ledger as the id of a key nobody ever configured.
    /// `an_absent_key_yields_no_id` is the gate.
    pub fn key_id(&self, scope: Scope) -> Option<String> {
        self.has(scope).then(|| key_fingerprint(self.key_for(scope)))
    }

    /// Build the hub keys from an already-loaded var map, reading the two CALLER-NAMED keys.
    ///
    /// The names are parameters because each daemon owns its own pair (0025): one pair shared across
    /// two services would mean one leaked key opens both. Its callers read daemons' keys (the
    /// gatewayhub's); no person's key is read this way since decision 0288.
    ///
    /// The CALLER supplies the map (the server/CLI binary, from the credential store), so this
    /// crate stays I/O-free. ⚠ It must be the credential-store MAP, not process env: a
    /// store-defined key is INVISIBLE to a `std::env::var` reader, so a caller reading `std::env`
    /// would silently miss it.
    ///
    /// Returns `None` when NEITHER key is present (nothing to authenticate — the
    /// credential-is-the-gate idiom). An absent single key loads as an empty `Vec`, so a node can
    /// be brought up observe-only (or control-only) without the other capability existing at all.
    pub fn from_vars_named(
        vars: &HashMap<String, String>,
        observe_name: &str,
        control_name: &str,
    ) -> Option<HubKeys> {
        let read = |name: &str| -> Option<Vec<u8>> {
            let v = vars.get(name)?.trim();
            if v.is_empty() { None } else { Some(v.as_bytes().to_vec()) }
        };
        let observe = read(observe_name);
        let control = read(control_name);
        if observe.is_none() && control.is_none() {
            return None;
        }
        Some(HubKeys::new(observe.unwrap_or_default(), control.unwrap_or_default()))
    }
}

impl std::fmt::Debug for HubKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // NEVER print the key bytes/hex — only whether each scope's key is present. Mirrors the
        // redacting Debug on `vike_secrets::credentials::Credentials`.
        let tag = |k: &[u8]| if k.is_empty() { "absent" } else { "set" };
        write!(
            f,
            "HubKeys(observe={}, control={}, admin={}, trade={}",
            tag(&self.observe),
            tag(&self.control),
            tag(&self.admin),
            tag(&self.trade)
        )?;
        // Only when held, so a keys-only line reads as it always did. A device shows its public id, never a byte.
        if let Some(device) = &self.device {
            write!(f, ", device={}", device.key_id())?;
        }
        if self.access.is_some() {
            f.write_str(", access=held")?;
        }
        // The user a door works for is a site's id, never a secret.
        if let Some((user, _)) = self.acting.as_deref() {
            write!(f, ", acting_for={user}")?;
        }
        f.write_str(")")
    }
}

#[path = "auth_tests.rs"]
#[cfg(test)]
mod auth_tests;

#[path = "key_id_tests.rs"]
#[cfg(test)]
mod key_id_tests;
