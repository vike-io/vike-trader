//! The credential SCOPE a handle reads under (`CredentialScope`, the no-live-keys rule) and the
//! SCOPED read by declared names (`CredentialKeyScope`): what a process may hold, decided before the store
//! is opened.

use super::*;

// ---------------------------------------------------------------------------------------------
// The NO-LIVE-KEYS scope — a process that may never hold a live or real-money credential
// ---------------------------------------------------------------------------------------------

/// The ONE switch that narrows a process's [`CredentialStore`] to [`CredentialScope::NoLiveKeys`]:
/// `VIKE_NO_LIVE_KEYS`, whose only accepted values are `true` and `false`
/// ([`CredentialScope::parse`]).
///
/// ⚠ **This crate never reads it.** The ROOT reads it once, out of the one environment sweep it
/// owns — `vike_boot` for a booting root, and for one that runs no boot the map the root hands to
/// [`crate::open_credential_store`] — and the parsed [`CredentialScope`] reaches
/// [`CredentialStore::open`]. It replaced the retired `demo` credential-scope word, which only the
/// whole-map door read, so the scope bound one door family; the scope is now a property of the
/// handle, applied below every read it offers.
///
/// It is an environment variable deliberately: it is a property of ONE PROCESS, and the database is
/// shared by every process on the box.
pub const NO_LIVE_KEYS_ENV: &str = "VIKE_NO_LIVE_KEYS";

/// **Which credential rows a [`CredentialStore`] may hand to this process.** A property of the
/// handle, fixed when it is opened, and applied in the STATEMENT of every read the handle offers —
/// the whole map, the declared-name read, the presence read, the account key names and the node
/// keys — so there is no read of credential rows beside it that skips it. (The presence and the key
/// NAME reads select no value, so [`CredentialScope::NoVenueKeys`] leaves them whole.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CredentialScope {
    /// Every row the store holds — the scope of a process nobody narrowed.
    #[default]
    Full,
    /// No LIVE or real-money credential: a row the scope withholds is never selected, so a request
    /// for it reads as ABSENT (the live gate's answer), and the read reports how many names were
    /// withheld. It withholds every credential of an account whose row's tier is `live` — the tier
    /// the operator wrote, never one read out of a name (decision 0156 item 6) — and every row of
    /// the two venue families whose demo is still real money, aster and polymarket.
    /// `crate::db`'s `DEMO_SCOPE_WITHHELD_SQL` is the predicate.
    NoLiveKeys,
    /// **No venue credential VALUE at all** — the scope of the two hubs that hold no venue
    /// connection (the datahub, and the tradehub once its composition no longer needs the venue
    /// half; decision 0146's second reopener, decision 0164). It withholds every `credential` row
    /// filed against an ACCOUNT or a VENUE (`account_id` or `venue_id` set), every row under a roster
    /// venue's name family (`BYBIT_…`, `bybit#…`, `bybit.…`), plus everything
    /// [`CredentialScope::NoLiveKeys`] withholds, so the value of a venue key never becomes a Rust
    /// value in the process. `crate::db`'s `DEMO_SCOPE_WITHHELD_SQL` plus the two venue halves
    /// `withheld_sql` ORs onto it are the predicate. One exception, in a DECLARED-name read only:
    /// the archive download's AWS key pair (`vike_venues::credential_keys::ARCHIVE_DOWNLOAD_KEYS`),
    /// deployment rows whose names open with `DUKASCOPY_` though the key is not Dukascopy's.
    ///
    /// What stays readable: the `account` rows (venue, label, tier, active), the hub keys, the other
    /// DEPLOYMENT rows (the pager's, a data provider's key), the key NAMES an
    /// account owns ([`CredentialStore::account_keys`]), and the PRESENCE reads
    /// ([`CredentialStore::present_names`], [`CredentialStore::account_field_present`]), whose
    /// statement selects a boolean SQLite computes and never the value.
    ///
    /// ⚠ **A deployment value `keys.db` holds is read ONCE, at the boot**: a handle under this scope reads
    /// `settings.db` alone, where such a row holds `crate::IN_KEYS`, so `vike_boot` reads the deployment names its
    /// root declares from `keys.db` before any fence ([`CredentialStore::deployment_keys`]) and holds them
    /// ([`CredentialStore::hold_deployment_keys`]). Every other value `keys.db` holds reads ABSENT under this scope,
    /// never as the placeholder.
    ///
    /// ⚠ **It has NO environment spelling and no parse**: `VIKE_NO_LIVE_KEYS` can only ever select
    /// [`CredentialScope::NoLiveKeys`] or [`CredentialScope::Full`] (decision 0111: a ceiling you
    /// can raise from the environment is not a ceiling). A ROOT chooses this scope in code, through
    /// its `vike_boot::BootSpec` arm, and the choice is a property of the binary, not of the box.
    NoVenueKeys,
}

