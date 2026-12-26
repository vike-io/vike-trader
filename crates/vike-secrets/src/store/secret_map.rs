//! The credential map and its companions: `CredentialMap`, `StoreReadError` and `CredentialSource`.

use super::*;

/// A credential map. Redacts in `Debug`; never implements `Display`.
///
/// `Debug` shows the KEY NAMES and the count but never a value — the same balance
/// `vike_secrets::credentials::Credentials` strikes with `api_key=***{last4}`. Key names are
/// already public knowledge (they are the `vike_config::settings` registry's whole subject matter);
/// values are the credential.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CredentialMap(BTreeMap<String, String>);

impl CredentialMap {
    pub fn new(map: BTreeMap<String, String>) -> Self {
        CredentialMap(map)
    }

    /// Build from the `HashMap<String, String>` shape the rest of the workspace speaks.
    pub fn from_map(map: HashMap<String, String>) -> Self {
        CredentialMap(map.into_iter().collect())
    }

    /// Hand back the `HashMap<String, String>` every existing credential call site expects. Named
    /// so the call site reads as the deliberate end of redaction that it is.
    pub fn into_map(self) -> HashMap<String, String> {
        self.0.into_iter().collect()
    }

    /// The sorted key names — safe to print, and what `vike-trader secrets ls` shows.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for CredentialMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CredentialMap({} entries: [", self.0.len())?;
        for (i, k) in self.0.keys().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{k}=***")?;
        }
        f.write_str("])")
    }
}

/// The one thing that can go wrong: the store EXISTS and could not be read.
///
/// An ABSENT store is not this — it is [`CredentialSource::None`] and an empty map, which is the live gate
/// (no credentials ⇒ no `demo` or `live` account runs). "Not configured" and "cannot open" must never look
/// the same to an operator, which is the whole reason this type exists.
///
/// Carries the PATH and the OS reason, never file contents — so `Debug`/`Display` are safe to log
/// verbatim, which is the point: an operator has to be able to see "the store did not open" in a
/// daemon log without that log becoming a credential.
#[derive(Debug)]
pub struct StoreReadError {
    /// The file that could not be read.
    pub path: PathBuf,
    /// Why the OS refused.
    pub source: std::io::Error,
}

impl std::fmt::Display for StoreReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "credential store {} could not be read: {}", self.path.display(), self.source)
    }
}

impl std::error::Error for StoreReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Where a resolved credential map came from — the provenance `vike-trader secrets` prints so an
/// operator is never guessing which store is live. The settings database is the only store, so the
/// provenance is that database or nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialSource {
    /// Read from a TABLE in the settings database at this path —
    /// `docs/decisions/0054-settings-move-into-one-database.md`.
    Database(PathBuf),
    /// There is no settings database, so there is no store. An empty map: the live gate (no
    /// credentials ⇒ the account does not run).
    None,
}
