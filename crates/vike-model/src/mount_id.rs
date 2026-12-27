//! [`MountId`]: a strategy mount's id, interned process-wide. The text a mount id arrives as (a sanitized
//! controller id or the derived `{venue}__{symbol}__{interval}`, [`mount_id_with`]) becomes
//! a handle ONCE, where it enters the process: a mount, a journal or file read, a command's decode. Every compare
//! after that is a number's, and the core's per-mount tables are arrays indexed by [`MountId::number`].
//!
//! - **Its bytes are the text's.** Serde, `Display` and `Debug` write the name (`Debug` quoted, as a `String`
//!   prints), so a journal, a lease, a wire or a file holds exactly what the `String` it replaced wrote, and a
//!   journal's dictionary writes the word once per segment. The NUMBER is the process's own: never written, never
//!   sorted or compared outside the process.
//! - **Numbers are dense from 0, append-only, never reused.** The first name a process meets takes 1;
//!   [`MountId::PROTECTIVE_STOP`] is 0 in every process. Nothing is freed: an entry is a leaked name and its number,
//!   which a node holds a handful of.
//! - **Equal, hashed and ordered by the number**, so an output wanted in the names' order sorts by [`MountId::name`].
//! - **It is never compared as text.** No `== str`, no `Deref<Target = str>`: an id compares to an id, and a name
//!   that enters as operator text is looked up once ([`MountId::find`]). Its name is for rendering only:
//!   [`MountId::name`], `Display`, `AsRef<str>`, `String::from`.
//!
//! Interning takes the process table's lock: it happens where a name enters, never per bar.

use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, Mutex, PoisonError};

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A strategy mount's id, interned: 8 bytes, `Copy`, its name and its number read with no table.
///
/// ```
/// use vike_model::MountId;
///
/// let id = MountId::new("maker_a");
/// assert_eq!(id, MountId::new("maker_a"));
/// assert_eq!(id.name(), "maker_a");
/// assert_eq!(serde_json::to_string(&id).unwrap(), r#""maker_a""#);
/// ```
#[derive(Clone, Copy)]
pub struct MountId(&'static Entry);

/// One interned name and its number, never freed.
struct Entry {
    number: u32,
    name: &'static str,
}

/// The operator's pseudo owner's entry, number 0 of every process's table.
static PROTECTIVE_STOP_ENTRY: Entry = Entry { number: 0, name: "@protective-stop" };

/// Every name this process interned, each once.
static TABLE: LazyLock<Mutex<HashMap<&'static str, MountId>>> = LazyLock::new(|| {
    Mutex::new(HashMap::from([(PROTECTIVE_STOP_ENTRY.name, MountId::PROTECTIVE_STOP)]))
});

impl MountId {
    /// The reserved PSEUDO mount an OPERATOR's resting order is filed under at a restart (a protective stop or a plain
    /// limit no mount minted: the GUI Trade window, a bracket ticket, the door), number 0. It lets that order ride the
    /// core's "pending owner" path: no slot carries the id, so the reconcile pass adopts the order silently instead of
    /// leaving it an `UnknownOrder`. Its name is no mount's: a mount's id is sanitized to alphanumerics and `_`, and
    /// `@` and `-` are neither. The spelling stays the stop's: ownership files and journals already carry it.
    pub const PROTECTIVE_STOP: MountId = MountId(&PROTECTIVE_STOP_ENTRY);

    /// The id whose name is `name`: this process's handle, interned on first sight.
    pub fn new(name: &str) -> MountId {
        let mut table = TABLE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&id) = table.get(name) {
            return id;
        }
        // a process never meets 2^32 mount names; saturating keeps the door free of a panic site
        let number = u32::try_from(table.len()).unwrap_or(u32::MAX);
        let name: &'static str = Box::leak(Box::from(name));
        let id = MountId(Box::leak(Box::new(Entry { number, name })));
        table.insert(name, id);
        id
    }

    /// The id whose name is `name` when this process met it, `None` when it never did: a door that keeps nothing (a
    /// lookup of a name no mount may carry) interns nothing.
    pub fn find(name: &str) -> Option<MountId> {
        TABLE.lock().unwrap_or_else(PoisonError::into_inner).get(name).copied()
    }

    /// The name: what a journal, a file, a line and a person read.
    pub fn name(self) -> &'static str {
        self.0.name
    }

    /// The number: dense from 0 in this process, never reused. The index of a per-mount table; never written.
    pub fn number(self) -> u32 {
        self.0.number
    }
}

