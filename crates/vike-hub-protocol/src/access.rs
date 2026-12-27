//! **Who may do what: a device's own key, the one access list and the ONE check every hub runs**
//! (`docs/decisions/0288-every-device-signs-with-its-own-key-one-access-list-decides-who-and-a-guest-joins-by-one-invitation.md`).
//!
//! Each device holds an Ed25519 pair ([`DeviceKey`], `ring`, already linked through rustls). The private half is born
//! on the device and never leaves it; a hub holds only public halves, one row per device in its `access_key` list,
//! with a person, a device name and a ROLE. A hub reaches the list through [`AccessList`] (the daemon builds it over
//! its own store: this crate does no I/O) and asks [`admit`] once per connection, inside [`verify_person`], and again
//! before every WRITE. No timer, no poll: one row read at the moment a decision is taken.
//!
//! # The signed bytes
//!
//! A `PersonAuth { key_id, scope, sig }` frame carries an Ed25519 signature over EXACTLY the bytes the shared-key HMAC
//! signs (`crate::auth`'s module doc: the domain separator, the protocol version, the scope tag, the connection's
//! nonce), so the same domain separation and the same one-connection binding hold, and no second message layout
//! exists to drift. Its optional `user` (the user the connection works for) and `tariff` ride beside the signature,
//! unsigned, so an older hub still verifies a newer device's frame; [`acting_for`] is the one rule over both.
//!
//! # Roles
//!
//! A row's role is a [`Role`], a noun for who the person is (decision 0288's amendment of 2026-12-10): `reader`,
//! `backtester`, `trader`, `admin`. Its word is [`Role::word`]; the store's column keeps the words every list takes
//! ([`Role::stored`]), read back by [`Role::from_stored`], the one place an older word is read. No role admits
//! [`Scope::Trade`]: that is the daemons' own channel and no person reaches it.
//!
//! # The command table
//!
//! What a role may SEND is decided per command, not per connection: each hub's client crate gives every request of
//! its wire a [`CommandRoles`] row in an exhaustive `match` with no `_` arm (a new command fails to compile until it
//! has one), and [`role_may`] is the ONE judge over a row, asked by every hub before a person's command runs, by
//! `vike-mcp` before it shows a tool and by the Studio before it shows a button. `reader`, `trader` and `admin` keep
//! their ladder; `backtester` is an allow-list, closed to every command the table does not open to it.

use std::fmt;
use std::sync::Arc;

use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use sha2::{Digest, Sha256};

use crate::auth::{Domain, Scope, VerbScope, key_fingerprint, message, sign, verify};

/// Advertised in `Welcome.features` exactly when the hub holds the access list, so a device can sign
/// `PersonAuth` (decision 0112: an additive frame is a feature string, never a version bump).
pub const FEATURE_PERSON_AUTH: &str = "person-auth";

/// Advertised by the TRADEHUB alone, exactly when it holds the access list: it serves `Register`, an invitation's
/// registration of a device key and an ssh key (decision 0288 item 10). No other hub registers anything.
pub const FEATURE_ACCESS_REGISTER: &str = "access-register";

/// **A person's role** (decision 0288's amendment of 2026-12-10; the owner's names of 2026-12-09): a noun, who this
/// person is. `reader` reads, `trader` also trades, `admin` also manages accounts, keys and settings: a ladder.
/// `backtester` stands BESIDE it, not on it: in backtests and research more than `reader`, in trading nothing.
/// Which scope a role authenticates under is [`Role::admits_scope`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Reads: snapshots, history, the strategy files.
    Reader,
    /// Runs backtests and research and saves its own strategies; trades nothing.
    Backtester,
    /// Everything `reader` does, plus orders, cancels, scripts and the store writes; no setting, account or key.
    Trader,
    /// Everything `trader` does, plus settings, accounts and keys.
    Admin,
}

/// The roles, in the order a list shows them: the ladder's lowest first, `backtester` beside `reader`. A role's place
/// here is its code on the gatewayhub's wire (`InviteOutcome::Registered`'s role, protocol 8): append a role, never
/// insert or reorder (`access_tests.rs` pins the four places).
pub const ROLES: [Role; 4] = [Role::Reader, Role::Backtester, Role::Trader, Role::Admin];