impl CredentialScope {
    /// **Parse [`NO_LIVE_KEYS_ENV`]'s value, strictly.**
    ///
    /// | value | scope |
    /// |---|---|
    /// | unset (`None`) | [`CredentialScope::Full`] |
    /// | `true`, any letter case | [`CredentialScope::NoLiveKeys`] |
    /// | `false`, any letter case | [`CredentialScope::Full`] |
    /// | anything else — `1`, `yes`, a typo, an empty or blank string, a padded `" true"` | [`CredentialScopeError`] |
    ///
    /// ⚠ A word outside the two is REFUSED rather than guessed at: a process told to hold no live
    /// key that misread the switch as "unset" would hold every one. The root turns the error into a
    /// startup refusal.
    ///
    /// # Errors
    /// [`CredentialScopeError`] for every value but `true` and `false`.
    pub fn parse(value: Option<&str>) -> Result<CredentialScope, CredentialScopeError> {
        match value {
            None => Ok(CredentialScope::Full),
            Some(v) if v.eq_ignore_ascii_case("true") => Ok(CredentialScope::NoLiveKeys),
            Some(v) if v.eq_ignore_ascii_case("false") => Ok(CredentialScope::Full),
            Some(v) => Err(CredentialScopeError { value: v.to_string() }),
        }
    }
}

/// [`CredentialScope::parse`]'s refusal: the value is neither `true` nor `false`. Carries the value,
/// a mode word and never a credential, so it is safe to print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialScopeError {
    /// The value that was refused, verbatim.
    pub value: String,
}

impl std::fmt::Display for CredentialScopeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{NO_LIVE_KEYS_ENV}={:?} is refused: only `true` or `false` is accepted (unset is \
             `false`), so NO credential store was opened rather than a guess at what was meant",
            self.value
        )
    }
}

impl std::error::Error for CredentialScopeError {}

// ---------------------------------------------------------------------------------------------
// The SCOPED read — a process holds only the keys it asked for
// ---------------------------------------------------------------------------------------------

