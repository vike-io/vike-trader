//! The account lifecycle writer: `AccountEdit`, `AccountWrite`, `edit_account` and its guards.

use super::fact::{AccountFact, load_facts};
use super::model::{account_from_row, account_select};
use super::*;
#[cfg(doc)]
use crate::db::open::BUSY_TIMEOUT;
use vike_model::accounts::account_keys::{AccountLabel, RESERVED_DEFAULT_LABEL};

// ---------------------------------------------------------------------------------------------
// Writing — the account LIFECYCLE
// ---------------------------------------------------------------------------------------------

// ⚠ `ACCOUNT_LABEL_MAX_LEN` and `RESERVED_ACCOUNT_LABEL` USED TO BE DECLARED HERE, as a second
// spelling of `vike_model::accounts::account_keys::MAX_LABEL_LEN` and `RESERVED_DEFAULT_LABEL`. The only
// reason the doc ever gave for the duplication was *"this crate declares no `vike-*` dependency at
// all … so the label grammar cannot be imported here"*, and
// `docs/decisions/0072-vike-secrets-takes-one-vike-edge-and-is-not-split.md` (accepted 2026-09-20)
// made that false: the manifest declares `vike-model`. The two constants are IMPORTED at the top of
// this file and the local names are gone rather than kept as aliases — a symbol has one name.
//
// What the collapse costs is one assertion. `crates/vike-bridge-core/tests/account_label_spellings.rs`
// held the two numbers equal; with one declaration that comparison cannot fail, so it was deleted
// there rather than left reading like coverage — the same disposition
// `crates/vike-bridge-core/tests/settings_dir_spellings.rs` records for the resolver merge. The
// drift it guarded cannot happen any more either: [`normalized_account_label`] now DELEGATES to
// `AccountLabel::parse` (one body, compared rule by rule before the merge and found identical on
// every input), and that file's remaining PREDICATE test, which builds its at-cap and over-long
// cases from `MAX_LABEL_LEN`, now pins the delegation: a second body grown here that stopped
// agreeing with the authority above it is still a red test.

/// **The store's own floor under an account label** — `Some(label)` when it is one this store will
/// write, `None` when it is not.
///
/// A-Z and 0-9 only, 1..=`vike_model::accounts::account_keys::MAX_LABEL_LEN` characters, never
/// `vike_model::accounts::account_keys::RESERVED_DEFAULT_LABEL` — `AccountLabel::parse`'s rule,
/// because this IS that parse: `Some(text)` exactly when it answers `Ok`, `None` exactly when it
/// answers `Err` (the refusal's reason is dropped; the store reports its own
/// `StoreErrorKind::AccountLabelMalformed`).
///
/// ⚠ **This floor STAYS — the CHECK at the store, not a second copy of the rule — and 0072 did not
/// touch it.** `AccountLabel::parse` is the AUTHORITY — it
/// is what every operator-facing surface validates through, and its refusals name the rule that was
/// broken — and this is the store's own floor under it, exactly as [`normalized_venue_account_id`]
/// is the floor under whatever a caller thinks a book looks like. 0072 admitted an EDGE; it ruled
/// nothing about collapsing a validation layer into the one above it, and a store that trusted its
/// callers to have validated would be a store whose `CHECK`s are the only thing left.
///
/// ⚠ **It REPAIRS nothing, not even case.** `alt` is refused rather than uppercased, for the reason
/// `vike_model::accounts::account_keys::AccountLabel::parse` refuses it: a spelling this store fixed on the
/// operator's behalf is a spelling nobody learns, and the label they then spell in a
/// credential key (`__{LABEL}`) would match no row. That is a stricter rule than
/// [`normalized_venue_account_id`]'s, which trims invisible characters at the edges — a book is a
/// number read off a venue's page and pasted, a label is a name somebody chose.
#[must_use]
pub fn normalized_account_label(raw: &str) -> Option<String> {
    match AccountLabel::parse(raw) {
        Ok(AccountLabel::Named(label)) => Some(label.to_string()),
        // `parse` never answers `Default` (it refuses the reserved spelling), so `None` here is
        // exactly its refusals.
        Ok(AccountLabel::Default) | Err(_) => None,
    }
}

/// The longest `account.symbol` this store accepts: far above any engine symbol a roster venue spells
/// (an IG epic, an ibkr `TICKER.SMART.CCY`), a floor so a pasted line cannot become a row.
pub const ACCOUNT_SYMBOL_MAX_BYTES: usize = 64;

/// **The store's own floor under an account's stated symbol** — the trimmed symbol, or `None`.
///
/// One token of printable ASCII (`0x21..=0x7E`, so no interior space, control or format character),
/// 1..=[`ACCOUNT_SYMBOL_MAX_BYTES`] bytes after trimming surrounding whitespace. CASE IS KEPT: a venue's
/// engine spelling is the venue's (hyperliquid's `kPEPE`, a cTrader broker name), and whether the venue
/// lists the name is the venue's answer at the account's start, not this store's.
#[must_use]
pub fn normalized_account_symbol(raw: &str) -> Option<String> {
    let symbol = raw.trim();
    (!symbol.is_empty()
        && symbol.len() <= ACCOUNT_SYMBOL_MAX_BYTES
        && symbol.bytes().all(|b| b.is_ascii_graphic()))
    .then(|| symbol.to_string())
}

