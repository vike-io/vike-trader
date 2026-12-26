//! The `account` table as a value: `AccountRow`, `AccountRowMaxExposure`, `AccountRowActiveTier`, `AccountRows` (its
//! per-account and per-venue tier reads), `VenueRow`, `AccountKeys` and readers.

use super::*;

// ---------------------------------------------------------------------------------------------
// Reading the ACCOUNT table
// ---------------------------------------------------------------------------------------------

/// **One account of one venue, as the `account` table holds it** — the row that replaced the key
/// NAME as the answer to *which account is this*.
///
/// The columns are [`crate::schema::DDL`]'s, minus `notes`, and the omission is
/// `docs/superpowers/specs/2026-09-14-the-credential-schema.md` §4.3's rule rather than an
/// oversight: *notes are for humans, and code NEVER reads them — the moment code parses a note it
/// is not a note*, it is an undeclared schema with no validation and no gate. A reader that
/// RETURNED the column would be the invitation to parse it, and a fact code needs gets a column of
/// its own. A human-facing renderer that prints provenance adds it back as a display-only field and
/// argues for itself; nothing on the arming side needs it.
///
/// ⚠ **No value, no secret, no credential — by construction rather than by care.** An account row
/// carries identity and nothing else; the values live in `credential`, which [`read_accounts`]
/// never selects from. That is what makes `Debug` here safe to log verbatim, the same contract
/// [`StoreError`] holds.
///
/// No `Ord`: nothing orders account rows, and `vike_model::MarginMode` ([`AccountRow::margin_mode`]) carries no order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRow {
    /// **The identity** — opaque, and stable **for the life of ONE database file**. The owner's
    /// ruling at the spec's signature is that this is what identifies an account;
    /// [`AccountRow::label`] is not.
    ///
    /// ⚠ **"Permanent, never reused" is the guarantee WITHIN a file, and this doc used to state it
    /// without the qualifier.** The scope is not a technicality — it is the difference between a
    /// number an operator may write down and one they may not:
    ///
    /// * **within a file it is permanent until something REMOVES a row — and since the account
    ///   lifecycle landed, something can.** This bullet used to read *"genuinely permanent"* and
    ///   justified it with *"nothing in this crate ever `UPDATE`s `account.id` or deletes a row"*.
    ///   The first half still holds; the second stopped being true the day [`AccountEdit::Remove`]
    ///   shipped, and the sentence did not move with it. What is left: `crate::schema`'s
    ///   the account create takes its ids from `last_insert_rowid()`, nothing ever `UPDATE`s an id,
    ///   and a credential write names an EXISTING row by its id and never creates one (decision 0156
    ///   item 6) — so an id is stable across restarts and every write this crate performs.
    ///
    ///   ⚠ **This bullet used to end with a REUSE, and stage 4 closed it.** It read: *"`account.id
    ///   INTEGER PRIMARY KEY` carries no `AUTOINCREMENT` (the schema has none anywhere), so SQLite
    ///   hands a new row `max(rowid) + 1`. Delete the row holding the LARGEST id and the next `Add`
    ///   is handed that same number. Concretely: remove account 16, add an account, and the new one
    ///   IS account 16."* The column is
    ///   `INTEGER PRIMARY KEY AUTOINCREMENT` now — the spec's §4.1, landed by §9's stage 4 — so the
    ///   engine keeps a high-water mark in `sqlite_sequence` and a freed id is never handed out
    ///   again for the life of this file. ⚠ **The guarantee rests on every REBUILD of this table
    ///   carrying that mark**, which `crates/vike-secrets/tests/gates/sqlite_sequence/mod.rs` is the
    ///   gate for. The verbs still echo
    ///   the row's credential KEY NAMES before acting (`echo_row`) rather than trusting the number,
    ///   because the bullet below is unchanged;
    /// * **across a RE-CREATED file it is not**, and `AUTOINCREMENT` does not reach this case at
    ///   all: the mark lives in the database FILE, so a file that was deleted takes it with it. A
    ///   re-created store assigns ids in the order the operator creates the accounts again, so the
    ///   same accounts can come back numbered differently.
    ///
    /// ⚠ **That second case is REACHABLE, and this tree documents the route.** The unrecoverable
    /// half-migration ([`StoreErrorKind::SchemaVersion`] with `found == 0`) has exactly one repair and
    /// it is *delete the database and run the migration again*. A `venue_account_id` an operator
    /// wrote against the OLD ids is not carried across that — the column is filled by
    /// [`set_venue_account_id`] and by nothing a migration performs — so after a re-migration the
    /// books are absent, and if they are re-entered from a note that says *account 2 is 1234567*,
    /// account 2 may now be the other broker. **Re-read `vike-trader account ls` and identify
    /// each row again after any re-migration**; the row's own credential key names
    /// ([`read_account_keys`]) are what identify it, never a remembered id.
    pub id: i64,
    /// A `vike_model::VENUES` id.
    pub venue: String,
    /// The account's tier — `vike_model::AccountTier`, the one tier vocabulary (decision 0129), read
    /// out of the column through its one parser.
    ///
    /// ⚠ **This IS the account's mode while [`AccountRow::active`] holds** (decision 0119): an active
    /// row trades at its own tier at the next restart, and nothing above it caps that.
    /// `docs/superpowers/specs/2026-09-22-the-settings-store-plane-design.md` §3.2 composes the two
    /// as `active ? tier : paper`, and [`AccountRows::active_tier`] is that composition over the rows
    /// of one `(venue, label)`. Nothing in a migration rewrites this column.
    pub tier: AccountTier,
    /// The operator's name for the ROLE, and **`None` is the ordinary answer**.
    ///
    /// ⚠ A reader may not synthesise one. An account carries the label its creator wrote, or `NULL`;
    /// two accounts of one `(venue, tier)` need labels to be told apart (decision 0156 item 6:
    /// dukascopy's two demo accounts are two labelled rows), and *`id` is the identity*. Rendering `"DEFAULT"` for a `None` would
    /// put back the string `vike_model::accounts::account_keys::AccountLabel::parse` refuses as reserved, and
    /// rendering an index token would put an identity back into the one column this schema exists
    /// to stop carrying one.
    pub label: Option<String>,
    /// **The BOOK, as the venue names it** — `None` until the venue has been asked.
    ///
    /// ⚠ It is `None` on every row the credential writer mints, not merely on dukascopy's two.
    /// [`crate::schema`]'s module doc states why: §11's steps 3 and 4 are not performed, so the ten
    /// book keys are still `credential` rows carrying their legacy names and nothing folds them
    /// here. A caller that needs one of those books today must read the legacy name; a caller that
    /// reads this column must treat `None` as *not yet known* and never as *this account has no
    /// book*.
    ///
    /// ⚠ **It is no longer `None` on every row of every store**, and the difference is one source
    /// out of three. [`set_venue_account_id`] fills it for a book an OPERATOR supplies, which is
    /// the only way the two dukascopy demo accounts can be told apart at all — their numbers are in
    /// no store and derivable from nothing in one. The other two sources of §4.5 are still owed and
    /// still unwritten: the migration's fold of the ten stored book keys (§11 step 3, sequenced
    /// behind the map renderer §7 requires) and the venue's own handshake (§12). So a `Some` here
    /// means *somebody or something told this store the book*, and this column does not record
    /// which — [`AccountRow::last_verified_at`] is the column that does, and [`BookSource`] is how
    /// [`set_venue_account_id`] is told which of the two it is performing.
    pub venue_account_id: Option<String>,
    /// A sub-account's master. `None` is the ordinary answer and means *not a sub-account*.
    pub parent_id: Option<i64>,
    /// `false` = the operator no longer uses this account, and it does not run. See
    /// [`AccountRows::active_for_venue`] and [`AccountRows::active_tier`].
    pub active: bool,
    /// **Set by a successful authenticated SESSION**, and by nothing else. `None` on every row the
    /// credential writer mints, and on every row an operator has written a book onto by hand.
    ///
    /// ⚠ This doc read *"this column has no writer in the tree today"* until 2026-09-15, and that
    /// is the gap [`BookSource::Handshake`] closes: the writer is [`set_venue_account_id`] under
    /// that arm, reached by a fold of what a venue's own handshake answered. [`BookSource::Operator`]
    /// leaves it untouched, deliberately — see that enum, which carries the whole argument.
    ///
    /// The value is an RFC 3339 instant the CALLER formats
    /// (`vike_model::time::epoch_ms_to_utc_timestamp`); this crate carries no time dependency and
    /// parses nothing here. ⚠ The instant is the HANDSHAKE's, never the fold's — the column answers
    /// *when did this credential last authenticate*, and a fold two days later stamping its own
    /// `now` would answer *when was the CLI run* while looking like the first.
    pub last_verified_at: Option<String>,
    /// **This account's own exposure ceiling**, or `None` = UNBOUNDED (nothing stated).
    ///
    /// It composes by `min` with the box-wide `policy.account_positions_value_max` and can never raise
    /// it. Written by [`AccountEdit::SetMaxExposure`] and by nothing else; a store no writer has
    /// carried since the column was added reads `None` for every row (`account_select`).
    pub max_exposure: Option<AccountRowMaxExposure>,
    /// **This account's own margin leverage** (`account.leverage`), or `None` = nothing stated: the
    /// engine margins every order at 1x, exactly as before the column existed (decision 0181).
    ///
    /// It is the leverage the tradehub's pre-trade BUYING-POWER gate sizes this account's orders
    /// against (`initial_margin = 1 / leverage`) and nothing else: it never moves an exposure ceiling, and it
    /// is applied only after the venue confirmed the figure ([`vike_venues::LEVERAGE_VENUES`]). Written by
    /// [`AccountEdit::SetLeverage`] and by nothing else; a store no writer has carried since the
    /// column was added reads `None` for every row (`account_select`).
    pub leverage: Option<AccountLeverage>,
    /// **The instrument this account's ENGINE is mounted on** (`account.symbol`), or `None` = nothing
    /// stated, and then the account does NOT RUN (`vike_model::ArmingBlock::NoAccountSymbol`): no symbol
    /// is chosen for it in code (decision 0156, amended 2026-11-13). Every row states its own, the
    /// unlabelled one included; a strategy mount that names a LABELLED account still decides that
    /// engine's instrument (`vike_tradehub_core::account_symbols_for`). A venue whose engine is
    /// account-wide (polymarket) needs none. Written by [`AccountEdit::SetSymbol`] and by nothing else;
    /// a store no writer has carried since the column was added reads `None` for every row
    /// (`account_select`).
    pub symbol: Option<String>,
    /// **Whether this is a CASH account** (`account.margin_mode`, decision 0338): `Some(Cash)` makes every symbol
    /// of its engine `vike_model::MarginMode::Cash` at the mount (no short; a buy past the cash refused on paper, on
    /// live only from flat: decision 0338's known gap), `Some(Cross)`
    /// and `None` (nothing stated) keep the margin mode the venue's bridge marks each symbol with. Read once from
    /// the column's word ([`margin_mode_from_column`]); the column's `CHECK` admits no other mode. Written by
    /// [`AccountEdit::SetMarginMode`] and by nothing else; a store no writer has carried since the column was
    /// added reads `None` for every row (`account_select`).
    pub margin_mode: Option<vike_model::MarginMode>,
    /// **The facts this account states about how its engine is mounted** (`account_fact`, by its word:
    /// [`super::AccountFact`]), empty when it states none. Asked through [`AccountRow::fact`]; written by
    /// [`AccountEdit::SetFact`] and by nothing else.
    pub facts: BTreeMap<String, String>,
}