impl Role {
    /// The role's word: what `vike-trader access … --role` takes and what a log line, the handshake's `Admitted` and a
    /// refusal name it by.
    pub const fn word(self) -> &'static str {
        match self {
            Role::Reader => "reader",
            Role::Backtester => "backtester",
            Role::Trader => "trader",
            Role::Admin => "admin",
        }
    }

    /// The role `word` names ([`Role::word`]); `None` for any other word, an older one included.
    pub fn from_word(word: &str) -> Option<Role> {
        ROLES.into_iter().find(|role| role.word() == word)
    }

    /// **The word the store's role column holds** (`access_key.role`, `access_invite.role`). ⚠ Not [`Role::word`]
    /// for `reader` and `trader`: a list created before 2026-12-10 has a `CHECK` taking `observe`, `control` and
    /// `admin` only, and no store is rewritten (decision 0117), so a row is written in the words every list takes
    /// until the list moves to `settings.db` (the research-cloud plan's rows 1.2 and 1.3) and the move converts
    /// them. `backtester` has no older word: only a list created since 2026-12-10 takes it.
    pub const fn stored(self) -> &'static str {
        match self {
            Role::Reader => "observe",
            Role::Backtester => "backtester",
            Role::Trader => "control",
            Role::Admin => "admin",
        }
    }

    /// The role a stored role column names: [`Role::stored`]'s word or the role's own [`Role::word`] (what the moved
    /// list will hold). The ONE place an older word is read; `None` (any other word) admits nothing.
    pub fn from_stored(stored: &str) -> Option<Role> {
        ROLES.into_iter().find(|role| role.stored() == stored || role.word() == stored)
    }

    /// Whether a connection of this role may authenticate under `scope`: `reader` under `Read`, `backtester` and
    /// `trader` also `Write` (a backtest, a save, a build), `admin` also `Account`; none under `Trade`. What it may
    /// then SEND is [`role_may`]'s, per command: a `backtester` on a `Write` connection is refused every command the
    /// table does not open to it.
    pub const fn admits_scope(self, scope: Scope) -> bool {
        match (self, scope) {
            (_, Scope::Trade) => false,
            (_, Scope::Read) | (Role::Admin, _) => true,
            (Role::Backtester | Role::Trader, Scope::Write) => true,
            (Role::Reader, _) | (Role::Backtester | Role::Trader, Scope::Account) => false,
        }
    }

    /// The role's rung on the ladder `reader` < `trader` < `admin`; `backtester` stands on none, so it is above
    /// every rung a command can name and a ladder role never reaches a row that names it.
    const fn rung(self) -> u8 {
        match self {
            Role::Reader => 0,
            Role::Trader => 1,
            Role::Admin => 2,
            Role::Backtester => u8::MAX,
        }
    }
}

/// **One command's row of THE command table** (decision 0288's amendment of 2026-12-10): which roles may send it.
/// Each hub's client crate builds it in its exhaustive classifier of its own requests (the module doc); [`role_may`]
/// judges it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandRoles {
    /// The LADDER half: the lowest of `reader`, `trader` and `admin` that may send it (every role above it may
    /// too); `None` for the daemons' own channel ([`Scope::Trade`]), which no role reaches.
    pub least: Option<Role>,
    /// The ALLOW-LIST half: whether `backtester` may send it. `false` unless the table opens it.
    pub backtester: bool,
    /// **What it DOES**: whether it changes something (an order, a setting, a credential, a file, a stored row, a run
    /// or a job). Who may send it is the two halves above; this is not, so a `Write`-scope read (a job's state, a
    /// run's result) is `false` and a `Read`-scope write (a chart's seed) `true`. Every hub records each one it
    /// answers without a refusal in the activity journal (`vike_change_journal::ACTIVITY_DIR`, the research-cloud
    /// plan's row 11.1) by this column, and nothing else, so a poll never fills that bounded journal.
    pub writes: bool,
}

impl CommandRoles {
    /// The row of a command whose ladder half is the scope its hub requires of a connection: `Read` is `reader`'s,
    /// `Write` `trader`'s, `Trade` no role's. `backtester` is the table's own column, never derived. It
    /// [`CommandRoles::writes`] exactly when its scope is `Write`: a hub whose scope says otherwise for a row
    /// corrects that row in its own table.
    pub const fn of_scope(needs: VerbScope, backtester: bool) -> Self {
        let least = match needs {
            VerbScope::Read => Some(Role::Reader),
            VerbScope::Write => Some(Role::Trader),
            VerbScope::Trade => None,
        };
        CommandRoles { least, backtester, writes: matches!(needs, VerbScope::Write) }
    }
}