/// **WHICH act on the `account` table** — the parameter that keeps the lifecycle ONE writer.
///
/// ⚠ **A parameter rather than four functions, and that is the load-bearing choice.**
/// `crates/vike-ops/tests/settings_secrets/credential_writer_gate.rs` pins the SET of function names that write this
/// store, and its `GROWTH_GUIDANCE` states the rule at exactly this shape: *"a SECOND FUNCTION for
/// a second column is the shape to refuse here: this one grew a parameter instead."* That was
/// written about [`BookSource`] growing onto [`set_venue_account_id`]; this enum is the same answer
/// one size up. A `pub fn` per act would be a name per act for the gate to learn, a transaction per
/// act to keep in step, and a place per act for the refusals below to diverge — and the count is
/// deliberately not written down here, because it has already moved once ([`AccountEdit::SetTier`]
/// made four acts five) and a number in this paragraph would be the thing that rots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountEdit<'a> {
    /// **ADD a row.** `label` is `None` for the unlabelled account a venue's plain keys address,
    /// and a second unlabelled row at one `(venue, tier)` is REFUSED —
    /// [`StoreErrorKind::AmbiguousUnlabelledAccount`]; so is a label (or no label) another ACTIVE row
    /// of the venue carries at ANY tier — [`StoreErrorKind::AccountLabelInUse`].
    ///
    /// ⚠ **A created row ARMS at the next restart** (decision 0119): it is born `active = 1` (the
    /// column's `DEFAULT 1`), and an active row trades at its own `tier` once its keys are stored —
    /// a `live` row with LIVE keys is real money. A caller's reply must say so.
    Create {
        /// A `vike_model::VENUES` id. ⚠ **NOT validated here**, and the disposition is deliberate:
        /// `account.venue` is a bare `TEXT` column precisely because this verb does not police the
        /// roster (the spec's §2.3 and `crates/vike-secrets/tests/gates/store_link.rs` both rest on
        /// that). Every operator-facing caller validates against `vike_model::VENUES` before it
        /// gets here; what the store enforces is the schema's `CHECK` on the tier and the guards
        /// below on the label.
        ///
        /// ⚠ **The REASON this used to give was false** — *"this crate declares no `vike-*`
        /// dependency, so the roster is not reachable"*. That edge was admitted by
        /// `docs/decisions/0072-vike-secrets-takes-one-vike-edge-and-is-not-split.md` (accepted
        /// 2026-09-20), and [`ensure_venue_rows`] a thousand lines below iterates
        /// `vike_model::VENUES` in this very file. The roster IS reachable; it is simply
        /// not consulted here.
        ///
        /// ⚠ **And the CORRECTION itself carried a false detail until the branch review caught
        /// it:** it read *"which also moved this crate from layer 15 to 10"*. 0072 moved no crate.
        /// MEASURED — `crates/vike-secrets/Cargo.toml` declares `layer = 15` and
        /// `crates/vike-model/Cargo.toml` declares `10` — so 0072's *"Layers 15 → 10, strictly
        /// down"* names the EDGE's direction, which is what `crates/vike-ops/tests/architecture/layer_gate.rs`
        /// asks of a normal dependency. `crates/vike-secrets/src/schema.rs`'s module doc had
        /// already been corrected to exactly this; the two sites came from one hand-off and only
        /// one of them was swept, so the crate stated both at once. `one_authority_gate` is
        /// markdown-only and cannot see a contradiction between two Rust doc comments.
        venue: &'a str,
        /// The tier — `vike_model::AccountTier`, so a word outside the vocabulary is refused by the
        /// caller's parse (decision 0129), never here.
        tier: AccountTier,
        /// The operator's name for the ROLE, or `None` for the unlabelled account.
        label: Option<&'a str>,
    },
    /// **CHANGE one row's label**, and nothing else. Not `id`, not `credential.name` (which this
    /// never touches), not `venue_account_id`. The row's credentials follow it: they are filed
    /// against its `id`, and no name spells its label (decision 0156 item 6).
    ///
    /// The label it gives up stays this row's: no other row of the venue may take it
    /// ([`StoreErrorKind::AccountLabelGivenUp`]).
    Rename {
        /// The row, by [`AccountRow::id`].
        id: i64,
        /// The new label, or `None` to clear it back to the unlabelled state (which is refused if
        /// that would make a second unlabelled row at this `(venue, tier)`).
        label: Option<&'a str>,
    },
    /// **DEACTIVATE or re-activate a row** — `account.active`, the reversible act, and the one a UI
    /// leads with.
    ///
    /// [`AccountRows::active_for_venue`] filters on this column, so every consumer already reads a
    /// deactivated row exactly as it would read a deleted one, and a deactivated row frees its
    /// ADDRESS (`<venue>/<LABEL>`) for another row while it survives as evidence; re-activating it
    /// is refused while another active row holds that address ([`StoreErrorKind::AccountLabelInUse`],
    /// decision 0274). Since decision 0119 it
    /// is also the ARMING switch: deactivating stops the account and ACTIVATING arms it at its own
    /// tier. A RUNNING `vike-tradehub` follows the flag (decision 0169): it stops the account within a
    /// second (cancelling its orders, closing its session, leaving a position alone) and starts a
    /// `demo` one on a venue it already runs; anything it does not follow starts at the next restart.
    ///
    /// ⚠ **Two residuals a caller must state rather than let an operator discover.** A deactivated
    /// account's POSITION is not closed by the stop — the operator closes it first. And
    /// `vike-trader account confirm`'s fold silently keeps a parked confirmation whose address matches
    /// no active row, which is indistinguishable from what a re-migration looks like.
    SetActive {
        /// The row, by [`AccountRow::id`].
        id: i64,
        /// `false` = the operator no longer uses this account.
        active: bool,
    },
    /// **MOVE a row to another tier** — `account.tier`, and nothing else. Not the label, not the
    /// id, not `venue_account_id`, not the credential rows. `account.tier` is the ONE place the tier
    /// is written, and the operator is its only writer (decision 0156 item 6): the row's credentials
    /// are filed against its `id`, no credential name spells a tier, and nothing derives one from a
    /// name, so the keys move with the row. `Rename` is the sibling act on the OTHER half of
    /// `UNIQUE (venue, tier, label)`.
    ///
    /// A tier outside the vocabulary cannot be asked for: the target is a `vike_model::AccountTier`, so
    /// a typo in a flag is refused by the caller's parse (decision 0129) — before the store is
    /// opened, and never as a refusal about the operator's credentials.
    ///
    /// ⚠ **It moves the row across `UNIQUE (venue, tier, label)`**, so the destination tier's label
    /// guards apply exactly as they do on a create — including the ambiguity guard no index can
    /// make ([`StoreErrorKind::AmbiguousUnlabelledAccount`]: moving an unlabelled row onto a tier that
    /// already has one makes two accounts nothing can tell apart).
    ///
    /// ⚠ **It changes the mode an ACTIVE row trades at, at the next restart** (decision 0119):
    /// `paper → live` on an active row with LIVE keys arms real money. A caller's reply must say so.
    SetTier {
        /// The row, by [`AccountRow::id`].
        id: i64,
        /// The destination tier. `sim` is no tier anywhere (decision 0129): `AccountTier`'s parser
        /// refuses it, as the store's own `CHECK` does.
        tier: AccountTier,
    },
    /// **SET or CLEAR one row's own exposure ceiling** — `account.max_exposure`, and nothing else.
    ///
    /// `None` clears it (UNBOUNDED). The figure composes by `min` with the box-wide
    /// `policy.account_positions_value_max`, so it can only ever narrow; [`AccountRowMaxExposure`] is the column's
    /// `CHECK` as a type, so a refused figure never reaches the store. Binds at the next restart,
    /// like every other act here.
    SetMaxExposure {
        /// The row, by [`AccountRow::id`].
        id: i64,
        /// The new ceiling, or `None` to clear it.
        max_exposure: Option<AccountRowMaxExposure>,
    },
    /// **SET or CLEAR one row's own margin leverage** — `account.leverage`, and nothing else
    /// (decision 0181).
    ///
    /// `None` clears it (nothing stated: the engine margins at 1x, as it always did).
    /// [`AccountLeverage`] is the column's `CHECK` as a type. The store does not know whether the
    /// venue will confirm the figure: that is the caller's refusal (`LEVERAGE_VENUES`) and the
    /// engine's (the gatewayhub's venue read at start). Binds when the account's engine is next
    /// built (its next start: a restart, or the account's `active` flag off and on).
    SetLeverage {
        /// The row, by [`AccountRow::id`].
        id: i64,
        /// The new leverage, or `None` to clear it.
        leverage: Option<AccountLeverage>,
    },
    /// **SET or CLEAR the instrument one row's engine is mounted on** — `account.symbol`, and nothing
    /// else. Every row states its own, the unlabelled one included (decision 0156, amended 2026-11-13);
    /// a strategy mount that names a LABELLED account still decides that engine's instrument.
    ///
    /// `None` clears it, and the account then does NOT RUN (`vike_model::ArmingBlock::NoAccountSymbol`):
    /// no symbol is chosen for it in code. [`normalized_account_symbol`] is the floor; whether the venue
    /// lists the name is the venue's answer at the start. Binds when the account's engine is next built
    /// (its next start: a restart, the account's `active` flag off and on, or a running tradehub's
    /// account watcher starting an account that did not run), like [`AccountEdit::SetLeverage`].
    SetSymbol {
        /// The row, by [`AccountRow::id`].
        id: i64,
        /// The symbol, or `None` to clear it.
        symbol: Option<&'a str>,
    },
    /// **SET or CLEAR whether one row is a CASH account** — `account.margin_mode`, and nothing else (decision
    /// 0338). `None` clears it (nothing stated: the bridge's marks, as before the column). `Cash` makes every symbol
    /// of the account's engine `vike_model::MarginMode::Cash` at its mount; `Cross` keeps the bridge's marks.
    /// `Isolated` is refused before the store opens ([`StoreErrorKind::AccountMarginModeIsolated`]: no account is
    /// isolated), the column's `CHECK` behind it. Binds when the account's engine is next built, like
    /// [`AccountEdit::SetLeverage`].
    SetMarginMode {
        /// The row, by [`AccountRow::id`].
        id: i64,
        /// The mode, or `None` to clear it.
        margin_mode: Option<vike_model::MarginMode>,
    },
    /// **SET or CLEAR one fact the row states about how its engine is mounted** — one `account_fact`
    /// row, and nothing else ([`AccountFact`]'s module doc). `None` clears it.
    ///
    /// The value's floor is [`normalized_account_symbol`]'s. A [`AccountFact::LaneTwinSymbol`] is also
    /// judged here ([`StoreErrorKind::AccountFactRefused`]): only on an UNLABELLED row of a venue with a
    /// lane twin (`vike_venues::lane_twin`), and only on the twin's lane, because a twin mounted on its
    /// parent's lane would be a second signing engine on the parent's market. Binds at the account's next
    /// start, like [`AccountEdit::SetSymbol`].
    SetFact {
        /// The row, by [`AccountRow::id`].
        id: i64,
        /// Which fact.
        fact: AccountFact,
        /// The value, or `None` to clear it.
        value: Option<&'a str>,
    },
    /// **DELETE a row.** Refused while it still owns live `credential` rows, NAMING them by key
    /// name — [`StoreErrorKind::AccountHasCredentials`].
    Remove {
        /// The row, by [`AccountRow::id`].
        id: i64,
    },
}