impl AccountRow {
    /// **This row's book in the one compared form**: `vike_model::BookId::new` over
    /// [`AccountRow::venue_account_id`], `None` while the book is not yet known. For COMPARING only;
    /// a value sent to a venue keeps reading the raw column.
    #[must_use]
    pub fn book_id(&self) -> Option<vike_model::BookId> {
        self.venue_account_id.as_deref().and_then(|raw| vike_model::BookId::new(&self.venue, raw))
    }
}

/// **One account's own margin leverage** — the `account.leverage` column's `CHECK` as a type
/// (`1.0 <= x <= 1000.0`, finite). `None` (as `Option<AccountLeverage>`) is "nothing stated" (1x).
///
/// Never `NaN`, which is what makes the `Eq` and `Ord` below sound, as for [`AccountRowMaxExposure`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccountLeverage(f64);

impl AccountLeverage {
    /// The largest figure the column accepts; far above any venue's real maximum, which is the
    /// venue-confirmed bound that actually applies.
    pub const MAX: f64 = 1000.0;

    /// `Some` exactly for a finite figure in `1.0..=1000.0`.
    #[must_use]
    pub fn new(figure: f64) -> Option<Self> {
        (figure.is_finite() && (1.0..=Self::MAX).contains(&figure)).then_some(Self(figure))
    }