/// **THE ONE JUDGE of a command for a role** (decision 0288's amendment of 2026-12-10): `reader`, `trader` and
/// `admin` by their ladder ([`CommandRoles::least`] and every rung above it), `backtester` by the allow-list
/// ([`CommandRoles::backtester`]), and nobody a daemon's channel. A command a hub refuses to `backtester` by default
/// is any row the table did not open, a new one included.
pub const fn role_may(role: Role, command: CommandRoles) -> bool {
    match (role, command.least) {
        (_, None) => false,
        (Role::Backtester, Some(_)) => command.backtester,
        (role, Some(least)) => role.rung() >= least.rung(),
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

/// The role a box's OWNER device is registered at on a server it connects to (`vike-client`'s `attach`): `admin`,
/// since whoever runs a command there owns that server. It lives here, beside [`ROLES`], so the client crates name a
/// role and never the admin scope itself
/// (`crates/vike-mcp/src/tests/credential_fence.rs`'s `a_dialing_file_does_not_present_the_admin_scope`).
pub const OWNER_DEVICE_ROLE: Role = Role::Admin;

/// A hub daemon, as a handshake names the hub it runs in (`crate::handshake::HandshakeSpec::hub`) and a server
/// device's row the hubs it may enter ([`ServerDevice::hubs`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hub {
    /// The trading hub: orders, the live core, the account plane.
    Tradehub,
    /// The data hub: the store, its catalog, the live data.
    Datahub,
    /// The backtest hub: runs, studies, strategy files.
    Backtesthub,
    /// The venue gateway: the daemons' own channel, which no person reaches (decision 0164).
    Gatewayhub,
    /// The strategy builder: the daemons' builds, which no person reaches (decision 0288's amendment of 2026-11-16,
    /// item 2): only a server device whose row names it enters ([`enters`]).
    StrategyBuilder,
}

/// One of a server box's OWN devices (decision 0288 items 6 and 8): the person and device name of its row on the
/// box's own access list, its role, the hubs it may enter (the amendment of 2026-12-10), and whether it works for
/// the users it names (the research cloud's door, its row 10.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerDevice {
    /// The row's person.
    pub person: &'static str,
    /// The row's device name.
    pub device: &'static str,
    /// The row's role.
    pub role: Role,
    /// The hubs a row of this name may enter: every other hub refuses it at the handshake ([`verify_person`]),
    /// whatever its role, so a daemon reaches only the hubs it dials.
    pub hubs: &'static [Hub],
    /// Whether a connection of this row works for the user its handshake NAMES, under the tariff it names
    /// ([`acting_for`]): the door's alone, and only while its stored role is exactly `backtester`. Every other row
    /// works for its own user, `local`.
    pub acts_for_users: bool,
}

/// The CLI and MCP on the server, `admin`: [`SERVER_DEVICES`]' first row, so a box's first device key answers it.
/// It enters every hub a person reaches.
pub const OWNER_SERVER_DEVICE: ServerDevice = ServerDevice {
    person: "owner",
    device: "server",
    role: Role::Admin,
    hubs: &[Hub::Tradehub, Hub::Datahub, Hub::Backtesthub],
    acts_for_users: false,
};

/// The backtesthub's own device, `reader`: what it dials the datahub and the strategy builder as, the two hubs it
/// enters (the research side has no path to the trading hub).
pub const BACKTESTHUB_DEVICE: ServerDevice = ServerDevice {
    person: "server",
    device: "backtesthub",
    role: Role::Reader,
    hubs: &[Hub::Datahub, Hub::StrategyBuilder],
    acts_for_users: false,
};

/// The tradehub's own device, `reader`: what it dials the strategy builder as for a live mount's build, the one hub it
/// enters. At the builder the row's hubs decide, not its role: the builder admits `Read`, every role's scope.
pub const TRADEHUB_DEVICE: ServerDevice = ServerDevice {
    person: "server",
    device: "tradehub",
    role: Role::Reader,
    hubs: &[Hub::StrategyBuilder],
    acts_for_users: false,
};

/// The Telegram channel's device, `trader`: what it dials the tradehub as (it places orders), and the one hub it
/// enters.
pub const TELEGRAM_DEVICE: ServerDevice = ServerDevice {
    person: "owner",
    device: "telegram",
    role: Role::Trader,
    hubs: &[Hub::Tradehub],
    acts_for_users: false,
};

/// The research cloud's DOOR (`vike-backend accesshub`, the cloud plan's row 10.4), `backtester`: what it dials the
/// datahub and the backtesthub as, the two hubs it enters, for each site user it serves ([`acting_for`]). No path to
/// the trading hub, the gatewayhub or the builder.
pub const ACCESSHUB_DEVICE: ServerDevice = ServerDevice {
    person: "server",
    device: "accesshub",
    role: Role::Backtester,
    hubs: &[Hub::Datahub, Hub::Backtesthub],
    acts_for_users: true,
};

