//! The error vocabulary: `StoreTable`, `StoreError`, `StoreErrorKind` (every refusal) and their conversions.

use super::open::BUSY_TIMEOUT;
use super::*;

/// The two credential namespaces, as tables.
///
/// A closed enum rather than a `&str` parameter on purpose: the table name is interpolated into SQL
/// (SQLite cannot bind an identifier), so making it impossible to name a table that is not one of
/// these two is what keeps that interpolation safe by construction rather than by review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StoreTable {
    /// Venue credentials — everything the credential store holds today.
    Credential,
    /// The hub keys `docs/decisions/0051-node-keys-live-in-their-own-store.md` split out.
    ///
    /// Named `NodeKey`, and its table `node_key`, until
    /// `docs/decisions/0166-mount-goes-and-node-splits-into-hub-and-runtime.md` renamed both (the
    /// operator renames the table by hand; no code reads the old name).
    HubKey,
}

impl StoreTable {
    /// The SQL identifier. A `&'static str` from a closed enum — never operator input.
    #[must_use]
    pub fn sql_name(self) -> &'static str {
        match self {
            StoreTable::Credential => "credential",
            StoreTable::HubKey => "hub_key",
        }
    }

    /// The other one. Used by [`upsert_rows`]'s two-namespace check.
    #[must_use]
    pub(super) fn other(self) -> StoreTable {
        match self {
            StoreTable::Credential => StoreTable::HubKey,
            StoreTable::HubKey => StoreTable::Credential,
        }
    }
}

impl std::fmt::Display for StoreTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.sql_name())
    }
}

/// The database did not open, did not answer, or is not this schema.
///
/// Carries the PATH and a reason, **never a row value** — every variant below is built from a path,
/// a table name, a key NAME or an engine error, and no arm of its `Display` formats a credential.
/// Same contract as [`StoreReadError`], and for the same reason: an operator has to be able to read
/// "the store did not open" out of a daemon log without that log becoming a credential.
#[derive(Debug)]
pub struct StoreError {
    /// The database file.
    pub path: PathBuf,
    /// What went wrong.
    pub kind: StoreErrorKind,
}