    /// The figure.
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }

    /// **The ONE figure a venue that POSTS a whole number is asked to hold**: `floor(min(this
    /// stated figure, policy.leverage_max, the run profile's leverage_max))`, never below 1. The
    /// NODE computes it (the gatewayhub does not know `policy.leverage_max`), so it can only be
    /// LOWER than any of the three inputs, never higher, and it is integral.
    #[must_use]
    pub fn candidate(self, policy_max: Option<f64>, profile_max: Option<f64>) -> f64 {
        // `f64::min` ignores a NaN operand, so a nonsense ceiling can never loosen the figure.
        let lowest = [policy_max, profile_max].into_iter().flatten().fold(self.get(), f64::min);
        lowest.floor().max(1.0)
    }
}

// Sound: `new` refuses `NaN`, the one value that breaks reflexivity.
impl Eq for AccountLeverage {}

impl PartialOrd for AccountLeverage {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for AccountLeverage {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// **One account's own exposure ceiling** — the `account.max_exposure` column's `CHECK` as a type.
/// `None` (as `Option<AccountRowMaxExposure>`) is UNBOUNDED.
///
/// A finite figure `> 0.0` and nothing else, so `NaN` is unrepresentable: that is what makes the
/// `Eq` and `Ord` below sound, and it is why [`AccountRow`] keeps its derives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccountRowMaxExposure(f64);

impl AccountRowMaxExposure {
    /// `Some` exactly for a finite figure `> 0.0`; `None` for zero, a negative, `NaN` or an
    /// infinity — the figures the column's `CHECK` refuses (an infinity it would take, and an
    /// "unbounded" ceiling is spelled `None`, never `inf`).
    #[must_use]
    pub fn new(figure: f64) -> Option<Self> {
        (figure.is_finite() && figure > 0.0).then_some(Self(figure))
    }