impl Default for MountId {
    /// The empty name, which names no mount (a record that names none).
    fn default() -> Self {
        MountId::new("")
    }
}

impl From<&str> for MountId {
    fn from(name: &str) -> Self {
        MountId::new(name)
    }
}

impl From<&String> for MountId {
    fn from(name: &String) -> Self {
        MountId::new(name)
    }
}

impl From<String> for MountId {
    fn from(name: String) -> Self {
        MountId::new(&name)
    }
}

impl From<MountId> for String {
    fn from(id: MountId) -> Self {
        id.name().to_owned()
    }
}

impl AsRef<str> for MountId {
    fn as_ref(&self) -> &str {
        self.0.name
    }
}

impl PartialEq for MountId {
    fn eq(&self, other: &Self) -> bool {
        self.number() == other.number()
    }
}

impl Eq for MountId {}

impl Hash for MountId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u32(self.number());
    }
}

impl PartialOrd for MountId {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MountId {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.number().cmp(&other.number())
    }
}

impl fmt::Display for MountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.name(), f)
    }
}

impl fmt::Debug for MountId {
    /// As a `String` prints: the name, quoted.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.name(), f)
    }
}

impl Serialize for MountId {
    /// The name, as a `String` serializes.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for MountId {
    /// What a `String` reads (a string, or UTF-8 bytes), interned.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Name;
        impl Visitor<'_> for Name {
            type Value = MountId;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a mount id")
            }
            fn visit_str<E: de::Error>(self, name: &str) -> Result<MountId, E> {
                Ok(MountId::new(name))
            }
            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<MountId, E> {
                let name = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
                Ok(MountId::new(name))
            }
        }
        deserializer.deserialize_string(Name)
    }
}

/// Deterministic mount identity for a (venue, symbol, interval) strategy mount — doubles as the
/// sidecar's filename stem. Each part is sanitized independently (every non-alphanumeric char
/// replaced with `_`), then the three sanitized parts are joined with `__`, e.g.
/// `mount_id_of("binance", "BTC/USDT", "1m") == "binance__BTC_USDT__1m"`. Pure and total: any
/// input produces a valid single-path-segment filename stem, and identical inputs always produce
/// the identical id (so a restart derives the same sidecar path a prior run wrote).
///
/// Private: every caller, tests included, names [`mount_id_with`] (`None` for no controller id),
/// so a key built without the controller id cannot silently miss a mount that carries one.
fn mount_id_of(venue: &str, symbol: &str, interval: &str) -> String {
    format!("{}__{}__{}", sanitize(venue), sanitize(symbol), sanitize(interval))
}

/// The mount-identity law once an explicit CONTROLLER ID may name a mount (multi-mount
/// correctness, gap C): a `controller_id` — when the mount carries one
/// (`vike_core::Mount::controller_id`) — IS the mount id, sanitized exactly like the derived
/// parts so it stays a safe single filename segment; otherwise the legacy `mount_id_of`
/// derivation applies VERBATIM.
///
/// The fallback is what makes this additive: a mount with no controller id (every mount that
/// exists today) derives the identical `{venue}__{symbol}__{interval}` id it always did, so its
/// state sidecar, its journal `mount_id` provenance and its budget keys are all
/// byte-identical. An explicit id exists for the ONE case the derivation cannot express — two
/// strategies mounted on the SAME `(venue, symbol, interval)` triple, which would otherwise share
/// one sidecar file and one identity in the journal.
///
/// `None`, `Some("")` and a whitespace-only id all mean ABSENT (fall back to the derivation): an
/// empty id would sanitize to an empty filename stem, which is not a usable identity.
pub fn mount_id_with(
    controller_id: Option<&str>,
    venue: &str,
    symbol: &str,
    interval: &str,
) -> String {
    match controller_id.map(str::trim).filter(|c| !c.is_empty()) {
        Some(cid) => sanitize(cid),
        None => mount_id_of(venue, symbol, interval),
    }
}

/// Replace every non-alphanumeric char with `_` — keeps the result a safe single filename
/// segment regardless of what the venue/symbol/interval strings contain (e.g. `BTC/USDT`'s `/`,
/// which would otherwise be read as a path separator).
fn sanitize(part: &str) -> String {
    part.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect()
}

#[path = "mount_id_tests.rs"]
#[cfg(test)]
mod mount_id_tests;