/// Whether a row of `person`/`device` may enter `hub`: a server device's name ([`SERVER_DEVICES`]) only the hubs its
/// row names, every other row every hub but the strategy builder (its role decides the rest).
pub fn enters(person: &str, device: &str, hub: Hub) -> bool {
    match SERVER_DEVICES.iter().find(|own| own.person == person && own.device == device) {
        Some(own) => own.hubs.contains(&hub),
        None => hub != Hub::StrategyBuilder,
    }
}

/// **The server box's own devices**, in the order `vike-trader backend mint-missing` mints them: [`OWNER_SERVER_DEVICE`]
/// first, then the daemons that dial a hub.
pub const SERVER_DEVICES: [ServerDevice; 5] =
    [OWNER_SERVER_DEVICE, BACKTESTHUB_DEVICE, TELEGRAM_DEVICE, TRADEHUB_DEVICE, ACCESSHUB_DEVICE];

/// How long an invitation registers, from its mint (decision 0288 item 9): checked at use, never by a timer.
pub const INVITE_LIFETIME_MS: i64 = 15 * 60 * 1000;

/// The separator an invitation's proof signs under: an `-auth` domain of its own, so a proof can never verify as a
/// hub's auth tag nor the reverse (`crate::auth`'s matrix test holds every domain disjoint).
pub const INVITE_DOMAIN: Domain = Domain::new(b"vike-access-invite-auth\0");

/// A person's or a device's name: a lower-case letter or digit, then up to 31 of `[a-z0-9_-]`. It lands in the
/// journal, a log line and an ssh line's tag, so it carries no space, quote or control character.
pub fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let tail = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-';
    (1..=32).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(tail)
}

/// An ssh PUBLIC key as an invitation registers it: `ssh-ed25519 <base64>`, no comment, nothing else. ⚠ It lands in
/// `authorized_keys`, so the shape is exact: an ed25519 blob is 51 bytes, 68 base64 characters with the fixed
/// prefix of its type and length, and no byte that could open an option or end the line.
pub fn valid_ssh_key(line: &str) -> bool {
    line.strip_prefix("ssh-ed25519 ").is_some_and(|body| {
        body.len() == 68
            && body.starts_with("AAAAC3NzaC1lZDI1NTE5AAAAI")
            && body.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

/// One device's key PAIR: what a device signs `PersonAuth` and a registration with. The private half lives only here
/// and in the device's own `device_key` row (its PKCS#8 document); `Debug` shows the key id and nothing else.
#[derive(Clone)]
pub struct DeviceKey {
    pair: Arc<Ed25519KeyPair>,
}

impl DeviceKey {
    /// A NEW pair from the OS generator, with the PKCS#8 document the caller stores (and nothing else may see).
    ///
    /// # Errors
    /// The OS generator failed.
    pub fn generate() -> std::io::Result<(DeviceKey, Vec<u8>)> {
        let rng = ring::rand::SystemRandom::new();
        let document = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| std::io::Error::other("the OS random generator failed"))?;
        let key = DeviceKey::from_pkcs8(document.as_ref())?;
        Ok((key, document.as_ref().to_vec()))
    }

    /// The pair a stored PKCS#8 document holds.
    ///
    /// # Errors
    /// [`std::io::ErrorKind::InvalidData`] when the document is not an Ed25519 PKCS#8 pair.
    pub fn from_pkcs8(document: &[u8]) -> std::io::Result<DeviceKey> {
        Ed25519KeyPair::from_pkcs8(document).map(|pair| DeviceKey { pair: Arc::new(pair) }).map_err(
            |e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("not an Ed25519 device key: {e}"),
                )
            },
        )
    }

    /// The 32 public bytes, the half a hub's list holds.
    pub fn public_key(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out.copy_from_slice(self.pair.public_key().as_ref());
        out
    }

    /// The key's id: [`key_fingerprint`] of the public bytes, the id the list and the journal name it by.
    pub fn key_id(&self) -> String {
        key_fingerprint(&self.public_key())
    }

    /// The `PersonAuth` signature: Ed25519 over the bytes the shared-key HMAC signs (the module doc).
    pub fn sign(
        &self,
        domain: Domain,
        nonce: &[u8; 32],
        proto_version: u32,
        scope: Scope,
    ) -> Vec<u8> {
        self.pair.sign(&message(domain, nonce, proto_version, scope)).as_ref().to_vec()
    }
}

impl fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceKey({})", self.key_id())
    }
}

/// What a client signs its handshake with: its device key (`PersonAuth`, every person since decision
/// 0288) or a shared scope key (`Auth`: a daemon's own key, or one a test builds by hand). The `From`s
/// let a caller hand either without naming this type.
#[derive(Clone, Copy, Debug)]
pub enum Signer<'a> {
    /// A shared scope key's bytes: a daemon's or a test's, never a person's.
    Shared(&'a [u8]),
    /// This device's own key.
    Device(&'a DeviceKey),
}

impl<'a> From<&'a [u8]> for Signer<'a> {
    fn from(key: &'a [u8]) -> Self {
        Signer::Shared(key)
    }
}