    /// The figure.
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

// Sound: `new` refuses `NaN`, the one value that breaks reflexivity.
impl Eq for AccountRowMaxExposure {}

impl PartialOrd for AccountRowMaxExposure {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for AccountRowMaxExposure {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl std::fmt::Display for AccountLeverage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::fmt::Display for AccountRowMaxExposure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// **What the ACTIVE rows of one `(venue, label)` — or of one venue, over every label — state** —
/// the account table's answer to *which mode does this account run in* (decision 0119).
/// [`AccountRows::active_tier`] computes it for one account, [`AccountRows::active_tier_of_venue`] for a
/// venue-scoped tier (decision 0140).
///
/// Paper rows never conflict: an active `paper` row beside an active `demo` one is
/// `Tier(AccountTier::Demo)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountRowActiveTier {
    /// No row of this venue carries this label (for the venue-wide read: no row of this venue).
    NoRow,
    /// Rows exist and none is active.
    Inactive,
    /// The single non-paper tier among the active rows, else [`AccountTier::Paper`]. Several active
    /// rows of the SAME tier are fine (dukascopy's two demo books).
    Tier(AccountTier),
    /// Two or more NON-paper tiers are active: the caller mounts paper and says so.
    Conflict,
}

/// **Why a store cannot answer the account question AT ALL** — which is a different answer from
/// *this store holds no accounts*.
///
/// The distinction is the whole reason [`AccountRows`] is an enum. [`crate::store::StoreBackend`] is a
/// per-RUN choice and a box with no settings database has no `account` table on it; collapsing
/// that into an empty list would hand every caller the sentence *this venue has no accounts* about
/// a box that has no store to ask. That is the shape of the failure §1 of the spec is about — a store answering confidently about something it
/// cannot see — and it is the same posture this crate already takes between an ABSENT store (the
/// live gate, an empty map) and one that EXISTS and will not open ([`StoreReadError`], loud).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountRowsUnknown {
    /// [`crate::store::StoreBackend::Absent`] — there is no settings database on this box, so there is
    /// no store at all: no `account` table and no credentials.
    NoStore {
        /// The settings database that is not there.
        db: PathBuf,
    },
}

impl std::fmt::Display for AccountRowsUnknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccountRowsUnknown::NoStore { db } => write!(
                f,
                "there is no settings database at {} — it is the only credential store, so this \
                 box has no accounts and no credentials; {}",
                db.display(),
                crate::store::CREATE_STORE_REMEDY
            ),
        }
    }
}

/// **What a store can say about the accounts it holds.**
///
/// Two arms and not an `Option<Vec<_>>`, because the caller that merges them is the caller this
/// type exists to stop: [`AccountRows::Known`] with an empty vector is *the table is there and holds
/// nothing*, and [`AccountRows::Unanswerable`] is *this store cannot be asked*. See
/// [`AccountRowsUnknown`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountRows {
    /// The store carries an `account` table and these are its rows, **`id`-ordered** — every row,
    /// inactive ones included, because filtering is the caller's decision and a silent one here
    /// would retire an account nobody asked to retire.
    Known(Vec<AccountRow>),
    /// The store has no `account` table. Carries WHICH store, and why.
    Unanswerable(AccountRowsUnknown),
}

impl AccountRows {
    /// The rows, or `None` when the store could not be asked.
    #[must_use]
    pub fn known(&self) -> Option<&[AccountRow]> {
        match self {
            AccountRows::Known(rows) => Some(rows),
            AccountRows::Unanswerable(_) => None,
        }
    }

    /// Why the store could not be asked, or `None` when it answered.
    #[must_use]
    pub fn unanswerable(&self) -> Option<&AccountRowsUnknown> {
        match self {
            AccountRows::Known(_) => None,
            AccountRows::Unanswerable(why) => Some(why),
        }
    }

    /// **Every ACTIVE account of one venue**, `id`-ordered — or `None` when the store could not be
    /// asked.
    ///
    /// ⚠ `Some(&[])` and `None` are DIFFERENT ANSWERS and a caller may not merge them: the first
    /// is *this store knows its accounts and this venue has none*, the second is *ask the key
    /// names instead*. The `active` filter is in the NAME rather than behind a flag, so a call site
    /// cannot arm a retired account by forgetting an argument; [`AccountRows::Known`] is where a
    /// caller that genuinely wants the inactive rows goes.
    #[must_use]
    pub fn active_for_venue(&self, venue: &str) -> Option<Vec<&AccountRow>> {
        Some(self.known()?.iter().filter(|a| a.active && a.venue == venue).collect())
    }

    /// **The mode the rows of one `(venue, label)` state** — or `None` when the store could not be
    /// asked ([`AccountRows::Unanswerable`]). `label` is `None` for the DEFAULT (unlabelled) account and
    /// matches only rows whose `label` is NULL.
    ///
    /// See [`AccountRowActiveTier`] for the four answers. Only ACTIVE rows state a tier; a `paper` row never
    /// conflicts with a non-paper one.
    #[must_use]
    pub fn active_tier(&self, venue: &str, label: Option<&str>) -> Option<AccountRowActiveTier> {
        let rows = self.known()?;
        Some(fold_active_tier(
            rows.iter().filter(|a| a.venue == venue && a.label.as_deref() == label),
        ))
    }

    /// **The mode the rows of one VENUE state, over EVERY label** — [`AccountRows::active_tier`]
    /// with the label filter removed, or `None` when the store could not be asked.
    ///
    /// The read behind a venue-scoped tier (`vike_venues::TierScope::Venue`, decision 0140): for
    /// ibkr an unlabelled `demo` row and a labelled `live` one are ONE [`AccountRowActiveTier::Conflict`],
    /// because the box rides one IBKR session. The four answers and the paper rule are
    /// [`AccountRowActiveTier`]'s, unchanged; only the row set widens.
    #[must_use]
    pub fn active_tier_of_venue(&self, venue: &str) -> Option<AccountRowActiveTier> {
        let rows = self.known()?;
        Some(fold_active_tier(rows.iter().filter(|a| a.venue == venue)))
    }