impl AccountEdit<'_> {
    /// A short, stable word for the act — for a log line, a journal cell and a reply. Total by
    /// construction, so a new variant is a compile error rather than a record with a wrong verb.
    #[must_use]
    pub fn verb(&self) -> &'static str {
        match self {
            AccountEdit::Create { .. } => "create",
            AccountEdit::Rename { .. } => "rename",
            AccountEdit::SetActive { active: true, .. } => "activate",
            AccountEdit::SetActive { active: false, .. } => "deactivate",
            AccountEdit::SetTier { .. } => "set-tier",
            AccountEdit::SetMaxExposure { .. } => "set-exposure",
            AccountEdit::SetLeverage { .. } => "set-leverage",
            AccountEdit::SetSymbol { .. } => "set-symbol",
            AccountEdit::SetMarginMode { .. } => "set-margin-mode",
            AccountEdit::SetFact { .. } => "set-fact",
            AccountEdit::Remove { .. } => "remove",
        }
    }
}

/// What [`edit_account`] did — the row before and after, so a caller can echo the change rather
/// than re-reading and hoping it is describing the same transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountWrite {
    /// The row as the write transaction FOUND it. `None` for an [`AccountEdit::Create`], which
    /// found nothing.
    pub before: Option<AccountRow>,
    /// The row as it stands now. `None` for an [`AccountEdit::Remove`], which left nothing.
    pub after: Option<AccountRow>,
    /// [`AccountEdit::verb`] for the act that was performed.
    pub verb: &'static str,
    /// `false` when the row already held exactly this state and no statement changed anything — a
    /// rename to the label already carried, a deactivate of an already-inactive row.
    ///
    /// Idempotent rather than an error, the same rule [`BookWrite::changed`] states: re-running a
    /// command is not a mistake, and refusing the second run would break a script that re-asserts
    /// a known state.
    pub changed: bool,
    /// The live credential key NAMES this row owned when the transaction looked — **names, never
    /// values**, from the same value-free statement [`read_account_keys`] uses.
    ///
    /// Carried on the RESULT rather than left for the caller to fetch, because the thing an
    /// operator has to check before deactivating an account is exactly this list, and a second
    /// read outside the transaction could describe a different row.
    pub keys: Vec<String>,
}