impl<'a> From<&'a Vec<u8>> for Signer<'a> {
    fn from(key: &'a Vec<u8>) -> Self {
        Signer::Shared(key)
    }
}

impl<'a, const N: usize> From<&'a [u8; N]> for Signer<'a> {
    fn from(key: &'a [u8; N]) -> Self {
        Signer::Shared(key)
    }
}

impl<'a> From<&'a DeviceKey> for Signer<'a> {
    fn from(key: &'a DeviceKey) -> Self {
        Signer::Device(key)
    }
}

/// What a client signs with, OWNED so it moves into the thread that dials: this device's key
/// (decision 0288). `Shared` is the daemons' and the tests' seam (`vike-client`'s `hubkeys::resolve`),
/// never a person's: no person holds a shared hub key. `&HubSigner` is a [`Signer`].
/// `Debug` names the kind and the key id, never a byte.
#[derive(Clone)]
pub enum HubSigner {
    /// This device's own key.
    Device(DeviceKey),
    /// A shared scope key's bytes: a daemon's or a test's, never a person's.
    Shared(Vec<u8>),
}

impl fmt::Debug for HubSigner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HubSigner::Device(key) => write!(f, "HubSigner::Device({})", key.key_id()),
            HubSigner::Shared(_) => f.write_str("HubSigner::Shared"),
        }
    }
}

impl<'a> From<&'a HubSigner> for Signer<'a> {
    fn from(signer: &'a HubSigner) -> Self {
        match signer {
            HubSigner::Device(key) => Signer::Device(key),
            HubSigner::Shared(key) => Signer::Shared(key),
        }
    }
}

/// One `access_key` row as a hub reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessEntry {
    /// Who.
    pub person: String,
    /// Which of their devices.
    pub device: String,
    /// The role column as stored ([`Role::from_stored`] reads it).
    pub role: String,
    /// The device's 32 public bytes.
    pub public_key: Vec<u8>,
    /// `true` once the row is revoked.
    pub revoked: bool,
}

/// The access list as a hub reads it: one row by `key_id`, read afresh at every call. `None` is no row, and also a
/// store the daemon could not read (it logs that itself), so an unreadable list admits nobody.
#[derive(Clone)]
pub struct AccessList {
    lookup: Arc<Lookup>,
    held: Option<Arc<Held>>,
}

/// The daemon's row lookup an [`AccessList`] holds.
type Lookup = dyn Fn(&str) -> Option<AccessEntry> + Send + Sync;

/// The daemon's "does the list hold any row" probe ([`AccessList::with_held`]).
type Held = dyn Fn() -> bool + Send + Sync;

/// The wire's answer to a device when the hub's list holds NO row at all (decision 0288's cutover: every hub always
/// authenticates, so an empty list admits nobody, and says how a box gets its first device).
pub const NO_DEVICE_REGISTERED: &str =
    "no device registered: run `vike-trader backend mint-missing` or `vike-trader access add`";

impl AccessList {
    /// A list over the daemon's own lookup.
    pub fn new(lookup: impl Fn(&str) -> Option<AccessEntry> + Send + Sync + 'static) -> Self {
        AccessList { lookup: Arc::new(lookup), held: None }
    }

    /// …and the daemon's probe of whether the list holds any row, asked at each `PersonAuth`, so an EMPTY list is
    /// refused as [`NO_DEVICE_REGISTERED`] rather than as an unknown key. Without one the list counts as held.
    #[must_use]
    pub fn with_held(mut self, held: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.held = Some(Arc::new(held));
        self
    }

    /// **A list over the daemon's store, with the ONE policy for a store that fails**: `find` reads the row of a
    /// key id, `held` whether the list holds any row (both afresh at every call, so a revoke or a role change needs
    /// no restart). A `find` error is handed to `on_unreadable` (the daemon's own log line: this crate links no
    /// `tracing`) and admits NOBODY; a `held` error counts as held, so the refusal is the failed lookup's, never
    /// [`NO_DEVICE_REGISTERED`] for a list that may well hold rows.
    pub fn from_store<E: fmt::Display + 'static>(
        find: impl Fn(&str) -> Result<Option<AccessEntry>, E> + Send + Sync + 'static,
        held: impl Fn() -> Result<bool, E> + Send + Sync + 'static,
        on_unreadable: impl Fn(&dyn fmt::Display) + Send + Sync + 'static,
    ) -> Self {
        AccessList::new(move |key_id| {
            find(key_id).unwrap_or_else(|e| {
                on_unreadable(&e);
                None
            })
        })
        .with_held(move || held().unwrap_or(true))
    }

    /// The list of a daemon started with no store: no row and an empty list, so every device is refused as
    /// [`NO_DEVICE_REGISTERED`].
    pub fn without_store() -> Self {
        AccessList::new(|_| None).with_held(|| false)
    }

    /// The row of `key_id`, read now.
    pub fn entry(&self, key_id: &str) -> Option<AccessEntry> {
        (self.lookup)(key_id)
    }

    /// Whether the list holds any row, read now (`true` without a probe).
    pub fn held(&self) -> bool {
        self.held.as_ref().is_none_or(|held| held())
    }
}