    /// **The tightest exposure ceiling among the ACTIVE rows of one `(venue, label)`** — `None` =
    /// UNBOUNDED, which is also the answer when no active row states one or the store could not be
    /// asked. `label` as [`AccountRows::active_tier`].
    #[must_use]
    pub fn max_exposure_of(
        &self,
        venue: &str,
        label: Option<&str>,
    ) -> Option<AccountRowMaxExposure> {
        self.known()?
            .iter()
            .filter(|a| a.active && a.venue == venue && a.label.as_deref() == label)
            .filter_map(|a| a.max_exposure)
            .min()
    }

    /// **The LOWEST leverage stated by the ACTIVE rows of one `(venue, label)`** — `None` = nothing
    /// stated (1x), which is also the answer when the store could not be asked. The lowest, so that
    /// two rows of one book can never leave the engine on the larger figure. `label` as
    /// [`AccountRows::active_tier`].
    #[must_use]
    pub fn leverage_of(&self, venue: &str, label: Option<&str>) -> Option<AccountLeverage> {
        self.known()?
            .iter()
            .filter(|a| a.active && a.venue == venue && a.label.as_deref() == label)
            .filter_map(|a| a.leverage)
            .min()
    }

    /// **The margin mode the ACTIVE rows of one `(venue, label)` state** (decision 0338) — `None` = nothing
    /// stated (the bridge's marks), which is also the answer when the store could not be asked. `Cash` when any
    /// one row says it, so two rows of one book can never leave the engine on the looser mode. `label` as
    /// [`AccountRows::active_tier`].
    #[must_use]
    pub fn margin_mode_of(
        &self,
        venue: &str,
        label: Option<&str>,
    ) -> Option<vike_model::MarginMode> {
        let mut stated = self
            .known()?
            .iter()
            .filter(|a| a.active && a.venue == venue && a.label.as_deref() == label)
            .filter_map(|a| a.margin_mode);
        let first = stated.next()?;
        Some(
            if first == vike_model::MarginMode::Cash
                || stated.any(|m| m == vike_model::MarginMode::Cash)
            {
                vike_model::MarginMode::Cash
            } else {
                first
            },
        )
    }

    /// **The symbol the ACTIVE row of one `(venue, label)` at `tier` states for its engine**
    /// (`account.symbol`), or `None` when that row states none, there is no such row, or the store could not be
    /// asked. `label` as [`AccountRows::active_tier`]. Several rows at one tier (dukascopy's books,
    /// `crate::account_directory::SEVERAL_BOOKS`): the LOWEST id's, the row the mount picks.
    #[must_use]
    pub fn stated_symbol(
        &self,
        venue: &str,
        label: Option<&str>,
        tier: AccountTier,
    ) -> Option<&str> {
        self.known()?
            .iter()
            .filter(|a| {
                a.active && a.venue == venue && a.label.as_deref() == label && a.tier == tier
            })
            .min_by_key(|a| a.id)?
            .symbol
            .as_deref()
    }

    /// **Every address two or more ACTIVE rows answer** (decision 0274): `(venue, label, ids)` for
    /// each `<venue>/<LABEL>` (`DEFAULT` for no label) that more than one active row of the venue
    /// carries, at any tier, venue- and label-ordered, ids ascending. Empty when the store could
    /// not be asked. The writer refuses to make such a pair (`edit_account`'s
    /// `StoreErrorKind::AccountLabelInUse`); a store that already holds one is read exactly as it is,
    /// never refused or rewritten, and this is what a root WARNS with.
    #[must_use]
    pub fn shared_addresses(&self) -> Vec<(String, String, Vec<i64>)> {
        let mut by: BTreeMap<(&str, &str), Vec<i64>> = BTreeMap::new();
        for a in self.known().unwrap_or_default().iter().filter(|a| a.active) {
            let label = a.label.as_deref().unwrap_or(RESERVED_DEFAULT_LABEL);
            by.entry((a.venue.as_str(), label)).or_default().push(a.id);
        }
        by.into_iter()
            .filter(|(_, ids)| ids.len() > 1)
            .map(|((venue, label), ids)| (venue.to_string(), label.to_string(), ids))
            .collect()
    }
}

/// The ONE fold from a set of rows to an [`AccountRowActiveTier`] — [`AccountRows::active_tier`] and
/// [`AccountRows::active_tier_of_venue`] differ only in the rows they hand it.
pub(super) fn fold_active_tier<'a>(
    rows: impl Iterator<Item = &'a AccountRow>,
) -> AccountRowActiveTier {
    let mut any = false;
    let mut stated: Option<AccountTier> = None;
    let mut paper = false;
    for row in rows {
        any = true;
        if !row.active {
            continue;
        }
        if row.tier == AccountTier::Paper {
            paper = true;
            continue;
        }
        match stated {
            None => stated = Some(row.tier),
            Some(tier) if tier == row.tier => {}
            Some(_) => return AccountRowActiveTier::Conflict,
        }
    }
    match (any, stated, paper) {
        (false, ..) => AccountRowActiveTier::NoRow,
        (true, Some(tier), _) => AccountRowActiveTier::Tier(tier),
        (true, None, true) => AccountRowActiveTier::Tier(AccountTier::Paper),
        (true, None, false) => AccountRowActiveTier::Inactive,
    }
}