/// Why [`StoreError`].
#[derive(Debug)]
pub enum StoreErrorKind {
    /// Creating `settings/db` or pre-creating the database file at its mode failed, or the
    /// filesystem would not say whether the database is there at all (`database_present`).
    Io(std::io::Error),
    /// The engine refused: open, pragma, prepare, or a statement.
    Sqlite(rusqlite::Error),
    /// `PRAGMA journal_mode = DELETE` was set and the engine answered something else. Treated as an
    /// error rather than shrugged at, because a WAL database in `settings/db` is the one shape
    /// 0054's constraint 1 was amended to forbid, and it announces itself only as sidecar files
    /// nobody looks at.
    JournalMode {
        /// What the engine said it was using.
        answered: String,
    },
    /// A database exists at this path and is not this schema. Never downgraded to an empty map.
    SchemaVersion {
        /// `PRAGMA user_version` as read.
        found: i64,
        /// [`SCHEMA_VERSION`].
        expected: i64,
    },
    /// A WRITE would have given a name a second namespace: it is already a row in the other table.
    ///
    /// The static predicate, enforced on the write path — a name has ONE home
    /// (`docs/decisions/0051-node-keys-live-in-their-own-store.md`), and a writer that could create
    /// a second one would break the invariant the two tables exist to buy while every reader stayed
    /// green.
    WrongTable {
        /// The key name. Never its value.
        key: String,
        /// Where the name already is.
        found_in: StoreTable,
        /// Where this write wanted to put it.
        wanted: StoreTable,
    },
    /// A WRITE reached the database's path and found nothing there — it was REMOVED between the
    /// moment [`crate::store::save_credentials_to_store`] chose the backend and the moment
    /// [`upsert_rows`] opened it.
    ///
    /// **The write is refused, and nothing is created**: the open carries no create flag. See
    /// [`upsert_rows`]' invariant section for why creating it instead — which is what this code did
    /// until it was measured — retires every other key on the box.
    VanishedDatabase,
    /// **A split store does not match what it was copied from** (row 1.2, `crate::split_store_in`'s check: of a new split
    /// against `vike.db`, of row 1.3's copy against the table it copied, and at every start while the mirror ran, when
    /// an older build wrote `vike.db` after the split or a write missed the mirror). The start is
    /// refused and NOTHING is repaired. `table` names where, `why` how (counts or contents, never a value).
    SplitDiverged { table: String, why: String },
    /// **A table's rebuild copied rows that do not verify** (`symbol_set`'s per-user names, decision 0117's amendment of
    /// 2026-12-10, `crate::symbol_set`'s module doc; `access_key`'s `CHECK`, its amendment of 2026-12-11): the counts,
    /// or rows compared both ways, differ. The rebuild is rolled back, the table is as it was, the start (or the write)
    /// is refused, and nothing is repaired.
    RebuildDiverged { table: &'static str, before: i64, copied: i64, differing: i64 },
    /// **A `keys.db` a first split left between its two renames is not what a split of `vike.db` builds now**
    /// (`crate::split_store_in`, which builds it again): its stamp, tables or rows differ, so it may hold something
    /// newer than `vike.db`. Nothing is split and neither file is touched; the operator compares them.
    SplitKeysLeftover,
    /// **A split store's `settings.db` is missing while its `keys.db` is here** (`crate::database_present`, the probe
    /// every opener and `crate::split_store_in` ask): `vike.db` stopped at the mirror's switch (2026-12-11), so a split
    /// rebuilt from it would silently roll every setting, account and `policy.*` row back to then. Refused, and neither
    /// store file is touched; the operator restores `settings.db` from the nightly copies. A first split killed between
    /// its renames (its `settings.db.split-partial` beside `keys.db`) is the one case the split builds again instead
    /// (`crate::split_store_in`'s module doc).
    SettingsDbMissing,
    /// **Neither file of a split store is here and a nightly copy only a split store makes is in
    /// `settings/db/backups/`**, `vike.db` there or not (`crate::database_present` and every open of `vike.db`): the
    /// store was split and lost BOTH files. `vike.db` stopped at the split, so splitting it again would roll every
    /// setting, account and `policy.*` row back as [`StoreErrorKind::SettingsDbMissing`]'s rebuild would, and an empty
    /// store created in their place would be copied each night until the good copies aged out. Refused before anything
    /// is opened, created or removed; the operator restores both files from the nightly copies.
    SplitStoreLost {
        /// The newest such copy (`settings.db.<day>`, else `keys.db.<day>`): the proof, and where a restore starts.
        copy: PathBuf,
    },
    /// `PRAGMA foreign_keys = ON` was set and the engine did not take it, so schema 2's two
    /// `REFERENCES` clauses would enforce nothing. Treated like the journal mode above: a pragma
    /// that did not take is silent everywhere else, so it is checked rather than assumed.
    ForeignKeys,
    /// **The act touches only a name the table holds LIVE, and this one it does not hold.**
    ///
    /// Two acts raise it: a `crate::CredentialUpsertIntent::Replace` write naming a key the table does not
    /// hold (a replace creates no row — see [`upsert_rows`]), and a DELETE naming a credential that
    /// is not live ([`retire_row`]: absent, or already retired). Either way NOTHING was written.
    ///
    /// ⚠ It was `Unclassified` until decision 0144, with a message saying *the caller supplied no
    /// account classification* — true of the `None` closure it answered then, and no description of
    /// a caller that SAID it was replacing. A caller that means to ADD a name says
    /// `crate::CredentialUpsertIntent::Add`.
    NotHeld {
        /// The key name. Never its value.
        key: String,
        /// The table that does not hold it.
        table: StoreTable,
    },
    /// **A DELETE named a hub key**, and hub keys are not deleted by name here.
    ///
    /// Decision 0051 gives the pair its own table and `vike-trader backend mint-missing` /
    /// `gatewayhub setup` MINT it: every client of that service signs with the pair, so removing one is a lockout of
    /// every client at once, and the act that replaces a hub key is the minting verb, which
    /// rotates the pair whole. Refused before anything is written, whichever table the caller named.
    HubKeyNotRetired {
        /// The hub key's name. Never its value.
        key: String,
    },
    /// **A DELETE would have retired one spelling of a credential and left ANOTHER answering for the
    /// same account field** — so the account would stay armed with the very value the operator
    /// asked to remove.
    ///
    /// The schema-2 fill files a second spelling of one credential (a tier ALIAS: `ALPACA_SANDBOX_*`
    /// beside `ALPACA_DEMO_*`) as its own row carrying the SAME value at the same
    /// `(account, field)`, and every reader answers for both names. Retiring one of them alone is
    /// therefore not a delete of the credential at all. The refusal names the other spellings, so
    /// the operator deletes those first, one name at a time; a delete never retires more than the
    /// one name it was given.
    RetireLeavesASpelling {
        /// The name the delete was given. Never its value.
        key: String,
        /// The other names that answer for the same account field, sorted.
        others: Vec<String>,
    },
    /// **An account-addressed credential write named a venue the store's `venue` roster does not
    /// carry** — a venue's application credential is filed against the venue's NUMBER, and a name
    /// that resolves to none has no row to file it under. Nothing was written.
    UnknownVenue {
        /// The venue id that was asked for.
        venue: String,
    },
    /// **An account-addressed credential write named a FIELD that is not one** — a field is the
    /// store's `credential.field` word, `[A-Z0-9_]`, non-empty, and opening and closing with a
    /// letter or digit. Carries the field as given (a NAME, never a value).
    FieldMalformed {
        /// The field as the caller spelled it.
        field: String,
    },
    /// **No settings database at all** — [`crate::store::StoreBackend::Absent`]: this box has no store,
    /// so there is no `account` table for [`set_venue_account_id`] to write.
    ///
    /// Built by `crate::store`, never by this module: the choice of store is that module's, and
    /// this arm exists so the refusal names the way to create the store rather than arriving as an
    /// engine error about a path nothing created.
    NoDatabase,
    /// **A SETTINGS-mirror write reached a project with no database at all.**
    ///
    /// Refused rather than served by creating one, and the reason is not tidiness: the mere
    /// EXISTENCE of `<project>/settings/db/vike.db` is the whole of [`crate::store::StoreBackend`]'s
    /// per-run choice, so a settings writer that created the file would hand the box an EMPTY
    /// credential store as a side effect. `vike-trader secrets init` is the one thing that
    /// may create the store.
    NoSettingsDatabase,

    /// [`set_venue_account_id`], an account edit or an account-addressed credential write was given
    /// an `id` no `account` row carries.
    ///
    /// **Never a create.** `id` is the identity, and a row invented for a mistyped id is a book or
    /// a key landing on an account nobody has — and a credential write never creates an account or
    /// chooses its tier (decision 0156 item 6).
    NoSuchAccount {
        /// The id that was asked for.
        id: i64,
    },
    /// [`set_venue_account_id`] would have replaced a row's KNOWN book with a DIFFERENT one, and
    /// the caller did not say to.
    ///
    /// ⚠ The most consequential refusal on this path. A `venue_account_id` decides which broker an
    /// order routes to — dukascopy's two demo accounts are two legal entities — so re-pointing an
    /// account at another book is an act an operator states rather than one a typo performs.
    /// The stored number is named (it is an account number, not a secret); the OFFERED one is not,
    /// because nothing here can know that a value the operator put in this flag was not a secret
    /// they meant for another one.
    BookAlreadyKnown {
        /// The row.
        id: i64,
        /// Its venue.
        venue: String,
        /// Its tier.
        tier: AccountTier,
        /// The book it already names.
        current: String,
    },
    /// **Another process is holding the store**, and the wait ran out: [`BUSY_TIMEOUT`] for a command
    /// or a read, less for a daemon's own bookkeeping writes. Every write transaction here takes the
    /// write lock at `BEGIN` (`IMMEDIATE`), so the wait is real: a DEFERRED read-then-write fails busy
    /// at once, without the busy handler ever being asked.
    ///
    /// ⚠ It is a NAMED arm rather than a [`StoreErrorKind::Sqlite`] because of what the engine's own
    /// words do to an operator: `database is locked` names no repair, does not say whether anything
    /// was half-written, and reads like corruption of the one file holding this box's credentials.
    /// It is none of that — it is the migrator, another `set-book`, or a daemon reading credentials,
    /// for the milliseconds a statement takes.
    ///
    /// **Nothing was written.** Every write in this module is inside one transaction, so a refusal
    /// at any point rolls the whole of it back; there is no partial state to repair and the answer
    /// is to run the command again. Built by [`StoreError::sql`], so every statement here reaches it.
    StoreBusy,
    /// The offered `venue_account_id` is not a value [`normalized_venue_account_id`] will take.
    ///
    /// ⚠ **It does not echo the token**, and the refusal is deliberately the one arm here with no
    /// data at all: a value that failed this predicate is a value nobody has classified, and the
    /// commonest way to reach it is pasting something into the wrong flag.
    BookMalformed,
    /// **A writer died mid-write and its SQLite ROLLBACK JOURNAL is still on disk**, so a
    /// READ-ONLY open of the store is refused whole — `SQLITE_READONLY_ROLLBACK`.
    ///
    /// ⚠ It is a NAMED arm for the same reason [`StoreBusy`](StoreErrorKind::StoreBusy) is, only
    /// worse: the engine's own words for this one are *attempt to write a readonly database*,
    /// which an operator whose file modes are perfect reads as the single thing it is not. Nothing
    /// tried to write. `journal_mode = DELETE` leaves `<db>-journal` beside the database for the
    /// duration of every write and removes it on a clean close, so a crash, an OOM kill or power
    /// loss inside that window leaves one behind; the engine must REPLAY it before anything may
    /// read the file, replaying is a write, and a read-only connection may not write.
    ///
    /// **Nothing is corrupt and nothing is lost.** The journal holds exactly the pages needed to
    /// put the database back to its last committed state, and the first read-WRITE open performs
    /// that replay and deletes it — no verb, no flag, no repair tool.
    ///
    /// ⚠ **So every read asks for that replay once** (`crates/vike-secrets/src/db/open.rs`'s `replay_hot_journal`), and this
    /// arm reaches only a process that may not write beside the database: a unit with no `settings/db` grant
    /// (MEASURED 2026-09-18, before the tradehub's grant: a write attempt from inside such a namespace failed with the same
    /// extended code). Its repair is a process that may write, the gatewayhub, the tradehub or an OPERATOR SHELL, which is
    /// why the message names a command rather than a setting, and why a restart on its own achieves nothing.
    /// ⚠ A split store's `keys.db` is attached to a reader's connection, READ-ONLY, and a reader that may not write in
    /// `settings/db` (a fenced daemon, a read-only bind) never replays its journal. The message for that path names
    /// the repair that always can: `vike-trader secrets split` (`crate::split_store_in` opens `settings.db` read-write
    /// with `keys.db` attached).
    ///
    /// Classified on the EXTENDED code, not on `rusqlite::ErrorCode::ReadOnly`: that primary code
    /// also covers a genuinely read-only file, a read-only directory and a moved database, and
    /// telling an operator with a `chmod 400` store that *a writer died mid-write* would be this
    /// arm committing the defect it exists to fix. Built by [`StoreError::sql`], so every statement
    /// in this module reaches it.
    ReadOnlyRollback,
    /// [`edit_account`] was given a LABEL its own predicate will not take
    /// ([`normalized_account_label`]).
    ///
    /// ⚠ **It does not echo the token**, the same rule [`StoreErrorKind::BookMalformed`] obeys and for
    /// a sharper reason on this path: the commonest way to reach it is pasting into the wrong flag,
    /// and on the surfaces that reach an account verb the flag beside this one carries a credential
    /// VALUE. A refusal that quoted what it was handed would be the one channel on this surface
    /// that prints an operator's secret back at them.
    AccountLabelMalformed,
    /// [`AccountEdit::Create`] would have made a SECOND row at a `(venue, tier)` that already has
    /// an UNLABELLED one — two accounts nothing can tell apart.
    ///
    /// ⚠ **`UNIQUE (venue, tier, label)` does not refuse this and cannot**: NULLs are distinct in a
    /// SQLite index, and [`crate::schema::DDL`]'s own doc says that index *"starts biting the moment
    /// an account is LABELLED"*. What breaks instead is the mount's lookup of the account it mounts
    /// (`crate::account_directory::AccountDirectory::account_row`): two active unlabelled rows of
    /// one `(venue, tier)` answer one address, so neither mounts and neither's credentials are
    /// read. Give each account a label (decision 0156 item 6: dukascopy's two demo accounts are two
    /// labelled rows).
    AmbiguousUnlabelledAccount {
        /// The venue both rows would belong to.
        venue: String,
        /// The tier both rows would belong to.
        tier: AccountTier,
        /// The UNLABELLED row that is already there.
        holder: i64,
    },
    /// [`AccountEdit::Create`] or [`AccountEdit::Rename`] would have given a `(venue, tier)` a
    /// label another row of that venue and tier already carries — `UNIQUE (venue, tier, label)`,
    /// asked as a question so the answer can name the other row.
    AccountLabelTaken {
        /// The venue.
        venue: String,
        /// The tier.
        tier: AccountTier,
        /// The label.
        label: String,
        /// The row that already carries it.
        holder: i64,
    },
    /// **Another ACTIVE row of the venue already answers this address**, at any tier (decision
    /// 0274): [`AccountEdit::Create`], a [`AccountEdit::Rename`] of an active row or an
    /// [`AccountEdit::SetActive`] would have made two active rows under one `<venue>/<LABEL>`
    /// (`DEFAULT` for no label). The address carries no tier, so it must name exactly one account;
    /// the venue account NUMBER is not asked, and several rows may name one. The label passed the
    /// grammar (or is `DEFAULT`), so it is safe to echo.
    AccountLabelInUse {
        /// The venue.
        venue: String,
        /// The address's label: the row's label, or `DEFAULT` for an unlabelled row.
        label: String,
        /// The ACTIVE row that already answers it.
        holder: i64,
    },
    /// [`AccountEdit::Create`] or [`AccountEdit::Rename`] would have given a row the label a venue's
    /// LANE TWIN is derived under (`vike_venues::lane_twin`: binance's `PERP`). The engine under that route key
    /// is the derived perpetual lane of the default account, so an operator's own account could not own
    /// it. The label is the table's constant, so it is safe to echo.
    AccountLabelReserved {
        /// The venue.
        venue: String,
        /// The reserved label.
        label: String,
    },
    /// [`AccountEdit::SetSymbol`] was handed a symbol `crate::normalized_account_symbol` refuses. Not
    /// echoed, as a malformed label is not.
    AccountSymbolMalformed,
    /// [`AccountEdit::SetMarginMode`] was handed `vike_model::MarginMode::Isolated`: no account is isolated
    /// (decision 0338), and the column's `CHECK` would refuse it only in SQLite's words. Refused before the store
    /// opens.
    AccountMarginModeIsolated,
    /// [`AccountEdit::SetFact`] was handed a value `crate::normalized_account_symbol` refuses (the fact's
    /// floor is the symbol's). Not echoed, as a malformed label is not.
    AccountFactMalformed,
    /// [`AccountEdit::SetFact`] would have stated a fact the row cannot carry (a lane twin's symbol on a
    /// labelled row, on a venue with no lane twin, or off the twin's lane). `why` names the value, which
    /// passed the symbol floor and is the venue's spelling, so it is safe to echo.
    AccountFactRefused {
        /// The row.
        id: i64,
        /// The fact's word (`crate::AccountFact::as_str`).
        fact: &'static str,
        /// Why, in words.
        why: String,
    },
    /// [`AccountEdit::Create`] or [`AccountEdit::Rename`] would have given a row a label another row
    /// of that venue was renamed away from (`account_former_label`; `DEFAULT` for the unlabelled
    /// address). Whatever still says the word means that row, and every reader downstream would
    /// resolve it to this one. The label passed the grammar, so it is safe to echo.
    AccountLabelGivenUp {
        /// The venue.
        venue: String,
        /// The label that was offered.
        label: String,
        /// The row that gave it up.
        holder: i64,
    },
    /// The label would COLLIDE with another ACTIVE row's `venue_account_id` at the same venue.
    ///
    /// ⚠ Not a schema constraint — there is none to lean on — but a live misroute all the same:
    /// `vike_dukascopy`'s `resolve_account` matches a policy address against
    /// `venue_account_id` FIRST and then `label`, so two rows answering one address surface as
    /// `RefusalDukascopy::Ambiguous` at the NEXT mount rather than here. Refused at the edit, where
    /// the operator who made it is standing.
    AccountLabelHeldAsBook {
        /// The venue.
        venue: String,
        /// The label that was offered.
        label: String,
        /// The ACTIVE row that already names this string as its BOOK.
        holder: i64,
    },
    /// [`AccountEdit::Remove`] was asked to DELETE a row that still owns live `credential` rows.
    ///
    /// ⚠ **The engine already refuses this** — `credential.account_id REFERENCES account(id)`
    /// carries no `ON DELETE` clause, so it is `NO ACTION`, and [`open_for_write`] sets AND VERIFIES
    /// `PRAGMA foreign_keys = ON`. What the engine cannot do is NAME them: its own words are
    /// `FOREIGN KEY constraint failed`, which tells an operator holding sixty-odd keys nothing at
    /// all. So the verb asks first, through the same statement [`read_account_keys`] uses — `SELECT
    /// name, field, account_id`, with no `value` column in it — and the foreign key is left as the
    /// authority that still holds if this pre-check is ever wrong. The same two-layer shape
    /// [`StoreErrorKind::AccountLabelTaken`] has.
    AccountHasCredentials {
        /// The row.
        id: i64,
        /// Its venue.
        venue: String,
        /// Its tier.
        tier: AccountTier,
        /// The live credential key NAMES filed against it — **names, never values**, from a
        /// statement that does not select one.
        keys: Vec<String>,
    },
    /// [`AccountEdit::Remove`] of a row that owns no LIVE credential but still has NON-live
    /// credential rows filed against it — a delete's RETIRED row ([`retire_row`] keeps it as the
    /// evidence and the one way back), or a superseded spelling.
    ///
    /// Those rows still carry `account_id`, and `credential.account_id REFERENCES account(id)` has
    /// no `ON DELETE`, so the engine would refuse the delete as `FOREIGN KEY constraint failed` —
    /// words that name nothing. This is that refusal said with the key NAMES, the pre-check shape
    /// [`StoreErrorKind::AccountHasCredentials`] has. Nothing here detaches or erases a retired row to
    /// make the remove go through: the row is the only copy of the value it held.
    AccountHoldsRetiredCredentials {
        /// The row.
        id: i64,
        /// Its venue.
        venue: String,
        /// Its tier.
        tier: AccountTier,
        /// The NON-live credential key NAMES filed against it, sorted and deduplicated — names,
        /// never values.
        keys: Vec<String>,
    },
    /// `crate::strategy_code::strategy_code_for` was asked for a NEW key and every code
    /// (`1..=vike_model::orders::client_id::OrderClientIdStrategyCode::MAX_ID`) has been handed out. A code is never reused,
    /// so there is none to give. Nothing was written.
    StrategyCodesExhausted {
        /// The mount that asked.
        mount_id: String,
        /// The strategy that asked.
        strategy_name: String,
    },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let p = self.path.display();
        match &self.kind {
            StoreErrorKind::Io(e) => {
                write!(f, "settings database {p} could not be created or reached: {e}")
            }
            StoreErrorKind::Sqlite(e) => write!(f, "settings database {p} could not be read: {e}"),
            StoreErrorKind::JournalMode { answered } => write!(
                f,
                "settings database {p} refused journal_mode=DELETE and is using {answered:?} \
                 instead; a WAL database here cannot be read while the settings directory is \
                 mounted read-only, and it leaves a second plaintext credential artifact at rest"
            ),
            // ⚠ ZERO IS THE HALF-FINISHED CREATION, AND IT IS UNRECOVERABLE — so the ONE message
            // an operator ever sees has to say both, rather than leaving the story in a doc comment
            // beside code they are not reading. The creation open lays the schema down OUTSIDE the
            // transaction and the stamp rides INSIDE it (the module doc argues why), so a process
            // killed before that transaction commits leaves a schema with the stamp unwritten and no
            // committed row: every reader then refuses LOUDLY, which is the designed behaviour and
            // is also a box with no readable store until somebody deletes a file by hand. There is
            // no resume path and no repair verb; saying only "version 0, not 1" hands that operator
            // a number and no way out.
            StoreErrorKind::SchemaVersion { found, expected } if *found == 0 => write!(
                f,
                "settings database {p} carries schema version 0, not {expected} — it was never \
                 finished, so nothing will read it. A store is created and stamped in ONE \
                 transaction; a process killed before it committed (or a file at this path that \
                 this project did not write) leaves exactly this, and a store this project left \
                 unfinished holds no credential row. It cannot be resumed and there is no repair \
                 command: delete {p} and run `vike-trader secrets init` again. ⚠ If this \
                 file came from anywhere else — a copy, a restore — it may hold the only copy of \
                 live keys: set it aside rather than deleting it."
            ),
            StoreErrorKind::SchemaVersion { found, expected } => write!(
                f,
                "settings database {p} carries schema version {found}, not {expected} — the one \
                 schema this binary reads and writes — refusing to read it rather than answering \
                 with an empty credential map"
            ),
            StoreErrorKind::NoSettingsDatabase => write!(
                f,
                "there is no settings database at {p}, and a settings write will not create one: \
                 it is also the only credential store, and `vike-trader secrets init` is the one \
                 thing that creates it. NOTHING WAS WRITTEN; {}, then retry.",
                crate::store::CREATE_STORE_REMEDY
            ),
            StoreErrorKind::ForeignKeys => write!(
                f,
                "settings database {p} did not take `PRAGMA foreign_keys = ON`, so a credential \
                 could be written naming an account row that does not exist and nothing would \
                 object. Nothing was written."
            ),
            StoreErrorKind::NotHeld { key, table } => write!(
                f,
                "settings database {p}: {key} is not a live name in its {table} table, and this \
                 act only touches a name the store already holds — it creates none and deletes \
                 nothing that is not there. Nothing was written. `vike-trader secrets ls` prints \
                 the names this store holds."
            ),
            StoreErrorKind::HubKeyNotRetired { key } => write!(
                f,
                "settings database {p}: {key} is a hub key, and a hub key is not deleted by \
                 name: every client of that service signs with the pair, so removing one locks \
                 them all out. `vike-trader gatewayhub setup --rotate` on the service's box MINTS \
                 a new gatewayhub pair, which is how a hub key is replaced (the tradehub's and the \
                 datahub's pairs are read by nothing since decision 0288). Nothing was written."
            ),
            StoreErrorKind::RetireLeavesASpelling { key, others } => write!(
                f,
                "settings database {p}: {key} is one spelling of a credential that {} also {} for \
                 the same account field, with the same value — deleting {key} alone would leave \
                 the account armed with it. Delete {} first (one name at a time); a delete never \
                 retires more than the one name it is given. Nothing was written.",
                others.join(", "),
                if others.len() == 1 { "answers" } else { "answer" },
                if others.len() == 1 { "that name" } else { "those names" },
            ),
            StoreErrorKind::WrongTable { key, found_in, wanted } => write!(
                f,
                "settings database {p}: {key} is already in the {found_in} table and this write \
                 wants it in {wanted} — a name has ONE home (decision 0051), and nothing here will \
                 give it two. Nothing was written."
            ),
            StoreErrorKind::SplitDiverged { table, why } => write!(
                f,
                "the split settings store {p} does not match what it was copied from at table `{table}`: \
                 {why}. Nothing was started and nothing was repaired: compare the files before anything else"
            ),
            StoreErrorKind::RebuildDiverged { table, before, copied, differing } => write!(
                f,
                "settings database {p}: the rebuild of table `{table}` copied {copied} of {before} rows with \
                 {differing} differing, so it was rolled back: the table is as it was and nothing was started or \
                 repaired. Compare the table by hand before anything else"
            ),
            StoreErrorKind::SplitKeysLeftover => write!(
                f,
                "{p} is here without its settings.db and is not what a split of vike.db builds now (its stamp, \
                 tables or rows differ), so it may hold something newer than vike.db: nothing was split and neither \
                 file was touched; compare them by hand before anything else"
            ),
            StoreErrorKind::SettingsDbMissing => write!(
                f,
                "the settings database {p} is MISSING while its keys.db is here: this store was split, and its \
                 settings.db was lost (a failed restore, a disk or mount that did not come up). Nothing was started \
                 and no store file was touched: vike.db is the store as it stood at the split, so rebuilding from it \
                 would silently roll back every setting, account and policy row. Restore {p} from the newest copy in \
                 settings/db/backups/ (settings.db.<YYYY-MM-DD>), or bring back the disk that holds it, then start \
                 again. Only with {p}.split-partial beside it and db/vike.db here is this a first split killed \
                 between its two renames: `vike-trader secrets split` (every server start runs it) builds it again"
            ),
            StoreErrorKind::SplitStoreLost { copy } => write!(
                f,
                "the settings database {p} and its keys.db are both MISSING, and {} is a nightly copy only a split \
                 store makes: this store was split, and both its files were lost (a failed restore, a pair moved \
                 aside, a disk or mount that did not come up). Nothing was opened, split or created and no file was \
                 touched: a db/vike.db left here is the store as it stood at the split, so reading or splitting it \
                 would silently roll back every setting, account and policy row, and a new empty store would hold no \
                 key. Restore BOTH files from settings/db/backups/, from the newest day that has both \
                 (settings.db.<YYYY-MM-DD> as {p}, keys.db.<YYYY-MM-DD> as settings/db/keys.db), or bring back the \
                 disk that holds them, then start again",
                copy.display()
            ),
            StoreErrorKind::VanishedDatabase => write!(
                f,
                "settings database {p} was chosen for this write and had been removed by the time \
                 the write opened it. NOTHING WAS WRITTEN and no database was left behind — \
                 creating one here would have held only this write's keys and retired every other \
                 credential on this box. Re-run the write, which will resolve the store again."
            ),
            StoreErrorKind::UnknownVenue { venue } => write!(
                f,
                "settings database {p} has no venue `{venue}` in its roster, so there is no row to \
                 file its credential under. NOTHING WAS WRITTEN."
            ),
            StoreErrorKind::FieldMalformed { field } => write!(
                f,
                "settings database {p}: {field:?} is not a credential field — a field is the \
                 store's `credential.field` word, A-Z, 0-9 and `_`, opening and closing with a \
                 letter or digit (`API_KEY`, `LOGIN`). NOTHING WAS WRITTEN."
            ),
            // Named as the file `create_store` makes (`rows/settings.db`), not the layout's `db/vike.db` answer.
            StoreErrorKind::NoDatabase => write!(
                f,
                "there is no settings database at {} — it is the only credential store, so there \
                 is no `account` table to write. NOTHING WAS WRITTEN and no database was created; \
                 {}.",
                crate::store_locator::new_store_path_of(&self.path).display(),
                crate::store::CREATE_STORE_REMEDY
            ),
            StoreErrorKind::NoSuchAccount { id } => write!(
                f,
                "settings database {p} holds no account with id {id}. NOTHING WAS WRITTEN and no \
                 account was created — the id IS the identity, so an id that names no row is a \
                 typo rather than a new account. `vike-trader account ls` lists the ids this \
                 store holds."
            ),
            StoreErrorKind::BookAlreadyKnown { id, venue, tier, current } => write!(
                f,
                "account {id} ({venue}/{tier}) in {p} already names venue account {current}, and \
                 this would write a DIFFERENT one. A venue_account_id decides which BROKER an order \
                 routes to, so it is never replaced silently — a mistyped id is exactly how a book \
                 lands on the wrong account. NOTHING WAS WRITTEN. If {current} is the wrong number, \
                 say so with --replace; if you meant another row, `vike-trader account ls` lists \
                 them."
            ),
            StoreErrorKind::StoreBusy => write!(
                f,
                "settings database {p} is being held by another process and did not come free \
                 while this waited for it (at most {}s) — NOTHING WAS WRITTEN and nothing was half-written, because every write \
                 here is one transaction that rolls back whole. This is not corruption: it is a \
                 concurrent `vike-trader secrets init`, another `set-book`, or a daemon reading its \
                 credentials. Wait for that to finish and run the same command again.",
                BUSY_TIMEOUT.as_secs()
            ),
            StoreErrorKind::BookMalformed => write!(
                f,
                "that is not a usable venue account id, so nothing was written to {p}. It must be \
                 ONE token (the identifier the venue itself answers with — a number, a login, an \
                 address), made only of printable ASCII, with no spaces, no line breaks, no control \
                 characters and at most {VENUE_ACCOUNT_ID_MAX_BYTES} bytes. ⚠ A value that LOOKS \
                 right is usually an invisible character that came along with a paste — a \
                 byte-order mark or a zero-width space from a web page. One at either end is \
                 trimmed and accepted; one in the MIDDLE is what this refuses, so RETYPE the \
                 identifier rather than pasting it again. The value is deliberately not echoed here."
            ),
            StoreErrorKind::AccountLabelMalformed => write!(
                f,
                "that is not a usable account label, so nothing was written to {p}. A label is \
                 A-Z and 0-9 only, at most {MAX_LABEL_LEN} characters, and never \
                 `{RESERVED_DEFAULT_LABEL}` — that is the account an UNLABELLED key already \
                 addresses, so a row carrying it would be a second answer to one question. It is \
                 case-SENSITIVE and deliberately not repaired: a label this store uppercased on \
                 your behalf is a label that then does not match the `__<LABEL>` suffix you \
                 wrote into the account's credential keys. The value is deliberately not echoed \
                 here — the flag beside this one carries a credential."
            ),
            StoreErrorKind::AmbiguousUnlabelledAccount { venue, tier, holder } => write!(
                f,
                "account {holder} in {p} is already an UNLABELLED {venue}/{tier} row, and this \
                 would make a second one. NOTHING WAS WRITTEN. Two unlabelled rows of one \
                 (venue, tier) cannot be told apart by any cell they carry, so the NEXT credential \
                 key written for {venue} would be refused as ambiguous — creating this row would \
                 arm a refusal for a write nobody has made yet. Give this account a --label, or \
                 use account {holder}."
            ),
            StoreErrorKind::AccountLabelTaken { venue, tier, label, holder } => write!(
                f,
                "account {holder} in {p} is already {venue}/{tier} labelled {label}. NOTHING WAS \
                 WRITTEN — a label is how a credential key's `__<LABEL>` suffix addresses an \
                 account, so two rows may not answer to one. Pick another label, or edit account \
                 {holder}."
            ),
            StoreErrorKind::AccountLabelInUse { venue, label, holder } => write!(
                f,
                "account {holder} in {p} is an ACTIVE {venue} account already addressed \
                 `{venue}/{label}`{}, and this would make a second ACTIVE one. NOTHING WAS WRITTEN: \
                 an order, a mount or a command sent to `{venue}/{label}` must reach exactly ONE \
                 account, and the address carries no tier. Give one of the two a label of its own \
                 (`vike-trader account rename --id <N> --label <LABEL>`, or `--label` on \
                 `account add`), or deactivate account {holder} first. Several accounts may name \
                 one venue account number; it is their labels that must differ.",
                if label == RESERVED_DEFAULT_LABEL { " (it has no label)" } else { "" }
            ),
            StoreErrorKind::AccountLabelReserved { venue, label } => write!(
                f,
                "`{label}` is reserved on {venue}, so nothing was written to {p}: it is the label of the \
                 perpetual lane the node derives for a {venue} demo account that states a margin \
                 leverage, and an account of your own under it would be mistaken for that lane. Pick \
                 another label."
            ),
            StoreErrorKind::AccountSymbolMalformed => write!(
                f,
                "that is not a usable account symbol, so nothing was written to {p}. A symbol is one \
                 token of printable ASCII (no spaces), at most {ACCOUNT_SYMBOL_MAX_BYTES} bytes, \
                 spelled as the venue's engine names it (`BTCUSD`, `ETH-PERPETUAL`)."
            ),
            StoreErrorKind::AccountMarginModeIsolated => write!(
                f,
                "`Isolated` is not an account's margin mode, so nothing was written to {p}: an account is `Cash` \
                 (every symbol fully funded) or `Cross` (the venue's own marks), or states none."
            ),
            StoreErrorKind::AccountFactMalformed => write!(
                f,
                "that is not a usable account fact value, so nothing was written to {p}. A value is one \
                 token of printable ASCII (no spaces), at most {ACCOUNT_SYMBOL_MAX_BYTES} bytes, \
                 spelled as the venue names it (`BTCUSDT.P`, `EURGBP`, `-`, `USD`)."
            ),
            StoreErrorKind::AccountFactRefused { id, fact, why } => {
                write!(f, "account {id} cannot state `{fact}`: {why}. Nothing was written to {p}.")
            }
            StoreErrorKind::AccountLabelGivenUp { venue, label, holder } => write!(
                f,
                "`{label}` on {venue} belonged to account {holder} until it was renamed. NOTHING WAS \
                 WRITTEN to {p}: a strategy mount, a position or resting order the node remembers \
                 under that name, a script or a person still saying {venue}/{label} means account \
                 {holder}, and this would send their orders to another account's login, on \
                 dukascopy possibly another broker, with no refusal anywhere after this one. Pick \
                 a name no other {venue} account has carried, or rename account {holder} back to \
                 `{label}`."
            ),
            StoreErrorKind::AccountLabelHeldAsBook { venue, label, holder } => write!(
                f,
                "account {holder} in {p} is an ACTIVE {venue} account whose venue_account_id is \
                 already `{label}`, and a mount resolves an account label against the BOOK before \
                 the label. NOTHING WAS WRITTEN: a row labelled {label} beside it would make the \
                 {venue} account `{label}` name two accounts, which the mount refuses as \
                 ambiguous and takes to PAPER. Pick another label."
            ),
            StoreErrorKind::AccountHasCredentials { id, venue, tier, keys } => write!(
                f,
                "account {id} ({venue}/{tier}) in {p} still owns {} live credential {}: {}. \
                 NOTHING WAS WRITTEN and nothing was deleted — removing the row would leave those \
                 keys naming an account that does not exist, which the schema's foreign key \
                 refuses anyway and which nothing here will do quietly. Key NAMES only are shown; \
                 no value was read. DEACTIVATE this account instead (the reversible act — every \
                 consumer already reads a deactivated row exactly as it reads a deleted one, and \
                 the row survives as evidence). Deleting the keys (`vike-trader secrets rm`) does \
                 not make the row removable: a deleted key's row is RETIRED, not erased, and it \
                 still names this account.",
                keys.len(),
                if keys.len() == 1 { "key" } else { "keys" },
                keys.join(", ")
            ),
            StoreErrorKind::AccountHoldsRetiredCredentials { id, venue, tier, keys } => write!(
                f,
                "account {id} ({venue}/{tier}) in {p} owns no live credential, but {} RETIRED or \
                 superseded credential {} still {} filed against it: {}. NOTHING WAS WRITTEN and \
                 nothing was deleted — a retired row is the evidence of a delete and the only copy \
                 of the value it held, and the schema's foreign key keeps the account row while it \
                 exists. Key NAMES only are shown; no value was read. DEACTIVATE this account \
                 instead: every consumer already reads a deactivated row exactly as it reads a \
                 deleted one.",
                keys.len(),
                if keys.len() == 1 { "row" } else { "rows" },
                if keys.len() == 1 { "is" } else { "are" },
                keys.join(", ")
            ),
            StoreErrorKind::StrategyCodesExhausted { mount_id, strategy_name } => write!(
                f,
                "settings database {p} has handed out every strategy code (all {} four-character \
                 codes, 0001 to ZZZZ) and never reuses one, so strategy `{strategy_name}` on mount \
                 `{mount_id}` gets none and its orders cannot carry a strategy code. NOTHING WAS \
                 WRITTEN. A strategy that already holds a code keeps it.",
                vike_model::orders::client_id::OrderClientIdStrategyCode::MAX_ID
            ),
            // `keys.db` is attached READ-ONLY to a reader's connection, and a reader that may not write in `settings/db`
            // never replays its journal; the split's `move_secret_tables` opens it read-write, so the words name the split.
            StoreErrorKind::ReadOnlyRollback
                if self
                    .path
                    .file_name()
                    .is_some_and(|n| n == crate::store_locator::KEYS_DB_FILE) =>
            {
                write!(
                    f,
                    "a writer of the split store's keys.db was killed mid-write and left SQLite's rollback journal \
                     at {p}-journal. NOTHING IS CORRUPT and nothing is lost: that journal holds the pages needed to \
                     put keys.db back to its last committed state, and the engine REPLAYS it — and deletes it — on \
                     the first read-WRITE open of it. This read could not: it attaches keys.db READ-ONLY, and a \
                     reader that may not write in settings/db (a fenced daemon, a read-only bind) never replays it. \
                     ⚠ The engine's own words for this are `attempt to write a readonly database`; nothing tried to \
                     write a row. Repair it from an OPERATOR SHELL, where settings/db is writable: \
                     `vike-trader secrets split` replays it (it opens settings.db read-write with keys.db attached, \
                     and every server start runs it before the first daemon). Then restart the daemon. ⚠ NEVER \
                     restore a backup for this: it would lose every commit since."
                )
            }
            StoreErrorKind::ReadOnlyRollback => write!(
                f,
                "a writer of the settings database was killed mid-write and left SQLite's \
                 rollback journal at {p}-journal. NOTHING IS CORRUPT and nothing is lost: that \
                 journal holds the pages needed to put the database back to its last committed \
                 state, and the engine REPLAYS it — and deletes it — on the first read-WRITE open. \
                 Every read of this store tries that by itself, and this one could not: the file \
                 stayed busy, or this process may not write beside the database (a unit with no \
                 `settings/db` grant: the datahub, the backtesthub). The gatewayhub and the \
                 tradehub replay it on their own next read. ⚠ The engine's own words for this are \
                 `attempt to write a readonly database`; nothing tried to write a row. Repair it \
                 from an OPERATOR SHELL, where the directory is writable: ANY `vike-trader secrets` \
                 command replays the journal, so `vike-trader secrets ls` is enough. Then restart \
                 the daemon. ⚠ NEVER restore a backup for this: it would lose every commit since."
            ),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            StoreErrorKind::Io(e) => Some(e),
            StoreErrorKind::Sqlite(e) => Some(e),
            _ => None,
        }
    }
}