/// **The ONE writer of the `account` table's lifecycle columns** — create, rename, re-tier,
/// (de)activate, set the exposure ceiling, remove — in ONE transaction, told by [`AccountEdit`]
/// which act it is performing.
///
/// [`set_venue_account_id`] is its sibling and writes a DIFFERENT column (`venue_account_id`, plus
/// `last_verified_at` under a handshake); the two are deliberately separate because that one
/// records a claim about a BROKER and these record a claim about an operator's own filing.
///
/// # What it never does
///
/// * **It never creates the settings database.** [`open_for_write`] carries no create flag, so a
///   store that is not there is refused with
///   [`StoreErrorKind::VanishedDatabase`] and nothing is made — the same invariant [`upsert_rows`] and
///   [`set_venue_account_id`] hold, and the reason is sharper here than anywhere: the mere
///   EXISTENCE of `<project>/settings/db/vike.db` is the whole of [`crate::store::StoreBackend`]'s
///   per-run choice, so minting one would hand that box an EMPTY store in an act nobody asked
///   to be a migration. [`create_store`] stays the only creator.
/// * **It never reads a credential VALUE.** The one `credential` statement it issues is
///   `SELECT name FROM credential WHERE account_id = ?1 AND superseded_at IS NULL` — there is no
///   `value` column in it, so no refusal, no `Debug`, no log line and no reply reachable from
///   [`AccountWrite`] can be a credential.
/// * **It never touches `venue_account_id` or `last_verified_at`.** A rename changes a LABEL and
///   may change nothing else — that is the rule `crates/vike-secrets/src/account_confirmation.rs`'s
///   *the address is the KEY PREFIX, never the row id* exists to protect. The row's credentials
///   follow it untouched: they are filed against its `id` (decision 0156 item 6).
///
/// # IMMEDIATE, for [`set_venue_account_id`]'s reason verbatim
///
/// Every arm here is a read-then-write: the row is `SELECT`ed, the refusals are decided from what
/// it holds, and only then is the statement issued. A DEFERRED transaction acquires SHARED on that
/// `SELECT` and must PROMOTE to RESERVED at the write, and SQLite refuses that promotion with
/// `SQLITE_BUSY` **without consulting the busy handler at all** — so [`BUSY_TIMEOUT`] could never
/// cover it. IMMEDIATE takes RESERVED up front, which is also what makes the decision and the write
/// atomic against another writer rather than merely likely to be.
///
/// # What it refuses, and why each refusal is a refusal rather than a guess
///
/// * **a malformed label** ([`StoreErrorKind::AccountLabelMalformed`]), echoing nothing;
/// * **an `id` no row carries** ([`StoreErrorKind::NoSuchAccount`]) — never a create. A rename that
///   invented a row for a mistyped id is how an operator ends up editing a stranger;
/// * **a SECOND unlabelled row at one `(venue, tier)`**
///   ([`StoreErrorKind::AmbiguousUnlabelledAccount`]) — the sharpest one, and the one no schema
///   constraint can make: two accounts answering one address, neither of which a mount could pick;
/// * **a label another row of that `(venue, tier)` carries** ([`StoreErrorKind::AccountLabelTaken`])
///   — `UNIQUE (venue, tier, label)` is the authority; this pre-check exists only so the refusal
///   can name the other row;
/// * **an address another ACTIVE row of the venue answers, at any tier**
///   ([`StoreErrorKind::AccountLabelInUse`], decision 0274) — on a create, a rename of an active row
///   and an activation; no label is the address `DEFAULT`. No constraint enforces it (the table's
///   `UNIQUE` is per tier, and a NULL label collides with nothing in it); the book, by contrast, is
///   never asked: several rows may name one venue account;
/// * **a label another ACTIVE row of that venue already names as its BOOK**
///   ([`StoreErrorKind::AccountLabelHeldAsBook`]) — no constraint enforces this one at all, and the
///   failure it prevents is a MOUNT refusing as ambiguous at the next restart;
/// * **a label another row of that venue GAVE UP** ([`StoreErrorKind::AccountLabelGivenUp`]) — nothing
///   downstream can see a word that resolves to a different row, so this is the one place the
///   two-rename misroute can be stopped;
/// * **a REMOVE of a row that still owns live credential rows**
///   ([`StoreErrorKind::AccountHasCredentials`]), naming them by KEY NAME. The foreign key would
///   refuse it anyway — `credential.account_id REFERENCES account(id)` with no `ON DELETE`, under
///   an [`open_for_write`] that verifies `PRAGMA foreign_keys` took — but its words are
///   `FOREIGN KEY constraint failed`, which names nothing an operator can act on;
/// * **a REMOVE of a row that owns only NON-live credential rows**
///   ([`StoreErrorKind::AccountHoldsRetiredCredentials`]) — a delete RETIRES a key's row and keeps it
///   (decision 0144), and that row still names this account, so the same foreign key holds.
///
/// # Errors
/// [`StoreError`] for every refusal above, for a store that will not open, and for a statement the
/// engine rejects. **Every one of them wrote nothing**: one transaction, rolled back whole.
#[cfg_attr(not(feature = "test-support"), expect(unreachable_pub))]
pub fn edit_account(path: &Path, edit: AccountEdit<'_>) -> Result<AccountWrite, StoreError> {
    let refuse = |kind| StoreError { path: path.to_path_buf(), kind };
    // The label is validated BEFORE the store is opened, so a malformed one costs no lock and
    // leaves no journal file behind. `None` is a legitimate value on both arms that take one.
    let label: Option<String> = match &edit {
        AccountEdit::Create { label, .. } | AccountEdit::Rename { label, .. } => match label {
            Some(raw) => match normalized_account_label(raw) {
                Some(l) => Some(l),
                None => return Err(refuse(StoreErrorKind::AccountLabelMalformed)),
            },
            None => None,
        },
        AccountEdit::SetActive { .. }
        | AccountEdit::SetTier { .. }
        | AccountEdit::SetMaxExposure { .. }
        | AccountEdit::SetLeverage { .. }
        | AccountEdit::SetSymbol { .. }
        | AccountEdit::SetMarginMode { .. }
        | AccountEdit::SetFact { .. }
        | AccountEdit::Remove { .. } => None,
    };
    // A stated symbol is held to its floor before the store is opened too, for the label's reason.
    let symbol: Option<String> = match &edit {
        AccountEdit::SetSymbol { symbol: Some(raw), .. } => match normalized_account_symbol(raw) {
            Some(s) => Some(s),
            None => return Err(refuse(StoreErrorKind::AccountSymbolMalformed)),
        },
        AccountEdit::SetFact { value: Some(raw), .. } => match normalized_account_symbol(raw) {
            Some(s) => Some(s),
            None => return Err(refuse(StoreErrorKind::AccountFactMalformed)),
        },
        _ => None,
    };
    if let AccountEdit::SetMarginMode {
        margin_mode: Some(vike_model::MarginMode::Isolated), ..
    } = edit
    {
        return Err(refuse(StoreErrorKind::AccountMarginModeIsolated));
    }
    // ⚠ A store that is not there is refused, and nothing is created — see the doc's *never
    // creates* section.
    let Some(mut conn) = open_for_write(path)? else {
        return Err(refuse(StoreErrorKind::VanishedDatabase));
    };

    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| StoreError::sql(path, e))?;
    // ⚠ This verb never passes through `fill_into`, so it runs the write funnel itself — see
    // [`ensure_venue_rows`]'s own doc: the `Create` arm's INSERT looks its `venue_id` up in the
    // roster. Every statement below meets `venue_id` `NOT NULL` on every `account` row, which is why
    // the label guards filter on the number alone (`crate::schema::venue_is`).
    crate::db::run_ddl(&tx, crate::schema::DDL).map_err(|e| StoreError::sql(path, e))?;
    ensure_venue_rows(&tx).map_err(|e| StoreError::sql(path, e))?;

    let verb = edit.verb();
    let out = match edit {
        AccountEdit::Create { venue, tier, .. } => {
            guard_reserved_label(path, venue, label.as_deref())?;
            guard_account_label(&tx, path, venue, tier, label.as_deref(), None)?;
            guard_given_up_label(&tx, path, venue, label.as_deref(), None)?;
            // The row is born ACTIVE, so it may not share its address with another active row.
            guard_active_label(&tx, path, venue, label.as_deref(), None)?;
            // `label` is written as supplied — `NULL` for the unlabelled account. `venue` and
            // `tier` are the caller's; the tier is an `AccountTier`, bound as its one spelling, so
            // the table's `CHECK (tier IN …)` cannot refuse it. `active` takes the column's `DEFAULT 1`; `venue_account_id`, `parent_id`,
            // `last_verified_at` and `notes` stay NULL — a new row knows nothing about its book,
            // and filling one in is `set_venue_account_id`'s job and nobody else's. The venue is
            // written through `crate::schema::VenueLink`, the way every other writer of the link
            // writes it: the number from the `venue` parameter in a sub-select.
            let link = crate::schema::VenueLink::of(&tx, "account", "a")
                .map_err(|e| StoreError::sql(path, e))?;
            tx.execute(
                &format!(
                    "INSERT INTO account ({}, tier, label) VALUES ({}, ?2, ?3)",
                    link.columns,
                    link.values("?1")
                ),
                (venue, tier.as_str(), label.as_deref()),
            )
            .map_err(|e| StoreError::sql(path, e))?;
            let id = tx.last_insert_rowid();
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: None, after, verb, changed: true, keys: Vec::new() }
        }
        AccountEdit::Rename { id, .. } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            let keys = account_key_names(&tx, path, id)?;
            if before.label == label {
                // Already exactly this label. Not an error — see `AccountWrite::changed`.
                let out = AccountWrite {
                    after: Some(before.clone()),
                    before: Some(before),
                    verb,
                    changed: false,
                    keys,
                };
                return commit_account_write(tx, path, out);
            }
            guard_reserved_label(path, &before.venue, label.as_deref())?;
            guard_account_label(&tx, path, &before.venue, before.tier, label.as_deref(), Some(id))?;
            guard_given_up_label(&tx, path, &before.venue, label.as_deref(), Some(id))?;
            // An INACTIVE row may take any free label: the address is asked again at its activation.
            if before.active {
                guard_active_label(&tx, path, &before.venue, label.as_deref(), Some(id))?;
            }
            tx.execute("UPDATE account SET label = ?2 WHERE id = ?1", (id, label.as_deref()))
                .map_err(|e| StoreError::sql(path, e))?;
            tx.execute(
                "INSERT OR IGNORE INTO account_former_label (account_id, label) VALUES (?1, ?2)",
                (id, label_word(before.label.as_deref())),
            )
            .map_err(|e| StoreError::sql(path, e))?;
            // Taken back, it is carried again rather than given up.
            tx.execute(
                "DELETE FROM account_former_label WHERE account_id = ?1 AND label = ?2",
                (id, label_word(label.as_deref())),
            )
            .map_err(|e| StoreError::sql(path, e))?;
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: Some(before), after, verb, changed: true, keys }
        }
        AccountEdit::SetActive { id, active } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            let keys = account_key_names(&tx, path, id)?;
            if before.active == active {
                let out = AccountWrite {
                    after: Some(before.clone()),
                    before: Some(before),
                    verb,
                    changed: false,
                    keys,
                };
                return commit_account_write(tx, path, out);
            }
            // ⚠ RE-ACTIVATING can collide where deactivating never can: while this row was off,
            // another row may have become the ACTIVE one under its address (decision 0274). Its
            // BOOK is no question here: a venue account number is not unique.
            if active {
                guard_active_label(&tx, path, &before.venue, before.label.as_deref(), Some(id))?;
            }
            tx.execute("UPDATE account SET active = ?2 WHERE id = ?1", (id, i64::from(active)))
                .map_err(|e| StoreError::sql(path, e))?;
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: Some(before), after, verb, changed: true, keys }
        }
        AccountEdit::SetTier { id, tier } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            let keys = account_key_names(&tx, path, id)?;
            if before.tier == tier {
                // Already exactly this tier. Not an error — see `AccountWrite::changed`.
                let out = AccountWrite {
                    after: Some(before.clone()),
                    before: Some(before),
                    verb,
                    changed: false,
                    keys,
                };
                return commit_account_write(tx, path, out);
            }
            // ⚠ The row is moving ACROSS `UNIQUE (venue, tier, label)`, so the destination tier's
            // guards are the create guards, asked with the label the row already carries. The
            // unlabelled arm is the one that matters and the one no index can make: moving an
            // unlabelled row onto a tier that already has one makes two accounts one address.
            guard_account_label(&tx, path, &before.venue, tier, before.label.as_deref(), Some(id))?;
            // ⚠ A margin leverage stated while the row ran at another tier does NOT cross onto `live`
            // (review r2, finding 3). On a venue that POSTS the figure (`LeverageMeans::Posted`) a `live`
            // row that states one makes the node WRITE it to the real account at the next start, and a
            // default binance row also derives a mainnet lane twin; the keys move with the row, so a
            // demo row with a figure moved to `live` would arm a mainnet write nobody stated at `live`.
            // The same UPDATE clears it, and the reply says so (`AccountWrite::before`/`after`): the
            // owner states a live figure on purpose through `set-leverage`.
            let clears_leverage = tier == AccountTier::Live
                && before.leverage.is_some()
                && vike_venues::leverage_venue(&before.venue)
                    .is_some_and(|v| v.means == vike_venues::LeverageMeans::Posted);
            let moved = if clears_leverage {
                tx.execute(
                    "UPDATE account SET tier = ?2, leverage = NULL WHERE id = ?1",
                    (id, tier.as_str()),
                )
            } else {
                tx.execute("UPDATE account SET tier = ?2 WHERE id = ?1", (id, tier.as_str()))
            };
            moved.map_err(|e| StoreError::sql(path, e))?;
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: Some(before), after, verb, changed: true, keys }
        }
        AccountEdit::SetMaxExposure { id, max_exposure } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            let keys = account_key_names(&tx, path, id)?;
            if before.max_exposure == max_exposure {
                // Already exactly this ceiling. Not an error — see `AccountWrite::changed`.
                let out = AccountWrite {
                    after: Some(before.clone()),
                    before: Some(before),
                    verb,
                    changed: false,
                    keys,
                };
                return commit_account_write(tx, path, out);
            }
            tx.execute(
                "UPDATE account SET max_exposure = ?2 WHERE id = ?1",
                (id, max_exposure.map(AccountRowMaxExposure::get)),
            )
            .map_err(|e| StoreError::sql(path, e))?;
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: Some(before), after, verb, changed: true, keys }
        }
        AccountEdit::SetLeverage { id, leverage } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            let keys = account_key_names(&tx, path, id)?;
            if before.leverage == leverage {
                // Already exactly this leverage. Not an error — see `AccountWrite::changed`.
                let out = AccountWrite {
                    after: Some(before.clone()),
                    before: Some(before),
                    verb,
                    changed: false,
                    keys,
                };
                return commit_account_write(tx, path, out);
            }
            tx.execute(
                "UPDATE account SET leverage = ?2 WHERE id = ?1",
                (id, leverage.map(AccountLeverage::get)),
            )
            .map_err(|e| StoreError::sql(path, e))?;
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: Some(before), after, verb, changed: true, keys }
        }
        AccountEdit::SetSymbol { id, .. } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            let keys = account_key_names(&tx, path, id)?;
            if before.symbol == symbol {
                // Already exactly this symbol. Not an error — see `AccountWrite::changed`.
                let out = AccountWrite {
                    after: Some(before.clone()),
                    before: Some(before),
                    verb,
                    changed: false,
                    keys,
                };
                return commit_account_write(tx, path, out);
            }
            tx.execute("UPDATE account SET symbol = ?2 WHERE id = ?1", (id, symbol.as_deref()))
                .map_err(|e| StoreError::sql(path, e))?;
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: Some(before), after, verb, changed: true, keys }
        }
        AccountEdit::SetMarginMode { id, margin_mode } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            let keys = account_key_names(&tx, path, id)?;
            if before.margin_mode == margin_mode {
                // Already exactly this mode. Not an error — see `AccountWrite::changed`.
                let out = AccountWrite {
                    after: Some(before.clone()),
                    before: Some(before),
                    verb,
                    changed: false,
                    keys,
                };
                return commit_account_write(tx, path, out);
            }
            // The column's ONE spelling, the type's own word (`Isolated` was refused before the store opened).
            tx.execute(
                "UPDATE account SET margin_mode = ?2 WHERE id = ?1",
                (id, margin_mode.map(super::model::margin_mode_column_word)),
            )
            .map_err(|e| StoreError::sql(path, e))?;
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: Some(before), after, verb, changed: true, keys }
        }
        AccountEdit::SetFact { id, fact, .. } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            // `symbol` holds the value, held to its floor above.
            if let (AccountFact::LaneTwinSymbol, Some(value)) = (fact, symbol.as_deref())
                && let Some(why) = lane_twin_fact_refusal(&before, value)
            {
                return Err(refuse(StoreErrorKind::AccountFactRefused {
                    id,
                    fact: fact.as_str(),
                    why,
                }));
            }
            let keys = account_key_names(&tx, path, id)?;
            if before.fact(fact) == symbol.as_deref() {
                // Already exactly this value. Not an error - see `AccountWrite::changed`.
                let out = AccountWrite {
                    after: Some(before.clone()),
                    before: Some(before),
                    verb,
                    changed: false,
                    keys,
                };
                return commit_account_write(tx, path, out);
            }
            match symbol.as_deref() {
                Some(value) => tx.execute(
                    "INSERT INTO account_fact (account_id, name, value) VALUES (?1, ?2, ?3) \
                     ON CONFLICT (account_id, name) DO UPDATE SET value = excluded.value",
                    (id, fact.as_str(), value),
                ),
                None => tx.execute(
                    "DELETE FROM account_fact WHERE account_id = ?1 AND name = ?2",
                    (id, fact.as_str()),
                ),
            }
            .map_err(|e| StoreError::sql(path, e))?;
            let after = account_row(&tx, path, id)?;
            AccountWrite { before: Some(before), after, verb, changed: true, keys }
        }
        AccountEdit::Remove { id } => {
            let Some(before) = account_row(&tx, path, id)? else {
                return Err(refuse(StoreErrorKind::NoSuchAccount { id }));
            };
            let keys = account_key_names(&tx, path, id)?;
            // ⚠ THE REFUSAL THE WHOLE VERB IS BUILT AROUND, and it is a PRE-CHECK over a
            // second-layer guarantee: the foreign key refuses this delete anyway, but its words
            // name nothing. See `StoreErrorKind::AccountHasCredentials`.
            if !keys.is_empty() {
                return Err(refuse(StoreErrorKind::AccountHasCredentials {
                    id,
                    venue: before.venue.clone(),
                    tier: before.tier,
                    keys,
                }));
            }
            // ⚠ …and the rows that are NOT live but still name this account: a delete's RETIRED
            // row above all (decision 0144), which the foreign key counts exactly as it counts a
            // live one. Same pre-check shape, so the refusal names keys rather than reading
            // `FOREIGN KEY constraint failed`. See `StoreErrorKind::AccountHoldsRetiredCredentials`.
            let retired = retired_key_names(&tx, path, id)?;
            if !retired.is_empty() {
                return Err(refuse(StoreErrorKind::AccountHoldsRetiredCredentials {
                    id,
                    venue: before.venue.clone(),
                    tier: before.tier,
                    keys: retired,
                }));
            }
            // ⚠ A SUB-ACCOUNT's master may not vanish under it either: `account.parent_id
            // REFERENCES account(id)` is the same `NO ACTION` clause, so the engine refuses that
            // too. Nothing writes `parent_id` in this tree today, so there is no pre-check for it
            // and no message to write — the day something does, this is where the refusal goes.
            // ⚠ **THIS STATEMENT USED TO BE WHAT MADE AN `account.id` REUSABLE — it is the only
            // one in the tree that frees a number, and since stage 4 that number stays freed.**
            // The comment here read: *"`account.id INTEGER PRIMARY KEY` carries no `AUTOINCREMENT`
            // (the schema has none anywhere), so SQLite hands a new row `max(rowid) + 1`: deleting
            // the row with the LARGEST id frees that id for the next `Create`. Remove account 16,
            // add an account, and the new one IS account 16."* [`AccountRow::id`]'s own doc had
            // promised ids were never reused within a file, justified by *"nothing in this crate
            // ever deletes a row"*, and this line is what falsified that.
            //
            // The cure is the spec's §4.1 — `id INTEGER PRIMARY KEY AUTOINCREMENT`, which SQLite
            // cannot add by `ALTER`, so it was delivered by a table REBUILD. The engine now keeps a
            // high-water mark and this `DELETE` does not move it, so an id an operator, a runbook, a
            // GUI cell or a wire client remembered names the removed account or nothing at all,
            // never a stranger.
            // `crates/vike-secrets/tests/accounts/lifecycle.rs`'s
            // `a_removed_id_is_never_handed_to_the_next_created_account` is the pin, inverted from
            // the one that used to record the reuse.
            //
            // ⚠ What did NOT change: the ECHO is still the identification. `vike-trader`'s `echo_row`
            // prints the row's credential KEY NAMES before the ceremony, because an id is only
            // stable for the life of ONE database file and a re-migration re-numbers everything.
            //
            // The refusals above mean this row never held a key, so nothing ever signed under its
            // old labels and they go free with it.
            tx.execute("DELETE FROM account_former_label WHERE account_id = ?1", [id])
                .map_err(|e| StoreError::sql(path, e))?;
            // The facts the row stated go with it (the journal's `before` carries them).
            tx.execute("DELETE FROM account_fact WHERE account_id = ?1", [id])
                .map_err(|e| StoreError::sql(path, e))?;
            tx.execute("DELETE FROM account WHERE id = ?1", [id])
                .map_err(|e| StoreError::sql(path, e))?;
            AccountWrite {
                before: Some(before),
                after: None,
                verb,
                changed: true,
                keys: Vec::new(),
            }
        }
    };
    commit_account_write(tx, path, out)
}