/// **Every row of the `account` table** — the reader that asks the DATABASE which accounts exist,
/// rather than parsing them out of credential key names.
///
/// The twin of [`read_table`] for the third table, and deliberately the same shape: the WHOLE
/// table, because a per-venue `SELECT` would be a second query shape for callers to reason about
/// and the table is sixteen rows on the live box. Filtering is [`AccountRows::active_for_venue`], over
/// the rows this returned.
///
/// # What it never does
///
/// * **It never touches `credential`.** No value of any kind is selected, so no error, no `Debug`
///   and no log line reachable from here can become a credential.
/// * **It never writes.** [`open_for_read`] opens `SQLITE_OPEN_READ_ONLY` and creates nothing —
///   which matters more here than usual, because a reader that could create the file would turn
///   *this box has no database* into *this box has an empty database*, and under
///   [`crate::store::StoreBackend`] that is the difference between a box with no store and a box
///   answered by an empty store nobody created on purpose.
/// * **It never answers `Known(vec![])` for a store that has no table.** See [`AccountRowsUnknown`].
#[cfg_attr(not(feature = "test-support"), expect(unreachable_pub))]
pub fn read_accounts(path: &Path) -> Result<AccountRows, StoreError> {
    let conn = open_for_read(path)?;
    // ⚠ `ORDER BY id` and not by `(venue, tier)`: `id` is the identity (the owner's ruling), it is
    // monotonic per INSERT, and it is the one column guaranteed present and distinct on every row —
    // so the order is stable across boxes and across runs, which a nullable `label` is not.
    // ⚠ The statement head is [`account_select`]'s, which is where `max_exposure`'s absence on a store
    // older than that column, and the venue link's shape, are handled — once, for all three
    // readers. This one is the reader `vike-trader account ls` reaches, on a box that may never
    // have written since migrating, so it may meet a store no writer has carried onto `venue_id`.
    let select = account_select(&conn).map_err(|e| StoreError::sql(path, e))?;
    let mut stmt =
        conn.prepare(&format!("{select} ORDER BY a.id")).map_err(|e| StoreError::sql(path, e))?;
    let rows = stmt.query_map([], account_from_row).map_err(|e| StoreError::sql(path, e))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| StoreError::sql(path, e))?);
    }
    super::fact::load_facts(&conn, &mut out).map_err(|e| StoreError::sql(path, e))?;
    Ok(AccountRows::Known(out))
}

/// One row of the `venue` table: the roster venue's identity in this store, its key, and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VenueRow {
    /// `venue.id` — the number every venue link in this store names.
    pub id: i64,
    /// The roster key (`binance`, `ctrader`) — the ADDRESS a human types and the wire carries.
    pub name: String,
    /// The venue's own spelling (`Binance`, `cTrader`). `None` on a store no writer has carried
    /// since the column was added; a reader shows [`VenueRow::name`] then.
    ///
    /// ⚠ **A NULL stays NULL.** The seed spelling is written ONCE per row — when the column is added,
    /// and when a roster venue's row is inserted — and no later write refills it, so a title somebody
    /// cleared stays cleared and the reader shows the key. That is deliberate (a refill would be the
    /// rewrite-on-every-write the owner ruled out), and
    /// `crates/vike-secrets/tests/accounts/venue_titles.rs`'s `a_title_the_operator_cleared_is_never_refilled`
    /// pins it.
    pub title: Option<String>,
}

/// **Every row of the `venue` table**, id-ordered. Read-only. An absent database, or one that
/// predates the table, answers an empty list: a node with no store has no venues to name.
pub fn read_venues(path: &Path) -> Result<Vec<VenueRow>, StoreError> {
    if !database_present(path)? {
        return Ok(Vec::new());
    }
    let conn = open_for_read(path)?;
    let present: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'venue')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::sql(path, e))?;
    if !present {
        return Ok(Vec::new());
    }
    let title = match crate::settings::has_column(&conn, "venue", "title")
        .map_err(|e| StoreError::sql(path, e))?
    {
        true => "title",
        false => "NULL",
    };
    let mut stmt = conn
        .prepare(&format!("SELECT id, name, {title} FROM venue ORDER BY id"))
        .map_err(|e| StoreError::sql(path, e))?;
    let rows = stmt
        .query_map([], |r| Ok(VenueRow { id: r.get(0)?, name: r.get(1)?, title: r.get(2)? }))
        .map_err(|e| StoreError::sql(path, e))?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| StoreError::sql(path, e))
}