impl StoreError {
    pub(crate) fn io(path: &Path, e: std::io::Error) -> Self {
        StoreError { path: path.to_path_buf(), kind: StoreErrorKind::Io(e) }
    }

    /// ⚠ **CLASSIFIES rather than wraps**, and the cases it pulls out are the two on-disk states an
    /// operator meets that are NOT malfunctions of their own store. Every statement in this module
    /// reaches [`StoreErrorKind::Sqlite`] through here, so putting the branches in the constructor is
    /// what makes each of them a named answer at every call site at once rather than at the handful
    /// somebody remembered.
    ///
    /// **A lock another process is holding.** What the operator was handed before: `settings
    /// database …/vike.db could not be read: database is locked` — the engine's own six words,
    /// which name no repair, do not say the write was refused WHOLE, and read exactly like
    /// corruption to somebody who has never seen SQLite's locking model. It is none of those
    /// things: it is a second process holding the store for the few milliseconds a write takes, and
    /// the repair is to run the command again.
    ///
    /// **A rollback journal a killed writer left behind.** Same defect, one layer worse: the
    /// engine's words are *attempt to write a readonly database* about a READ that wrote nothing,
    /// on a store whose permissions are perfect. [`StoreErrorKind::ReadOnlyRollback`] carries the
    /// argument and the repair.
    ///
    /// ⚠ The rollback case is matched on the EXTENDED code, never on the primary
    /// `rusqlite::ErrorCode::ReadOnly`. That primary code is the whole `SQLITE_READONLY_*` family —
    /// a read-only file, a read-only directory, a database moved out from under an open handle —
    /// and answering all of them with *a writer died mid-write* would hand the next operator
    /// exactly the kind of confident wrong sentence this constructor exists to remove.
    /// **Whether this state cures itself, so a restore is the wrong advice:** a busy store, or a killed writer's journal, which
    /// the next read that may write replays. A restore would lose every commit since the backup.
    #[must_use]
    pub fn cures_itself(&self) -> bool {
        matches!(self.kind, StoreErrorKind::StoreBusy | StoreErrorKind::ReadOnlyRollback)
    }