/// **The credential names a process DECLARED it needs**, fixed before the store is opened.
///
/// # Why this exists — blast radius, not access control
///
/// **Owner ruling, 2026-09-16: restrict what a process materialises.** Every subcommand on a box
/// runs as one user with one filesystem view, anything that can open the store can read all of it,
/// and SQLite has no per-table grant — so this prevents no attacker who already has code execution.
/// What it prevents is a process that needs ONE name holding every venue secret the store carries,
/// where a core dump, a panic payload or a future logging bug reaches them all.
/// `docs/decisions/0051-node-keys-live-in-their-own-store.md` names that debt: the datahub's
/// isolation is carried by the PROJECT boundary, and the `backtest` case is *"carried by NEITHER of
/// those… Only the scoped read supplies it."*
///
/// # What it does NOT promise
///
/// It does not police where the names came from, and that is a CHOICE rather than a limit. ⚠ The
/// reason this used to give — *"this crate declares no `vike-*` dependency (see the crate doc), so
/// it cannot see `vike_venues::credential_keys`' enumerators"* — is false since
/// `docs/decisions/0072-vike-secrets-takes-one-vike-edge-and-is-not-split.md` (accepted
/// 2026-09-20): those enumerators ARE reachable. The scope still takes any name, because a caller
/// declaring the names it needs is not the same act as the store deciding which names may exist:
/// the bespoke FX shapes, a venue-scoped setting and a key a venue itself rotated are all legal
/// store contents, and a scope that refused an un-enumerated name would turn a read into a second
/// opinion about the credential grammar. What it fixes is the SET: it is built once, before the read, and after
/// that every lookup is inside it or outside it — which is the property [`CredentialLookup::NotDeclared`]
/// rests on.
///
/// Blank and whitespace-only names are dropped at construction rather than carried: a blank name
/// can match no row, and admitting one would let an empty `const` silently widen nothing while
/// looking like a declaration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CredentialKeyScope {
    names: BTreeSet<String>,
}

impl CredentialKeyScope {
    /// Declare a scope from a caller's name list — a `const` array, a venue crate's own
    /// `*_env_var_names()`, or any iterator of names.
    #[must_use]
    pub fn of<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        CredentialKeyScope {
            names: names
                .into_iter()
                .map(|n| n.as_ref().trim().to_string())
                .filter(|n| !n.is_empty())
                .collect(),
        }
    }

    /// Is `name` inside this scope? The question [`CredentialScopedRead::get`] asks before it answers.
    #[must_use]
    pub fn declares(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// The declared names, sorted. Names only — a scope holds no value and never has.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// The set the database reader binds as parameters.
    pub(crate) fn as_set(&self) -> &BTreeSet<String> {
        &self.names
    }
}

/// **A name asked for that this process never declared** — the state that must never look like an
/// absent credential.
///
/// Carries the name and the declared scope, both of which are key NAMES and therefore safe to
/// print, log and render (the same balance [`CredentialMap`]'s `Debug` strikes). No value can reach
/// this type: it is constructed on the path where no row was ever selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialUndeclaredKey {
    /// The name the caller asked for.
    pub name: String,
    /// What the caller declared instead, sorted.
    pub declared: Vec<String>,
}

impl std::fmt::Display for CredentialUndeclaredKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} was never DECLARED by this process, so the credential store was not asked for it — \
             this is a scope defect, NOT an absent credential. Declared: [{}]",
            self.name,
            self.declared.join(", ")
        )
    }
}

impl std::error::Error for CredentialUndeclaredKey {}

/// **The three states a scoped lookup can be in — and the whole point is that there are THREE.**
///
/// # ⚠ In this workspace ABSENT CREDENTIALS ARE THE LIVE GATE
///
/// An account whose keys cannot be found does NOT RUN, by design and with no error; that is the
/// correct behaviour of an unconfigured install. So a scoped read introduces a new and dangerous shape
/// — a name the caller forgot to declare looks exactly like a name that is not in the store — and a
/// live account would stop running with no error while the operator saw what a fresh install shows.
/// A silent trading outage wearing the costume of a correct default.
///
/// [`Self::NotDeclared`] is how the two are told apart STRUCTURALLY rather than by discipline. It is
/// the same three-state answer the tree already reaches for twice, for the identical reason:
/// `vike_secrets::credentials::StoreHealth` (an empty map from an ABSENT store is not the same
/// event as an empty map from an UNOPENABLE one) and [`crate::AccountRows::Unanswerable`] (*no
/// accounts* is not *cannot answer about accounts*). Collapsing either would read downstream as
/// *this venue has no credentials*.
///
/// # There is deliberately no `Option`-yielding accessor
///
/// [`CredentialScopedRead`] has no `get` that answers `Option<&str>`, and this enum has no method that
/// folds [`Self::NotDeclared`] into `None`. The ONE conversion is [`Self::declared`], which is a
/// `Result` — so a caller that wants an `Option` writes `?`, `expect` or a `match`, and the
/// undeclared arm is a thing it had to look at. That is the cost: every migrated call site handles
/// a third arm it did not handle before.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum CredentialLookup<'a> {
    /// The name was declared and the store holds it.
    Present(&'a str),
    /// The name was declared and the store does not hold it. **This is the live gate** — the same
    /// answer an unconfigured box gives, and the only one a caller may treat as "no credential".
    AbsentFromStore,
    /// The name was NOT declared, so the store was never asked. Not an answer about the store at
    /// all — a defect in the caller's own scope.
    NotDeclared(CredentialUndeclaredKey),
}