/// **What tells one account row from another when the row itself does not** — the credential key
/// NAMES it owns, and the owner PREFIXES those names imply.
///
/// # Why a listing needs this at all
///
/// `(id, venue, tier, label, venue_account_id)` is the whole of an [`AccountRow`], and for the pair
/// this schema's hardest case is about — dukascopy's two demo rows, `(dukascopy, demo, NULL)`
/// twice over, both books `NULL` until somebody writes them — every one of those cells is
/// IDENTICAL except `id`. A listing built from [`AccountRow`] alone therefore renders the two rows the
/// operator must tell apart as two indistinguishable lines differing by an opaque integer, and
/// [`set_venue_account_id`] addresses a row by exactly that integer. There is no way to choose.
///
/// The discriminating fact is already in the store and is not in the `account` table: each row's
/// own `credential` rows carry their LEGACY NAMES (§4.1 of
/// `docs/superpowers/specs/2026-09-14-the-credential-schema.md`: *`name` is the only record*), so
/// `DUKASCOPY_DEMO1_LOGIN` belongs to one row and `DUKASCOPY_DEMO2_LOGIN` to the other. That is
/// what an operator recognises, and it is what this type carries.
///
/// # ⚠ NAMES ONLY — never a value, and structurally so
///
/// [`read_account_keys`] selects `name` and `field` and nothing else. `credential.value` is not in
/// the statement, so no row, no `Debug`, no error and no rendering reachable from this type can be
/// a credential — the same construction [`AccountRow`] holds by never touching the table at all.
/// A caller may print every field of this verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccountKeys {
    /// The OWNER PREFIXES — each credential name with its own `field` suffix removed, deduplicated
    /// and sorted. `DUKASCOPY_DEMO1_`, `BINANCE_LIVE_`.
    ///
    /// A DISPLAY of the names, and nothing reads an identity out of it: an account's credentials are
    /// filed against its `id` (decision 0156 item 6).
    ///
    /// ⚠ **More than one is normal, not a fault.** An older store's rows carry the names they were
    /// written under, and a row added later carries the writer's own name, so one account can show
    /// two prefixes; both belong on the row, and neither means anything to a reader.
    ///
    /// Empty when no live credential row names this account — an account row can outlive the last
    /// key that created it, and an empty list says so rather than pretending.
    pub prefixes: Vec<String>,
    /// Every live credential key NAME filed against this account, sorted.
    ///
    /// The evidence behind [`AccountKeys::prefixes`], for the case where a prefix is not enough —
    /// and the thing an operator actually recognises from their own key names.
    pub names: Vec<String>,
}

/// **The credential key NAMES each `account` row owns** — the discriminator [`read_accounts`]
/// cannot return, keyed by [`AccountRow::id`].
///
/// See [`AccountKeys`] for what this is for and why a listing is unusable without it. A row with no
/// live credential rows is simply absent from the map; a caller renders that as an empty
/// [`AccountKeys`] (which is its [`Default`]).
///
/// # What it never does
///
/// * **It never selects a value.** The statement is `SELECT name, field, account_id FROM
///   credential`, so a credential value is not merely omitted from the result — it is not read.
/// * **It never writes**, and it never creates: [`open_for_read`]'s `SQLITE_OPEN_READ_ONLY`, for
///   the reason spelled at [`read_accounts`].
/// * **It skips SUPERSEDED rows** (`superseded_at IS NULL`) — a name that has been rotated out
///   is not evidence about who the row is today.
/// * **It honours the handle's scope.** Under `crate::CredentialScope::NoLiveKeys` a name the
///   withheld-name predicate matches is not selected, exactly as the value readers in
///   `crate::db::read` leave it out: a key NAME is a credential row too, and the scope binds every
///   read of that table. Under `Full` the statement is the one it always was, and under
///   `crate::CredentialScope::NoVenueKeys` too (that scope keeps a VALUE out of the process; a name
///   is not one).
#[cfg_attr(not(feature = "test-support"), expect(unreachable_pub))]
pub fn read_account_keys(
    path: &Path,
    scope: crate::store::CredentialScope,
) -> Result<BTreeMap<i64, AccountKeys>, StoreError> {
    let conn = open_for_read(path)?;
    let scoped = match scope {
        // `NoVenueKeys` withholds VALUES, and this statement selects names alone: the key names an
        // account owns are what the tradehub's account plane lists, and they stay readable.
        crate::store::CredentialScope::Full | crate::store::CredentialScope::NoVenueKeys => {
            String::new()
        }
        crate::store::CredentialScope::NoLiveKeys => format!(" AND NOT {DEMO_SCOPE_WITHHELD_SQL}"),
    };
    let mut stmt = conn
        .prepare(&format!(
            "SELECT name, field, account_id FROM credential \
             WHERE superseded_at IS NULL AND account_id IS NOT NULL{scoped} ORDER BY name"
        ))
        .map_err(|e| StoreError::sql(path, e))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
        })
        .map_err(|e| StoreError::sql(path, e))?;

    let mut out: BTreeMap<i64, AccountKeys> = BTreeMap::new();
    let mut prefixes: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
    for row in rows {
        let (name, field, id) = row.map_err(|e| StoreError::sql(path, e))?;
        // A display of the name less its field — see `AccountKeys::prefixes`. A name whose
        // `field` is not its suffix yields no prefix, and the NAME below still carries it.
        if let Some(prefix) = name.strip_suffix(field.as_str()) {
            prefixes.entry(id).or_default().insert(prefix.to_string());
        }
        out.entry(id).or_default().names.push(name);
    }
    for (id, set) in prefixes {
        out.entry(id).or_default().prefixes = set.into_iter().collect();
    }
    Ok(out)
}