/// One `account` row by id, read INSIDE the transaction that is about to write it — so the echo a
/// caller renders is what the write actually saw, not what a read beforehand happened to find.
fn account_row(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    id: i64,
) -> Result<Option<AccountRow>, StoreError> {
    let select = account_select(tx).map_err(|e| StoreError::sql(path, e))?;
    let row = tx
        .query_row(&format!("{select} WHERE a.id = ?1"), [id], account_from_row)
        .optional()
        .map_err(|e| StoreError::sql(path, e))?;
    let mut rows: Vec<AccountRow> = row.into_iter().collect();
    load_facts(tx, &mut rows).map_err(|e| StoreError::sql(path, e))?;
    Ok(rows.pop())
}

/// Why `row` may not state `value` as its lane twin's symbol ([`AccountFact::LaneTwinSymbol`]), or `None`: the
/// row must be its venue's UNLABELLED account (the twin is derived from that row alone), the venue must have a
/// lane twin (`vike_venues::lane_twin`), and `value` must sit on the twin's lane.
fn lane_twin_fact_refusal(row: &AccountRow, value: &str) -> Option<String> {
    let Some(twin) = vike_venues::lane_twin(&row.venue) else {
        return Some(format!("{} has no lane twin, so nothing would read it", row.venue));
    };
    if row.label.is_some() {
        return Some(format!(
            "a {} lane twin is derived from the venue's UNLABELLED account only, and this row is labelled",
            row.venue
        ));
    }
    (!twin.on_lane(value)).then(|| {
        format!(
            "`{value}` is not on the twin's lane (a {} lane twin's symbol ends in `{}` or is a dated \
             contract's `_YYMMDD`): a twin on its parent's lane would be a second signing engine on the parent's \
             market",
            row.venue, twin.lane
        )
    })
}