impl<'a> CredentialLookup<'a> {
    /// `Ok(Some)` present · `Ok(None)` genuinely absent (the live gate) · `Err` never declared.
    ///
    /// The only conversion out of this enum, and it is a `Result` on purpose — see the type doc.
    ///
    /// # Errors
    /// [`CredentialUndeclaredKey`] when the caller asked for a name outside its own declared scope.
    pub fn declared(self) -> Result<Option<&'a str>, CredentialUndeclaredKey> {
        match self {
            CredentialLookup::Present(v) => Ok(Some(v)),
            CredentialLookup::AbsentFromStore => Ok(None),
            CredentialLookup::NotDeclared(u) => Err(u),
        }
    }

    /// Whether this is the undeclared arm — for a caller that wants to branch without consuming.
    #[must_use]
    pub fn is_undeclared(&self) -> bool {
        matches!(self, CredentialLookup::NotDeclared(_))
    }
}

/// **What a scoped read found: the declared names the store holds, and nothing else.**
///
/// The [`CredentialRead`] findings are carried through unchanged — `source`, `warning`, the handle's
/// `credential_scope`, `withheld` and `health` — because a scoped caller is no less entitled to the
/// store's finding than a whole-table one, and `vike-trader secrets` and every composition root print
/// it from exactly these fields. [`CredentialScopedRead::report`] is where they become log lines.
///
/// The narrowing is a genuinely narrower QUERY: `crate::db::read_table_scoped` binds the declared
/// names and selects no other row. A box with no database answers an empty scope.
#[derive(Clone, PartialEq, Eq)]
pub struct CredentialScopedRead {
    scope: CredentialKeyScope,
    found: BTreeMap<String, String>,
    /// Which store answered — the same value [`CredentialRead::source`] carries.
    pub source: CredentialSource,
    /// The store's permission finding, unchanged from [`CredentialRead::warning`].
    pub warning: Option<StorePermissionWarning>,
    /// The handle's [`CredentialScope`] this read was made under.
    pub credential_scope: CredentialScope,
    /// How many DECLARED names the store holds a row for that [`CredentialScope::NoLiveKeys`]
    /// withheld; `0` under [`CredentialScope::Full`].
    pub withheld: usize,
    /// [`StoreHealth::Unreadable`] when this is the EMPTY answer for a store that would not open
    /// ([`CredentialScopedRead::unreadable`]).
    pub health: StoreHealth,
    // ⚠ `collisions`, the half-done-move finding computed inside the scope, lived here until
    // decision 0095's Task 7 retired the store's fold — see the matching note on [`CredentialRead`].
}