impl fmt::Debug for AccessList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessList")
    }
}

/// Who a person connection authenticated as; it rides the connection beside its scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// The device key's id.
    pub key_id: String,
    /// The row's person.
    pub person: String,
    /// The row's device.
    pub device: String,
    /// The row's role, as read at that check.
    pub role: Role,
    /// The user this connection works for, whose home (`users/<user>/`) a hub reads and writes for it: what the
    /// handshake's `PersonAuth` named, under [`acting_for`]'s rule; [`LOCAL_USER_ID`] when it named none.
    pub user: String,
    /// The tariff that user works under (a `config.tariff_limits` name), named by the door alone ([`acting_for`]);
    /// `None`: no tariff, no quota.
    pub tariff: Option<String>,
}

/// The user of a single-person install, `local`: every device's own user while no access row carries one. RESTATED
/// from `vike_paths::state_path::LOCAL_USER_ID` (this crate names no `vike-paths`); `vike-backtesthub`'s test
/// `the_handshakes_own_user_is_the_paths_local_user` holds the two equal.
pub const LOCAL_USER_ID: &str = "local";

/// A site user's id as a home's folder takes it: 1 to 64 ASCII letters, digits, `_` or `-`. RESTATED from
/// `vike_paths::state_path::user_home`'s rule (this crate names no `vike-paths`); `vike-backtesthub`'s test
/// `the_handshakes_user_rule_is_the_paths_home_rule` holds the two equal.
pub fn valid_user_id(user: &str) -> bool {
    (1..=64).contains(&user.len())
        && user.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// **Whether `user` names a RESERVED user id, in any ASCII case**: an id a hub gives a meaning of its own, which the
/// door never names (the owner's ruling of 2026-12-13, decision 0320's amendment of that day). There is one,
/// [`LOCAL_USER_ID`], the install's own devices' user: its home is the owner's runs, studies and strategy files, and
/// its jobs go first. (The strategy library's home, `users/.library`, is no plain name, so [`valid_user_id`] already
/// refuses it.) Case is ignored because a home folder on a case-insensitive filesystem (Windows, macOS) takes `Local`
/// for `local`: there a spelling IS the id. [`acting_for`] and the door's pass check (`crate::pass`'s `Judge::check`)
/// both ask it.
pub fn reserved_user_id(user: &str) -> bool {
    user.eq_ignore_ascii_case(LOCAL_USER_ID)
}

/// **Who a device's connection works for, and under which tariff** (decision 0288's amendments of 2026-12-10 and
/// 2026-12-11): the user its `PersonAuth` names and the tariff beside it, judged against the row `person` signed as.
///
/// - The research cloud's door, a row whose [`ServerDevice::acts_for_users`] holds ([`ACCESSHUB_DEVICE`]), MUST name
///   a user ([`valid_user_id`]: it becomes a folder) and MAY name a tariff ([`valid_name`]); and its role, as stored
///   and read at this check, must be exactly `backtester`, so a row edited to `admin` reaches nothing more
///   ([`AccessRefusal::Role`]).
/// - The door never names a RESERVED id ([`reserved_user_id`]), in any spelling, `local` itself included
///   ([`AccessRefusal::ReservedUser`]; the owner's ruling of 2026-12-13): the cloud's door never works for the owner,
///   whose own devices reach `local` by the next rule alone.
/// - Every other row works for its own user, [`LOCAL_USER_ID`]: it names none or `local`, and no tariff.
///
/// # Errors
/// [`AccessRefusal::User`] for a user or a tariff this device may not name, or a door that names no user;
/// [`AccessRefusal::ReservedUser`] for a door naming a reserved id; [`AccessRefusal::Role`] for a door whose role is
/// not `backtester`.
pub fn acting_for(
    person: &Person,
    user: Option<&str>,
    tariff: Option<&str>,
) -> Result<(String, Option<String>), AccessRefusal> {
    match (acts_for_users(&person.person, &person.device), user, tariff) {
        (true, _, _) if person.role != Role::Backtester => Err(AccessRefusal::Role),
        (true, Some(user), _) if reserved_user_id(user) => Err(AccessRefusal::ReservedUser),
        (true, Some(user), tariff) if valid_user_id(user) && tariff.is_none_or(valid_name) => {
            Ok((user.to_string(), tariff.map(str::to_string)))
        }
        (false, None | Some(LOCAL_USER_ID), None) => Ok((LOCAL_USER_ID.to_string(), None)),
        _ => Err(AccessRefusal::User),
    }
}

/// Whether the row `person`/`device` is one that works for the users it names ([`ServerDevice::acts_for_users`]: the
/// research cloud's door). A hub counts such a connection against the door's share of its connections too (the cloud
/// plan's row 10.5).
pub fn acts_for_users(person: &str, device: &str) -> bool {
    SERVER_DEVICES
        .iter()
        .any(|own| own.acts_for_users && own.person == person && own.device == device)
}

/// Why [`admit`] or [`verify_person`] said no. A hub answers every one with the same coarse `access denied`; the
/// word goes to its log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessRefusal {
    /// No row has this key id (or the list could not be read).
    Unknown,
    /// The row is revoked.
    Revoked,
    /// The row's role does not admit the scope asked.
    Role,
    /// The signature did not verify under the row's public key, or the row's key is not the one its id names.
    Signature,
    /// The row is a server device's, and this hub is not one its row names ([`ServerDevice::hubs`]).
    Hub,
    /// The handshake named a user or a tariff this device may not name, or the door named no user ([`acting_for`]).
    User,
    /// The door named a reserved user id ([`reserved_user_id`]) in some spelling, `local` itself included: a hub logs
    /// it at warn, and the wire says `access denied` as for every other refusal.
    ReservedUser,
}