/// The live credential key NAMES one account owns.
///
/// ⚠ **`SELECT name` — there is no `value` column in this statement**, which is what makes every
/// refusal and every echo built from it structurally incapable of carrying a credential, exactly as
/// [`read_account_keys`] is. `superseded_at IS NULL` matches that reader too: a name rotated out is
/// not evidence about who the row is today.
fn account_key_names(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    id: i64,
) -> Result<Vec<String>, StoreError> {
    names_of(
        tx,
        path,
        id,
        "SELECT name FROM credential \
         WHERE account_id = ?1 AND superseded_at IS NULL ORDER BY name",
    )
}

/// The NON-live credential key NAMES still filed against one account — a delete's retired rows
/// and any superseded spelling — sorted and deduplicated. [`account_key_names`]' complement, and
/// `SELECT DISTINCT name` for its reason: no `value` column, so nothing built from it can carry one.
fn retired_key_names(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    id: i64,
) -> Result<Vec<String>, StoreError> {
    names_of(
        tx,
        path,
        id,
        "SELECT DISTINCT name FROM credential \
         WHERE account_id = ?1 AND superseded_at IS NOT NULL ORDER BY name",
    )
}

/// The one-column `name` rows `select` returns for account `id` (`?1`), in its order.
fn names_of(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    id: i64,
    select: &str,
) -> Result<Vec<String>, StoreError> {
    let mut stmt = tx.prepare(select).map_err(|e| StoreError::sql(path, e))?;
    let rows =
        stmt.query_map([id], |r| r.get::<_, String>(0)).map_err(|e| StoreError::sql(path, e))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| StoreError::sql(path, e))?);
    }
    Ok(out)
}