impl CredentialScopedRead {
    /// **The one accessor, and it answers three states** — see [`CredentialLookup`].
    ///
    /// A name outside [`Self::scope`] is [`CredentialLookup::NotDeclared`] whether or not the store holds it:
    /// the store was not asked, so there is nothing to report about it.
    pub fn get(&self, name: &str) -> CredentialLookup<'_> {
        if !self.scope.declares(name) {
            return CredentialLookup::NotDeclared(CredentialUndeclaredKey {
                name: name.to_string(),
                declared: self.scope.names().map(str::to_string).collect(),
            });
        }
        match self.found.get(name) {
            Some(v) => CredentialLookup::Present(v.as_str()),
            None => CredentialLookup::AbsentFromStore,
        }
    }

    /// What this process declared.
    #[must_use]
    pub fn scope(&self) -> &CredentialKeyScope {
        &self.scope
    }

    /// The declared names the store actually holds, sorted. Names only.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.found.keys().map(String::as_str)
    }

    /// How many declared names the store holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.found.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.found.is_empty()
    }

    /// **Hand the declared-and-present pairs to a consumer that speaks `HashMap`** — the bridge for
    /// a caller whose downstream reader was written against the whole map.
    ///
    /// ⚠ It is the END of the three-state distinction, and a caller reaching for it is choosing
    /// that: a `.get` on the returned map answers `None` for an undeclared name exactly as it does
    /// for an absent one. Reach for it only where the declared set is itself the point — the two
    /// polymarket allow-lists, whose scope IS a refusal (`POLY_PRIVATE_KEY` must not leak onto the
    /// proxy path), and a fixed-name reader in another crate whose own constant supplied the scope.
    /// Everywhere else use [`Self::get`].
    #[must_use]
    pub fn into_map(self) -> HashMap<String, String> {
        self.found.into_iter().collect()
    }

    /// The EMPTY answer for a declared scope, from a store that answered with nothing: every
    /// declared name reads [`CredentialLookup::AbsentFromStore`] (the live gate) and an undeclared one still
    /// reads [`CredentialLookup::NotDeclared`]. Readable, unscoped, nothing withheld.
    #[must_use]
    pub fn empty(scope: &CredentialKeyScope, source: CredentialSource) -> Self {
        CredentialScopedRead {
            scope: scope.clone(),
            found: BTreeMap::new(),
            source,
            warning: None,
            credential_scope: CredentialScope::Full,
            withheld: 0,
            health: StoreHealth::Readable,
        }
    }

    /// **The answer for a store that EXISTS and would not open**, for a caller that degrades rather
    /// than refuses: the [`Self::empty`] scope (every declared name the live gate's answer, an
    /// undeclared one still [`CredentialLookup::NotDeclared`], so the two failures stay distinguishable), with
    /// [`StoreHealth::Unreadable`] carrying the error's text for [`Self::report`] to log.
    #[must_use]
    pub fn unreadable(
        scope: &CredentialKeyScope,
        credential_scope: CredentialScope,
        e: &StoreReadError,
    ) -> Self {
        CredentialScopedRead {
            credential_scope,
            health: StoreHealth::Unreadable(e.to_string()),
            ..CredentialScopedRead::empty(scope, CredentialSource::None)
        }
    }

    /// **Log this read's findings** — the one place they become lines, shared with
    /// [`CredentialRead::report`] (see it for the lines and their levels).
    pub fn report(&self) {
        report_findings(self.warning.as_ref(), self.credential_scope, self.withheld, &self.health);
    }
}

impl std::fmt::Debug for CredentialScopedRead {
    /// Key names and counts, never a value — the same contract [`CredentialMap`]'s `Debug` holds, and
    /// it has to be spelled again here because this type carries its own map.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialScopedRead")
            .field("declared", &self.scope.len())
            .field("present", &self.found.keys().collect::<Vec<_>>())
            .field("source", &self.source)
            .finish()
    }
}

/// **The deployment values a `NoVenueKeys` root's boot read from `keys.db`**
/// ([`CredentialStore::hold_deployment_keys`]): what every later read of the handle answers their names from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DeploymentKeysHeld {
    /// The boot's read; on a failed read, [`CredentialScopedRead::unreadable`] over the declared names.
    read: CredentialScopedRead,
    /// The failed read's path, error kind and reason, kept so every later read of a held name fails the same
    /// way (an `io::Error` is not `Clone`). Paths and OS reasons, never a value.
    fault: Option<(PathBuf, std::io::ErrorKind, String)>,
}