impl AccessRefusal {
    /// The word a daemon logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            AccessRefusal::Unknown => "no such device key",
            AccessRefusal::Revoked => "revoked",
            AccessRefusal::Role => "the role does not admit this scope",
            AccessRefusal::Signature => "bad signature",
            AccessRefusal::Hub => "a server device this hub does not admit",
            AccessRefusal::User => "a user or a tariff this device may not name",
            AccessRefusal::ReservedUser => {
                "the door named the reserved user `local` (in some spelling), the owner's, which no door may"
            }
        }
    }
}

/// The wire's answer to every person refusal (the module doc).
pub const ACCESS_DENIED: &str = "access denied";

/// **THE ONE CHECK** (decision 0288 item 3): the row of `key_id` exists, is not revoked, and its role admits `scope`.
/// A hub calls it inside [`verify_person`] at connect and alone before every write.
///
/// # Errors
/// The [`AccessRefusal`] that decided.
pub fn admit(list: &AccessList, key_id: &str, scope: Scope) -> Result<Person, AccessRefusal> {
    let entry = list.entry(key_id).ok_or(AccessRefusal::Unknown)?;
    admitted(entry, key_id, scope)
}

/// [`admit`]'s decision over a row already read.
fn admitted(entry: AccessEntry, key_id: &str, scope: Scope) -> Result<Person, AccessRefusal> {
    if entry.revoked {
        return Err(AccessRefusal::Revoked);
    }
    let role = Role::from_stored(&entry.role)
        .filter(|role| role.admits_scope(scope))
        .ok_or(AccessRefusal::Role)?;
    Ok(Person {
        key_id: key_id.to_string(),
        person: entry.person,
        device: entry.device,
        role,
        user: LOCAL_USER_ID.to_string(),
        tariff: None,
    })
}

/// [`admit`] plus the signature: a `PersonAuth`'s `sig` verifies under the row's public key over this connection's
/// bytes, and that key is the one `key_id` names; and a server device's row enters only the hubs it names
/// ([`enters`]), `hub` being the one this handshake runs in.
///
/// # Errors
/// The [`AccessRefusal`] that decided.
pub fn verify_person(
    list: &AccessList,
    domain: Domain,
    nonce: &[u8; 32],
    proto_version: u32,
    key_id: &str,
    scope: Scope,
    sig: &[u8],
    hub: Hub,
) -> Result<Person, AccessRefusal> {
    let entry = list.entry(key_id).ok_or(AccessRefusal::Unknown)?;
    let signed = key_fingerprint(&entry.public_key) == key_id
        && UnparsedPublicKey::new(&ED25519, &entry.public_key)
            .verify(&message(domain, nonce, proto_version, scope), sig)
            .is_ok();
    let person = admitted(entry, key_id, scope)?;
    if !signed {
        return Err(AccessRefusal::Signature);
    }
    if enters(&person.person, &person.device, hub) { Ok(person) } else { Err(AccessRefusal::Hub) }
}