/// **The `account` statement HEAD every [`AccountRow`] reader selects through — projection, table
/// alias and venue join together — and the ONE place `max_exposure`'s absence and the venue link's
/// shape are handled.** A caller appends only its `WHERE`/`ORDER BY` tail, over the alias `a`.
///
/// ⚠ `crate::schema::DDL` is `CREATE TABLE IF NOT EXISTS`, so `max_exposure` reaches an EXISTING
/// store through `crate::db::ensure_venue_rows`' `ALTER TABLE` and not before — and the READ-ONLY
/// readers cannot `ALTER`: the daemon reads its accounts read-only at boot, before any writer has
/// run. A reader naming the column unconditionally would answer a bare `no such column`, which the
/// mount takes as an unreadable store and runs no account. So the column is selected
/// where the store has it and `NULL` (UNBOUNDED) where it does not — a probe of the store's SHAPE,
/// not a fallback to old data (`docs/decisions/0117-there-are-no-migrations.md` converts nothing
/// and this converts nothing). Every column is selected by NAME, so an older store's dead `armed`
/// column changes nothing.
///
/// ⚠ **The venue is read by its NUMBER** (`crate::schema::VenueLink`), and that is why this is a
/// whole statement head rather than the column list it used to be: the number needs a join, and a
/// projection a caller could select from without the join would have no venue name to select.
///
/// One function rather than three `match`es because the three statements differ only in their
/// `WHERE`/`ORDER BY` tail: a per-site copy is a second answer to *is the column there*, and the
/// one that got copied wrong would be the one inside the account VERBS.
pub(super) fn account_select(conn: &Connection) -> rusqlite::Result<String> {
    let max_exposure = if crate::settings::has_column(conn, "account", "max_exposure")? {
        "a.max_exposure"
    } else {
        "NULL"
    };
    // `account.leverage` (decision 0181): the same shape probe, for the same reason.
    let leverage = if crate::settings::has_column(conn, "account", "leverage")? {
        "a.leverage"
    } else {
        "NULL"
    };
    // `account.symbol`: the same shape probe, for the same reason.
    let symbol =
        if crate::settings::has_column(conn, "account", "symbol")? { "a.symbol" } else { "NULL" };
    // `account.margin_mode` (decision 0338): the same shape probe, for the same reason.
    let margin_mode = if crate::settings::has_column(conn, "account", "margin_mode")? {
        "a.margin_mode"
    } else {
        "NULL"
    };
    let link = crate::schema::VenueLink::of(conn, "account", "a")?;
    Ok(format!(
        "SELECT a.id, {}, a.tier, a.label, a.venue_account_id, a.parent_id, a.active, \
         a.last_verified_at, {max_exposure}, {leverage}, {symbol}, {margin_mode} FROM account a {}",
        link.name, link.join
    ))
}

/// One row of [`account_select`], as an [`AccountRow`]. The mapper and the projection move together.
pub(super) fn account_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccountRow> {
    Ok(AccountRow {
        id: r.get(0)?,
        venue: r.get(1)?,
        tier: crate::schema::tier_from_column(2, &r.get::<_, String>(2)?)?,
        label: r.get(3)?,
        venue_account_id: r.get(4)?,
        parent_id: r.get(5)?,
        // `STRICT` types the flag INTEGER and the DDL's `CHECK (active IN (0, 1))` is what makes
        // this comparison exact rather than a truthiness convention.
        active: r.get::<_, i64>(6)? != 0,
        last_verified_at: r.get(7)?,
        // ⚠ A stored figure `AccountRowMaxExposure::new` refuses cannot exist under the column's `CHECK`
        // (`NULL` or `> 0.0`; `STRICT` `REAL` holds no `NaN`). The one value it could still meet is
        // an infinity, which is read as `None` (UNBOUNDED) — the same answer the figure means.
        max_exposure: r.get::<_, Option<f64>>(8)?.and_then(AccountRowMaxExposure::new),
        // Read through the type, so a figure outside the column's `CHECK` (which cannot be stored)
        // reads as `None`, the 1x answer, and never as a leverage.
        leverage: r.get::<_, Option<f64>>(9)?.and_then(AccountLeverage::new),
        symbol: r.get(10)?,
        // Read through the word, so a word outside the column's `CHECK` (which cannot be stored) reads as
        // `None`, nothing stated.
        margin_mode: r.get::<_, Option<String>>(11)?.as_deref().and_then(margin_mode_from_column),
        // The `account_fact` rows are a second statement's (`super::fact::load_facts`).
        facts: BTreeMap::new(),
    })
}

/// **`account.margin_mode`'s word as the mode it names** (decision 0338): `Cash` and `Cross`, the type's own
/// spelling and the two the column's `CHECK` admits, and `None` for any other. The ONE reading of the column.
#[must_use]
pub fn margin_mode_from_column(word: &str) -> Option<vike_model::MarginMode> {
    match word {
        "Cash" => Some(vike_model::MarginMode::Cash),
        "Cross" => Some(vike_model::MarginMode::Cross),
        _ => None,
    }
}

/// **The word `account.margin_mode` stores for `mode`**, the inverse of [`margin_mode_from_column`]: the type's
/// own variant name, its ONE spelling everywhere. `Isolated` is spelled too, and no writer stores it
/// ([`super::AccountEdit::SetMarginMode`] refuses it, the column's `CHECK` behind it): no account is isolated.
#[must_use]
pub fn margin_mode_column_word(mode: vike_model::MarginMode) -> &'static str {
    match mode {
        vike_model::MarginMode::Cash => "Cash",
        vike_model::MarginMode::Cross => "Cross",
        vike_model::MarginMode::Isolated => "Isolated",
    }
}

#[path = "leverage_candidate_tests.rs"]
#[cfg(test)]
mod leverage_candidate_tests;