impl DeploymentKeysHeld {
    /// The boot read's [`StoreReadError`], built again, or `None` when it read.
    fn fault(&self) -> Option<StoreReadError> {
        self.fault.as_ref().map(|(path, kind, reason)| StoreReadError {
            path: path.clone(),
            source: std::io::Error::new(*kind, reason.clone()),
        })
    }

    /// Lay the held names over a whole-map read: each answers its held value or is absent, and a failed hold
    /// makes the read's health [`StoreHealth::Unreadable`].
    pub(super) fn overlay(&self, read: &mut CredentialRead) {
        let mut map = std::mem::take(&mut read.secrets).into_map();
        for name in self.read.scope.names() {
            match self.read.found.get(name) {
                Some(value) => map.insert(name.to_string(), value.clone()),
                None => map.remove(name),
            };
        }
        read.secrets = CredentialMap::from_map(map);
        if let StoreHealth::Unreadable(_) = &self.read.health {
            read.health = self.read.health.clone();
        }
    }
}

impl CredentialStore {
    /// **The DECLARED credentials and nothing else** — the scoped read, one statement per declared
    /// name, under this handle's [`CredentialScope`].
    ///
    /// | store | answer |
    /// |---|---|
    /// | the settings DATABASE, readable | the declared names it holds, minus any the scope withholds |
    /// | the settings DATABASE, unreadable | [`StoreReadError`] — loud, never "no credentials" |
    /// | no location, or no database | an EMPTY scope, [`CredentialSource::None`] — the live gate |
    ///
    /// The same [`CredentialStore::backend`] decision every other read here makes, so a scoped
    /// reader and a whole-table reader in one process cannot disagree about which store is live.
    /// It answers `credential` rows only; venue settings are
    /// [`crate::venue_setting::VenueSettings`]' (decision 0095). Findings come back as data:
    /// [`CredentialScopedRead::report`] logs them.
    ///
    /// On a handle whose boot held its deployment names ([`Self::hold_deployment_keys`]), a declared name inside
    /// that family answers from the held read and every other name from this read; a held read that failed
    /// answers a request for any of its names with the boot's [`StoreReadError`].
    ///
    /// # Errors
    /// [`StoreReadError`] when a store that exists will not open, or the boot's held read of a declared name
    /// failed.
    pub fn read(&self, keys: &CredentialKeyScope) -> Result<CredentialScopedRead, StoreReadError> {
        let held = self
            .deployment_keys_read
            .as_deref()
            .filter(|held| keys.names().any(|name| held.read.scope.declares(name)));
        if let Some(fault) = held.and_then(DeploymentKeysHeld::fault) {
            return Err(fault);
        }
        let mut read = self.read_declared(keys, |db| {
            crate::db::read_table_scoped(db, crate::db::StoreTable::Credential, keys, self.scope())
        })?;
        if let Some(held) = held {
            for name in keys.names().filter(|name| held.read.scope.declares(name)) {
                match held.read.found.get(name) {
                    Some(value) => read.found.insert(name.to_string(), value.clone()),
                    None => read.found.remove(name),
                };
            }
        }
        Ok(read)
    }

    /// **The boot's ONE read of the deployment names a `NoVenueKeys` root declares**, with `keys.db` attached
    /// (`crate::db::read_table_scoped_values`), under this handle's scope: a row filed against an account or a
    /// venue, or under a venue's name family, is still never selected. `vike_boot` calls it at step 3, before any
    /// fence, and hands the answer to [`Self::hold_deployment_keys`]; no hub calls it after its boot
    /// (`crates/vike-ops/tests/settings_secrets/hub_key_store_gate/venue_value_rule.rs`'s `VALUE_DOORS`).
    ///
    /// # Errors
    /// [`StoreReadError`] when a store that exists will not open.
    pub fn deployment_keys(
        &self,
        keys: &CredentialKeyScope,
    ) -> Result<CredentialScopedRead, StoreReadError> {
        self.read_declared(keys, |db| crate::db::read_table_scoped_values(db, keys, self.scope()))
    }