/// **The per-write re-check** (decision 0288 item 4) a hub's session asks before every WRITE: a connection a device
/// signed has its row read again and the write's own row of the command table ([`CommandRoles`]) judged against the
/// role read NOW ([`role_may`]), so a revoke or a lowered role refuses the very next write while its reads go on. A
/// shared-key connection (`person` `None`) has no row to re-read and passes, its scope fixed at connect; a person on a
/// hub holding no list is refused, since nothing can say it is still admitted.
///
/// # Errors
/// The [`AccessRefusal`] that decided.
pub fn recheck(
    list: Option<&AccessList>,
    person: Option<&Person>,
    command: CommandRoles,
) -> Result<(), AccessRefusal> {
    let Some(person) = person else { return Ok(()) };
    let entry =
        list.ok_or(AccessRefusal::Unknown)?.entry(&person.key_id).ok_or(AccessRefusal::Unknown)?;
    if entry.revoked {
        return Err(AccessRefusal::Revoked);
    }
    match Role::from_stored(&entry.role) {
        Some(role) if role_may(role, command) => Ok(()),
        _ => Err(AccessRefusal::Role),
    }
}

/// The key an invitation's proof signs under, from its secret: SHA-256 of the secret's bytes. The server's
/// `access_invite` row keeps this, never the secret.
pub fn invite_auth_secret(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.trim().as_bytes()).to_vec()
}

/// A registration's proof that it holds the invitation's secret, bound to this connection's nonce: the secret never
/// crosses the wire.
pub fn invite_proof(secret: &str, nonce: &[u8; 32], proto_version: u32) -> Vec<u8> {
    sign(INVITE_DOMAIN, &invite_auth_secret(secret), nonce, proto_version, Scope::Read)
}

/// Whether `proof` was made with the secret whose [`invite_auth_secret`] the row holds. An empty stored key verifies
/// nothing.
pub fn invite_proof_verifies(
    auth_secret: &[u8],
    nonce: &[u8; 32],
    proto_version: u32,
    proof: &[u8],
) -> bool {
    !auth_secret.is_empty()
        && verify(INVITE_DOMAIN, auth_secret, nonce, proto_version, Scope::Read, proof)
}

/// The separator a device registration's proof signs under (the research cloud's door, its row 11.3): an `-auth`
/// domain of its own, so a proof can never verify as a hub's login nor the reverse.
pub const DEVICE_REGISTER_DOMAIN: Domain = Domain::new(b"vike-device-register-auth\0");

/// How far a registration proof's issue time may stand from the door's clock, either way, in seconds: a proof is
/// signed the moment `vike-trader connect` sends it.
pub const REGISTRATION_PROOF_SKEW_S: i64 = 300;

/// The 32 bytes a registration's proof signs in a nonce's place: its key's public half, its device name and its issue
/// time, so a proof names the one registration it was made for.
fn registration_nonce(public_key: &[u8], device: &str, issued_at_s: i64) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"vike-device-register\0");
    hash.update(public_key);
    hash.update(device.as_bytes());
    hash.update([0]);
    hash.update(issued_at_s.to_be_bytes());
    let mut nonce = [0u8; 32];
    nonce.copy_from_slice(&hash.finalize());
    nonce
}

/// **A device's proof that it holds the key it asks the door to register** (`/v1/device/start`, the cloud plan's row
/// 11.3): its signature, under [`DEVICE_REGISTER_DOMAIN`], over its own public key, its device name and
/// `issued_at_s`. The private half signs here, on the device, and never leaves it: only this signature crosses the
/// network, so nobody registers a key they do not hold.
pub fn registration_proof(key: &DeviceKey, device: &str, issued_at_s: i64) -> Vec<u8> {
    let nonce = registration_nonce(&key.public_key(), device, issued_at_s);
    key.sign(DEVICE_REGISTER_DOMAIN, &nonce, 0, Scope::Read)
}

/// Whether `proof` is [`registration_proof`] of `device` at `issued_at_s` by the key whose public half is `public_key`.
pub fn registration_proof_verifies(
    public_key: &[u8],
    device: &str,
    issued_at_s: i64,
    proof: &[u8],
) -> bool {
    let nonce = registration_nonce(public_key, device, issued_at_s);
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(&message(DEVICE_REGISTER_DOMAIN, &nonce, 0, Scope::Read), proof)
        .is_ok()
}

#[cfg(test)]
#[path = "access_tests.rs"]
mod access_tests;