/// **A label a venue's lane twin is derived under is not an operator's to give** (`vike_venues::lane_twin`:
/// binance's `PERP`). Only a CREATE and a RENAME ask it: a row that already carries the label (written
/// before the reservation) keeps working, and the twin stands down for it (`AccountRows::derive_lane_twins`).
fn guard_reserved_label(path: &Path, venue: &str, label: Option<&str>) -> Result<(), StoreError> {
    match label {
        Some(label) if vike_venues::is_lane_twin_label(venue, label) => Err(StoreError {
            path: path.to_path_buf(),
            kind: StoreErrorKind::AccountLabelReserved {
                venue: venue.to_string(),
                label: label.to_string(),
            },
        }),
        _ => Ok(()),
    }
}

/// The three LABEL guards, asked of the `(venue, tier)` that is about to carry `label`.
///
/// `exclude` is the row being edited, so a rename to the label a row already carries is not refused
/// by the row itself. Each guard asks a question the schema either cannot answer
/// ([`StoreErrorKind::AmbiguousUnlabelledAccount`], [`StoreErrorKind::AccountLabelHeldAsBook`]) or
/// answers without naming anybody ([`StoreErrorKind::AccountLabelTaken`]).
fn guard_account_label(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    venue: &str,
    tier: AccountTier,
    label: Option<&str>,
    exclude: Option<i64>,
) -> Result<(), StoreError> {
    let refuse = |kind| StoreError { path: path.to_path_buf(), kind };
    // No row can carry a negative rowid, so this is "exclude nothing" without a second statement.
    let exclude = exclude.unwrap_or(-1);
    // The venue by its NUMBER: every caller runs inside `edit_account`'s transaction, and
    // `venue_id` is `NOT NULL` on every row.
    let of_venue = crate::schema::venue_is("venue_id", "?1");
    match label {
        // ⚠ THE AMBIGUITY GUARD. `UNIQUE (venue_id, tier, label)` cannot make this one: NULLs are
        // distinct in a SQLite index, so the engine would take a second unlabelled row happily —
        // and a mount of that `(venue, tier)`'s default account would then have two rows to pick
        // from (`crate::account_directory::AccountDirectory::account_row` refuses to).
        None => {
            let holder: Option<i64> = tx
                .query_row(
                    &format!(
                        "SELECT id FROM account \
                         WHERE {of_venue} AND tier = ?2 AND label IS NULL AND id <> ?3"
                    ),
                    (venue, tier.as_str(), exclude),
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| StoreError::sql(path, e))?;
            if let Some(holder) = holder {
                return Err(refuse(StoreErrorKind::AmbiguousUnlabelledAccount {
                    venue: venue.to_string(),
                    tier,
                    holder,
                }));
            }
        }
        Some(label) => {
            let holder: Option<i64> = tx
                .query_row(
                    &format!(
                        "SELECT id FROM account \
                         WHERE {of_venue} AND tier = ?2 AND label = ?3 AND id <> ?4"
                    ),
                    (venue, tier.as_str(), label, exclude),
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| StoreError::sql(path, e))?;
            if let Some(holder) = holder {
                return Err(refuse(StoreErrorKind::AccountLabelTaken {
                    venue: venue.to_string(),
                    tier,
                    label: label.to_string(),
                    holder,
                }));
            }
            // ⚠ The label against another row's BOOK, scoped to ACTIVE rows —
            // `vike_dukascopy::resolve_account` filters on `active` before it
            // matches either column, so an inactive row naming this string cannot make a mount
            // ambiguous and refusing for it would refuse a legitimate state.
            let holder: Option<i64> = tx
                .query_row(
                    &format!(
                        "SELECT id FROM account \
                         WHERE {of_venue} AND venue_account_id = ?2 AND active = 1 AND id <> ?3"
                    ),
                    (venue, label, exclude),
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| StoreError::sql(path, e))?;
            if let Some(holder) = holder {
                return Err(refuse(StoreErrorKind::AccountLabelHeldAsBook {
                    venue: venue.to_string(),
                    label: label.to_string(),
                    holder,
                }));
            }
        }
    }
    Ok(())
}