    /// **Answer `keys` from `read` from now on, on this handle and its clones** — [`Self::read`] for a name in
    /// `keys`, and [`Self::read_all`]'s map. A split store keeps a deployment key's value in `keys.db`, which a
    /// `NoVenueKeys` process may open only at its boot (row 1.3's fence closes it), so `vike_boot` reads the names
    /// its root declares ONCE ([`Self::deployment_keys`]) and hands the process this handle: a key written or
    /// removed after the start is seen at the next start. A failed `read` is kept, not dropped: every later read
    /// of a held name returns the same [`StoreReadError`], and [`Self::read_all`]'s health is
    /// [`StoreHealth::Unreadable`].
    pub fn hold_deployment_keys(
        &mut self,
        keys: &CredentialKeyScope,
        read: Result<CredentialScopedRead, StoreReadError>,
    ) {
        let held = match read {
            Ok(read) => DeploymentKeysHeld { read, fault: None },
            Err(e) => DeploymentKeysHeld {
                read: CredentialScopedRead::unreadable(keys, self.scope(), &e),
                fault: Some((e.path.clone(), e.source.kind(), e.source.to_string())),
            },
        };
        self.deployment_keys_read = Some(std::sync::Arc::new(held));
    }

    /// The scoped read's one shape: `query` the database (a map and its withheld count) into a
    /// [`CredentialScopedRead`] carrying the store's findings, or the empty scope when there is no store.
    fn read_declared(
        &self,
        keys: &CredentialKeyScope,
        query: impl FnOnce(&Path) -> Result<(CredentialMap, usize), crate::db::StoreError>,
    ) -> Result<CredentialScopedRead, StoreReadError> {
        let absent = CredentialScopedRead {
            credential_scope: self.scope(),
            ..CredentialScopedRead::empty(keys, CredentialSource::None)
        };
        self.read_db(absent, |db| {
            let (secrets, withheld) = query(db)?;
            Ok(CredentialScopedRead {
                scope: keys.clone(),
                found: secrets.into_map().into_iter().collect(),
                source: CredentialSource::Database(db.to_path_buf()),
                warning: permission_warning(db),
                credential_scope: self.scope(),
                withheld,
                health: StoreHealth::Readable,
            })
        })
    }

    /// **Which declared names the store holds a NON-BLANK value for — names only**, under this
    /// handle's scope (a withheld name is not present). The presence twin of
    /// [`CredentialStore::read`], on the same backend decision, so a presence question and a value
    /// read in one process cannot disagree about which store is live.
    ///
    /// | store | how it answers |
    /// |---|---|
    /// | the settings DATABASE | `crate::db::read_present_names_scoped`: a bound query whose selected column is a boolean, so no value becomes a Rust value here |
    /// | no location, or no database | an EMPTY set — the live gate, the same answer every declared name gets from an absent store |
    ///
    /// Blank is what every venue reader calls blank (`str::trim` then empty), so "present" here is
    /// what a reader would accept; that reader declares the one non-ASCII residual.
    ///
    /// # Errors
    /// [`StoreReadError`] when a store that EXISTS will not open — never folded into an empty set,
    /// because an unreadable store reported as "nothing stored" sends the operator to store a key
    /// they already stored.
    pub fn present_names(
        &self,
        keys: &CredentialKeyScope,
    ) -> Result<BTreeSet<String>, StoreReadError> {
        self.read_db(BTreeSet::new(), |db| {
            crate::db::read_present_names_scoped(
                db,
                crate::db::StoreTable::Credential,
                keys,
                self.scope(),
            )
        })
    }
}