    pub(crate) fn sql(path: &Path, e: rusqlite::Error) -> Self {
        let named = |kind| StoreError { path: path.to_path_buf(), kind };
        if let rusqlite::Error::SqliteFailure(inner, _) = &e {
            if matches!(
                inner.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) {
                return named(StoreErrorKind::StoreBusy);
            }
            if inner.extended_code.get() == rusqlite::ffi::SQLITE_READONLY_ROLLBACK {
                return named(StoreErrorKind::ReadOnlyRollback);
            }
        }
        named(StoreErrorKind::Sqlite(e))
    }
}

/// A database failure, rendered as the credential-store failure every existing caller already
/// handles.
///
/// ⚠ The bridge is deliberate, and it is why no call site outside this crate changes shape.
/// [`StoreReadError`] is *"the store EXISTS and could not be read"*, which is exactly what every
/// [`StoreError`] variant is; `crate::store`'s absent arm stays the live gate, and a database
/// that is corrupt, is not this schema, or refused its journal mode arrives as one LOUD error. The
/// message is preserved verbatim, so
/// nothing about the database's failure is flattened into "could not be read: Other".
impl From<StoreError> for StoreReadError {
    fn from(e: StoreError) -> Self {
        let path = e.path.clone();
        StoreReadError { path, source: std::io::Error::other(e.to_string()) }
    }
}