/// How `account_former_label` spells a label: the unlabelled address as the word no label can be.
fn label_word(label: Option<&str>) -> &str {
    label.unwrap_or(RESERVED_DEFAULT_LABEL)
}

/// **A label another row of this venue gave up is not this row's to take**, at ANY tier: a route key
/// (`binance#ALT`) carries no tier, so a mount, a journal, a resting order or a person still saying the
/// word means the row that left it, and every reader downstream resolves the word to whichever row
/// carries it now. `exclude` is the row being edited: its own old word is its own to take back. Asked
/// by a create and a rename alone: no other act gives a row a label.
fn guard_given_up_label(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    venue: &str,
    label: Option<&str>,
    exclude: Option<i64>,
) -> Result<(), StoreError> {
    let word = label_word(label);
    let holder: Option<i64> = tx
        .query_row(
            &format!(
                "SELECT f.account_id FROM account_former_label f \
                 JOIN account a ON a.id = f.account_id \
                 WHERE {} AND f.label = ?2 AND f.account_id <> ?3",
                crate::schema::venue_is("a.venue_id", "?1")
            ),
            (venue, word, exclude.unwrap_or(-1)),
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| StoreError::sql(path, e))?;
    match holder {
        Some(holder) => Err(StoreError {
            path: path.to_path_buf(),
            kind: StoreErrorKind::AccountLabelGivenUp {
                venue: venue.to_string(),
                label: word.to_string(),
                holder,
            },
        }),
        None => Ok(()),
    }
}

/// **One ACTIVE row per address** (decision 0274): `<venue>/<LABEL>`, and `<venue>/DEFAULT` for no
/// label, names exactly one account across EVERY tier, because the address carries none (the route
/// key is `venue#LABEL`, and two active non-paper tiers under one label are `TierConflict`: neither
/// runs). Asked of a row about to be ACTIVE under `label`: a create (born active), a rename of an
/// active row, an activation. `exclude` is the row itself. A store that already holds such a pair is
/// read as it is (`AccountRows::shared_addresses`); only the edit that would make one is refused.
fn guard_active_label(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    venue: &str,
    label: Option<&str>,
    exclude: Option<i64>,
) -> Result<(), StoreError> {
    // `IS`, not `=`: `NULL IS NULL` is true, so the unlabelled address is one address too.
    let holder: Option<i64> = tx
        .query_row(
            &format!(
                "SELECT id FROM account WHERE {} AND active = 1 AND label IS ?2 AND id <> ?3 \
                 ORDER BY id",
                crate::schema::venue_is("venue_id", "?1")
            ),
            (venue, label, exclude.unwrap_or(-1)),
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| StoreError::sql(path, e))?;
    match holder {
        Some(holder) => Err(StoreError {
            path: path.to_path_buf(),
            kind: StoreErrorKind::AccountLabelInUse {
                venue: venue.to_string(),
                label: label_word(label).to_string(),
                holder,
            },
        }),
        None => Ok(()),
    }
}

/// Commit an [`edit_account`] transaction and hand back its result — the two lines every arm ends
/// with, so an early return on a no-op path cannot forget the commit.
fn commit_account_write(
    tx: rusqlite::Transaction<'_>,
    path: &Path,
    out: AccountWrite,
) -> Result<AccountWrite, StoreError> {
    tx.commit().map_err(|e| StoreError::sql(path, e))?;
    Ok(out)
}
