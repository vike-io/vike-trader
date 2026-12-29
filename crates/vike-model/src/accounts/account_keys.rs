//! `account_keys` — **which account of a venue**: the operator's LABEL for an `account` row, and
//! the ROUTING key that addresses one account's engine.
//!
//! # A label names an account ROW, never a credential name
//!
//! An operator may hold several accounts of one venue — demo and live, or two books at one tier —
//! and each is an `account` row of the settings database with its own `tier`, `active` flag and
//! optional `label`. Its credentials belong to the ROW (`credential.account_id`, decision 0156 item
//! 6): no credential name carries the label, the tier or the venue's own word for either, and no
//! reader parses one out of a name. This module is the label's grammar ([`AccountLabel`]), the
//! account key's ([`AccountRef`], whose WORD is the routing key), the book token's
//! ([`parse_book_token`]) and the account a peer names, which this build may not know
//! ([`AccountNamed`]), nothing more.
//!
//! # The account key is a TYPE; its word is text only at a boundary
//!
//! One event-driven engine keys each execution/data client on its ACCOUNT rather than on the venue
//! name, so two clients for one venue with different credentials coexist by taking different keys.
//! That key is [`AccountRef`]: a [`crate::Venue`] and an [`AccountLabel`], `Copy`, compared by a venue
//! byte and an interned label's pointer, never by text (the owner's rule of 2026-11-27: a name becomes
//! a typed value once, at entry). Its WORD ([`AccountRef::word`], read back by
//! [`AccountRef::from_word`]) is the routing key every journal, wire, SQLite row and lock filename
//! already spells: the bare venue id for [`AccountLabel::Default`], `venue#LABEL` for a labelled
//! account, so a single-account box is addressed exactly as before, byte for byte. Serde writes and
//! reads that word.
//!
//! A label is `[A-Z0-9]+` ([`AccountLabel::parse`]): it becomes a component of a lock FILENAME and
//! of a routing key, so it is charset-restricted and bounded, which is also what makes it an interned
//! name ([`vike_marketdata::Symbol`]): the table never frees, and a label is a bounded, repeated name.

#[cfg(doc)]
use crate::venues::VENUES;

/// The longest label accepted. A label becomes a component of
/// `vike_boot::live_lock::LiveLock`'s `LIVE-<route_key>.lock` filename, so it is bounded for the
/// same reason it is charset-restricted: a name that cannot be written to disk is a mount that
/// fails at the last possible moment.
pub const MAX_LABEL_LEN: usize = 24;

/// The label spelling RESERVED for the unlabelled account, refused as a label of its own.
///
/// An operator writing `DEFAULT` means the account they already have — the venue's account row with
/// no label — so accepting it would create a second, silent name for one account. Refused by name
/// instead.
pub const RESERVED_DEFAULT_LABEL: &str = "DEFAULT";

/// What a screen CALLS the unlabelled account ([`AccountLabel::Default`]) while its venue holds only
/// one: the Trade window's picker and account button, the Account window and the equity panel all
/// name it with this word, so one account never reads two ways. A display word only: it is never a
/// label, never stored and never sent.
pub const UNLABELLED_ACCOUNT_NAME: &str = "main";

/// **Which account of a venue** — the unlabelled one, or an operator-named one.
///
/// `Default` is not "no account": it is THE account a single-account box has, and every path here
/// renders it exactly as today's spellings render it.
///
/// # Serde goes THROUGH [`AccountLabel::parse`], and that is the point
///
/// A mount now names its account (`vike_execution::MountSpec::account`, which crosses the tradehub wire
/// and is persisted in `vike_tradehub_core::mount_topology`'s `runtime_mounts.json`), so a label reaches
/// this type from a FILE and from a SOCKET as well as from a `parse` call. Deriving the enum's
/// serde would have let `"DEFAULT"`, `"alt"`, an underscore and a 40-character name across both,
/// each of which is a refusal [`AccountLabel::parse`] already makes — and a check somebody has to
/// remember at every deserialization site is a check that will be missed at one of them.
///
/// So the impls below are hand-written over a `String`: DESERIALIZING is `parse`, verbatim, and
/// SERIALIZING is the label text. `AccountLabel::Default` has no text by design (see
/// [`AccountLabel::text`]), so it is not representable on the wire at all — which is correct rather
/// than a gap: every carrier of this type spells the default account as an ABSENT field
/// (`Option<AccountLabel>` with `skip_serializing_if = "Option::is_none"`), so an account-less
/// mount emits no key and a pre-change file still parses. A `Serialize` call on `Default` is
/// therefore an error naming [`RESERVED_DEFAULT_LABEL`], not a silently-emitted string that would
/// fail to round-trip.
///
/// `Copy`: a label is an interned name ([`vike_marketdata::Symbol`], one pointer), so an
/// [`AccountRef`] copies, compares and hashes without reading text. `Ord` is the label TEXT's order, as
/// when it held a `String`; `Debug` prints `Named("ALT")` as it did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountLabel {
    /// The venue's account row with no label — the account a single-account box has.
    #[default]
    Default,
    /// An operator-named account — an `account` row whose `label` is `ALT`. Always
    /// [`AccountLabel::parse`]-validated, so the inner text is `[A-Z0-9]` of at most
    /// [`MAX_LABEL_LEN`] characters and is never [`RESERVED_DEFAULT_LABEL`].
    Named(vike_marketdata::Symbol),
}

/// Why a would-be account label was refused. One variant per distinct operator mistake, for
/// the reason `crates/vike-model/src/accounts/arming.rs`'s `ArmingBlock` has one per distinct cause:
/// each has a different fix, and a single `Invalid(String)` would make the caller re-derive which.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccountKeyError {
    /// An empty label.
    EmptyLabel,
    /// A byte outside `[A-Z0-9]`. Carries the offender so the message can name it.
    LabelChar(char),
    /// Longer than [`MAX_LABEL_LEN`]; carries the length that was offered.
    LabelTooLong(usize),
    /// Exactly [`RESERVED_DEFAULT_LABEL`] — see that constant.
    ReservedLabel,
}

impl std::fmt::Display for AccountKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccountKeyError::EmptyLabel => write!(
                f,
                "an empty account label — the label is the part that names WHICH account, so an \
                 empty one names none"
            ),
            AccountKeyError::LabelChar(c) => {
                write!(f, "an account label is A-Z and 0-9 only, and {c:?} is neither")
            }
            AccountKeyError::LabelTooLong(n) => write!(
                f,
                "an account label is at most {MAX_LABEL_LEN} characters and this one is {n} — the \
                 label becomes part of a lock FILENAME"
            ),
            AccountKeyError::ReservedLabel => write!(
                f,
                "`{RESERVED_DEFAULT_LABEL}` is reserved for the venue's account row with no \
                 label, so naming it here would be a second name for one account"
            ),
        }
    }
}

impl AccountLabel {
    /// Validate an operator-supplied label. See [`AccountKeyError`] for every refusal.
    ///
    /// ⚠ Case-SENSITIVE, and deliberately not repaired: `alt` is refused rather than uppercased,
    /// for the reason `crates/vike-model/src/venues/mod.rs`'s `Venue::from_word` refuses `Bybit` — a
    /// spelling the loader fixes on the operator's behalf is a spelling nobody learns, and the
    /// labelled key in their credential store would then not match the label in their policy file.
    ///
    /// # Errors
    /// [`AccountKeyError`] naming the first thing wrong with `text`.
    pub fn parse(text: &str) -> Result<AccountLabel, AccountKeyError> {
        if text.is_empty() {
            return Err(AccountKeyError::EmptyLabel);
        }
        if text.len() > MAX_LABEL_LEN {
            return Err(AccountKeyError::LabelTooLong(text.len()));
        }
        if let Some(c) = text.chars().find(|c| !c.is_ascii_uppercase() && !c.is_ascii_digit()) {
            return Err(AccountKeyError::LabelChar(c));
        }
        if text == RESERVED_DEFAULT_LABEL {
            return Err(AccountKeyError::ReservedLabel);
        }
        Ok(AccountLabel::Named(vike_marketdata::Symbol::new(text)))
    }

    /// Is this the account an unlabelled key addresses?
    #[must_use]
    pub fn is_default(&self) -> bool {
        matches!(self, AccountLabel::Default)
    }

    /// The label text, or `None` for [`AccountLabel::Default`] — which has no text BY DESIGN: the
    /// default account's key carries no label, so rendering one would be inventing a spelling that
    /// appears in no file.
    #[must_use]
    pub fn text(&self) -> Option<&'static str> {
        match self {
            AccountLabel::Default => None,
            AccountLabel::Named(l) => Some(l.as_str()),
        }
    }
}

/// **The WIRE's spelling of an account, which admits one word [`AccountLabel::parse`] refuses.**
///
/// Accepts [`RESERVED_DEFAULT_LABEL`] and answers [`AccountLabel::Default`]; delegates
/// everything else to [`AccountLabel::parse`] verbatim, so every other rule — the charset, the
/// length bound, the case-sensitivity — has exactly one implementation and cannot drift.
///
/// # ⚠ The asymmetry is the point, and it is two different questions
///
/// `AccountLabel::parse` refuses the reserved word because as an account LABEL it would be *"a
/// second name for one account"* — the default account already has a home, the venue's account row
/// with no label. **On the wire there is no second home**: a routing DESTINATION for the default
/// account has exactly one spelling, and this is it.
///
/// Without this function the original account becomes UNADDRESSABLE over the wire the moment an
/// operator adds a second one to that venue — a hole the absent-means-default convention cannot
/// close, because ABSENCE is exactly what cannot be trusted across a version boundary: an old
/// node drops a field it does not know, and the frame that arrives is byte-identical to one
/// that named no account at all.
///
/// So the wire has three states, and `Option<AccountLabel>` is how a caller reads them:
///
/// | on the wire | this function | means |
/// |---|---|---|
/// | field absent | not called | the sender named NO account |
/// | `"DEFAULT"` | `Ok(AccountLabel::Default)` | the sender named the unlabelled account |
/// | `"ALT"` | `Ok(AccountLabel::Named("ALT"))` | the sender named account `ALT` |
///
/// ⚠ **Nothing about [`AccountLabel`]'s own serde changes**, so an account label keeps refusing
/// the reserved spelling exactly as it does today. This is a wire PARSER, not a second
/// `Deserialize`.
///
/// # Errors
/// [`AccountKeyError`] naming the first thing wrong with `text` — the same set
/// [`AccountLabel::parse`] answers with, minus [`AccountKeyError::ReservedLabel`], which this
/// spelling cannot produce.
pub fn parse_wire_account(text: &str) -> Result<AccountLabel, AccountKeyError> {
    if text == RESERVED_DEFAULT_LABEL {
        return Ok(AccountLabel::Default);
    }
    AccountLabel::parse(text)
}

/// The forms of a book token: the roster AND the text every refusal of [`parse_book_token`] carries.
/// ⚠ Adding a form means adding it HERE, which is what keeps the refusals from going stale.
pub const BOOK_FORMS: &str = "<venue> | <venue>/<LABEL> | <venue>/DEFAULT | @<mark>";

/// **THE reading of a book token** (`vike-trader`'s book positional, the Telegram channel's venue word):
/// the venue it names, and the account. Pure, and only the operator's surfaces call it.
///
/// | token | venue | account |
/// |---|---|---|
/// | `binance` | `binance` | `None`: names NO account, which the node's door takes only where the venue has one (decision 0254) |
/// | `binance/DEFAULT` | `binance` | `Some(AccountLabel::Default)` |
/// | `binance/ALT` | `binance` | `Some(AccountLabel::Named("ALT"))` |
///
/// ⚠ **A route key (`binance#ALT`) is recognised so it can be REFUSED WELL, and it is not a spelling an
/// operator would never type:** the node prints it ([`route_key_of`] renders it,
/// `vike_tradehub_client::wire::VenueBlockWire`'s `route_key` publishes it on every read) and
/// `crates/vike-mcp/src/venue_gate.rs`'s `venue_verdict` tells a caller to copy it EXACTLY. Unrecognised,
/// it is a bare venue literally named `binance#ALT`: no engine answers to that, so it fails late at the
/// node, or not at all while the door's roster is empty before the first publish. A mark (`@hedge`) is
/// recognised for the same reason: a form this cannot yet honour, never an unknown venue.
///
/// # Errors
/// The sentence that says what is wrong with `token` and ends naming the forms. A malformed label is
/// [`parse_wire_account`]'s own refusal, never re-worded.
pub fn parse_book_token(token: &str) -> Result<(&str, Option<AccountLabel>), String> {
    if token.is_empty() {
        return Err(format!("an empty book selector - expected one of: {BOOK_FORMS}"));
    }
    if let Some(name) = token.strip_prefix('@') {
        return Err(format!(
            "`@{name}` is a MARK, and marks are not built yet - name the book directly. \
             The forms are: {BOOK_FORMS}"
        ));
    }
    if let Some((venue, label)) = token.split_once('#') {
        return Err(format!(
            "'{token}' is a ROUTE KEY, not a book selector — this plane has ONE addressing \
             grammar and it spells an account with '/', never '#'. Name it as `{venue}/{label}` \
             instead. The forms are: {BOOK_FORMS}"
        ));
    }
    let (venue, account) = match token.split_once('/') {
        None => (token, None),
        Some((v, rest)) => {
            if rest.contains('/') {
                return Err(format!(
                    "'{token}' has more than one '/' - a selector names a venue and at most one \
                     account. The forms are: {BOOK_FORMS}"
                ));
            }
            let label = parse_wire_account(rest)
                .map_err(|e| format!("'{token}': {e} The forms are: {BOOK_FORMS}"))?;
            (v, Some(label))
        }
    };
    if venue.is_empty() {
        return Err(format!("'{token}' names no venue - expected one of: {BOOK_FORMS}"));
    }
    Ok((venue, account))
}

/// A strategy's leg on ANOTHER venue's account, as [`parse_leg_name`] reads it out of `SYMBOL@BOOK`
/// (decision 0293).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegOnAccount<'a> {
    /// The instrument's user name, as that account books it and its venue is sent it.
    pub symbol: &'a str,
    /// The venue the book token names.
    pub venue: &'a str,
    /// The account the book token names; `None` for a bare venue, which names its account only
    /// where the node runs exactly one engine of that venue (the mount's own rule).
    pub account: Option<AccountLabel>,
}

/// **THE reading of a strategy's leg name** (decision 0293): `SYMBOL@BOOK` is the instrument `SYMBOL`
/// on the account the book token `BOOK` names ([`parse_book_token`]: `venue`, `venue/LABEL` or
/// `venue/DEFAULT`), so two venues' `BTCUSDT.P` (one user name on every venue) are two legs a strategy
/// tells apart: `BTCUSDT.P@bybit/DEMO`. A name with no `@`, or with nothing before its last `@`, is a
/// plain symbol, `Ok(None)`: a leg on the mount's own account, read as it always was.
///
/// # Errors
/// A book part [`parse_book_token`] refuses, in its words, naming the leg.
pub fn parse_leg_name(name: &str) -> Result<Option<LegOnAccount<'_>>, String> {
    let Some((symbol, book)) = name.rsplit_once('@').filter(|(symbol, _)| !symbol.is_empty())
    else {
        return Ok(None);
    };
    let (venue, account) = parse_book_token(book)
        .map_err(|why| format!("the leg `{name}` names no account: {why}"))?;
    Ok(Some(LegOnAccount { symbol, venue, account }))
}

impl std::fmt::Display for AccountLabel {
    /// [`RESERVED_DEFAULT_LABEL`] for the default account, the label otherwise — a rendering for a
    /// SCREEN. [`route_key_of`] renders the default account as the bare venue id.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text().unwrap_or(RESERVED_DEFAULT_LABEL))
    }
}

impl serde::Serialize for AccountLabel {
    /// The label TEXT. [`AccountLabel::Default`] has none and is an ERROR rather than
    /// [`RESERVED_DEFAULT_LABEL`] — see the type's own doc: `DEFAULT` is exactly the spelling
    /// [`AccountLabel::parse`] refuses, so emitting it would produce a document this type cannot
    /// read back.
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.text() {
            Some(l) => s.serialize_str(l),
            None => Err(serde::ser::Error::custom(format!(
                "the DEFAULT account has no label to serialize — carry it as an ABSENT field \
                 (`Option<AccountLabel>` + `skip_serializing_if`), which is what keeps an \
                 account-less mount's bytes unchanged; `{RESERVED_DEFAULT_LABEL}` is reserved and \
                 would not parse back"
            ))),
        }
    }
}

impl<'de> serde::Deserialize<'de> for AccountLabel {
    /// [`AccountLabel::parse`], verbatim — so the wire and the sidecar make exactly the refusals
    /// the constructor makes, at the one place they can be made for every carrier at once.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        AccountLabel::parse(&text)
            .map_err(|e| serde::de::Error::custom(format!("invalid account label {text:?}: {e}")))
    }
}

/// **The serde pair for a carrier that must round-trip [`AccountLabel::Default`]** —
/// `#[serde(with = "vike_model::accounts::account_keys::wire_account_option")]` on an
/// `Option<AccountLabel>` field.
///
/// # Why this exists rather than a fix to the impls above
///
/// Those impls are RIGHT for the carriers they serve, and they refuse `Default` on purpose: the
/// default account's key carries no label, so emitting one would invent a spelling that appears in
/// no file, and [`AccountLabel::parse`] would not read it back. Every carrier that can render the
/// default account as an ABSENT field does exactly that — `vike_execution::VenueBlock::
/// account` says so in those words.
///
/// ⚠ **`vike_model::OrderRequest::account` is the carrier that CANNOT**, and the two reasons are
/// independent. `Some(Default)` and `None` ROUTE DIFFERENTLY — on a two-account venue the first
/// reaches the unlabelled book and the second is refused as ambiguous
/// (`vike_core`'s `CoreThread::ambiguous_accounts`) — so collapsing them at the serializer
/// reintroduces the misroute the whole account-routing seam exists to delete. And the journal is
/// REQUIRED to carry which account an order was for, because a journal that omits it cannot be
/// reconciled against a venue later. So the field needed a REPRESENTATION that round-trips rather
/// than a value the writer could omit.
///
/// ⚠ Before this existed, a journaling daemon that accepted `{"account":"DEFAULT"}` — which the
/// daemon edge PASSES by design, the bare venue id being that account's own route key — reached
/// `serde_json::to_vec(…).expect("JournalRecordRef serializes")` in `vike_core`'s journal writer
/// and PANICKED THE FOLD THREAD. The core died and every later command answered `Gone`.
/// `crates/vike-core/tests/journal/journal_wiring.rs`'s
/// `a_submit_naming_the_default_account_journals_and_reads_back` is the gate.
///
/// # What it emits, and why nothing already on disk moves
///
/// [`AccountLabel`]'s `Display` for the value ([`RESERVED_DEFAULT_LABEL`] for the default account, the
/// label text otherwise) and [`parse_wire_account`] to read it back — the ONE parser that admits
/// that spelling, so this introduces no second reading of `DEFAULT` anywhere. A `Named` label
/// therefore emits the SAME bytes the impls above emit and reads back identically; the only value
/// whose representation changes is the one that could not be written at all, so no existing
/// document can contain the old spelling of it. `None` is unreachable through a field that also
/// declares `skip_serializing_if = "Option::is_none"`, and is handled anyway.
///
/// Zero allocation: the emitted `&str` is borrowed from the label or is the `'static` constant.
pub mod wire_account_option {
    use super::{AccountLabel, RESERVED_DEFAULT_LABEL, parse_wire_account};
    use serde::Deserialize;

    /// See the module doc. `Some` renders through [`AccountLabel`]'s `Display`.
    ///
    /// # Errors
    /// Only what the underlying serializer raises; this function itself never refuses a value —
    /// which is the whole difference from `impl Serialize for AccountLabel`.
    pub fn serialize<S: serde::Serializer>(
        account: &Option<AccountLabel>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match account {
            None => s.serialize_none(),
            // on a lease that numbers names, the label's number there (`crate::lease_names`)
            Some(l) if crate::orders::client_id::names_numbered() => s.serialize_some(
                &crate::lease_names::label_number(Some(*l)).map_err(serde::ser::Error::custom)?,
            ),
            Some(l) => s.serialize_some(l.text().unwrap_or(RESERVED_DEFAULT_LABEL)),
        }
    }

    /// See the module doc. Reads through [`parse_wire_account`], so every rule — the charset, the
    /// length bound, the case-sensitivity — still has exactly one implementation.
    ///
    /// # Errors
    /// A label [`parse_wire_account`] refuses, named in the message.
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<AccountLabel>, D::Error> {
        if crate::orders::client_id::names_numbered() {
            let number = Option::<u32>::deserialize(d)?.unwrap_or(0);
            return crate::lease_names::label_of(number).map_err(serde::de::Error::custom);
        }
        let Some(text) = Option::<String>::deserialize(d)? else {
            return Ok(None);
        };
        parse_wire_account(&text)
            .map(Some)
            .map_err(|e| serde::de::Error::custom(format!("invalid account {text:?}: {e}")))
    }
}

/// **The serde pair for the LABEL half of a wire row that spells an account as `venue` + `label`** (the trade
/// wire's `TradeOpen`, arming row and preflight legs): `#[serde(default, with =
/// "vike_model::accounts::account_keys::label_or_null")]` on an [`AccountLabel`] field. The default account is
/// `null` and a named one its text, the bytes the `Option<String>` field wrote; `null` or an absent key reads as
/// [`AccountLabel::Default`] and a text through [`AccountLabel::parse`], so a word the text door refused
/// (`DEFAULT`, `alt`) is refused at the decode, naming it. The holder keeps ONE spelling of the default account,
/// never a `None` beside a `Some(Default)`.
pub mod label_or_null {
    use super::AccountLabel;
    use serde::Deserialize;

    /// `null` for [`AccountLabel::Default`], the text otherwise.
    ///
    /// # Errors
    /// Only what the underlying serializer raises.
    pub fn serialize<S: serde::Serializer>(label: &AccountLabel, s: S) -> Result<S::Ok, S::Error> {
        match label.text() {
            None => s.serialize_none(),
            Some(text) => s.serialize_some(text),
        }
    }

    /// `null` is [`AccountLabel::Default`]; a text reads through [`AccountLabel`]'s own `Deserialize`
    /// ([`AccountLabel::parse`], verbatim).
    ///
    /// # Errors
    /// A label [`AccountLabel::parse`] refuses, named in the message.
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<AccountLabel, D::Error> {
        Ok(Option::<AccountLabel>::deserialize(d)?.unwrap_or(AccountLabel::Default))
    }
}

/// **One account of one venue: THE account key** — what a routing key addresses, typed. An engine is
/// keyed by one (`vike_execution::Engine::route_key`), and every lane, event stamp, journal record and
/// wire row that names an account's engine carries one, written as its [`Self::word`].
///
/// `Copy` (a venue byte and an interned label: 16 bytes) and compared by those two, never by text, so
/// the fold matches a payload's account to its engine without reading a string.
///
/// Ordered by the venue's WORD, then the label: the order a `&'static str` venue sorted in, so a sorted
/// set of refs (a report, a table) reads as it did before the field was typed (`crate::Venue` itself has
/// no `Ord`: its declaration order is the order the bridges landed).
///
/// # Its word, its serde, its `Debug`
///
/// [`Self::word`] is the routing key as every file and wire spells it (`binance`, `bybit#DEMO`);
/// [`Self::from_word`] is its one exact reading, at each door where that text enters. Serde writes the
/// word as a string (`collect_str`, so JSON writes it without an allocation) and reads it through
/// `from_word`, so a document holding a key keeps its bytes. `Display` is the word; `Debug` is the word
/// QUOTED, as a `String` printed, so a `{:?}` of a struct that held a `String` key reads as it did.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct AccountRef {
    /// The venue. An account ROW's is a bridge venue ([`crate::Venue::has_bridge`]): the doors that read
    /// a row or a peer's account ([`AccountNamed`]) check it. An engine of a book with no bridge behind it
    /// (`sim`, `user`) is keyed by its venue's default account too.
    pub venue: crate::Venue,
    /// Which account.
    pub label: AccountLabel,
}

/// Why a routing key's word is not an account key ([`AccountRef::from_word`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountRefError {
    /// The text before `#` (or the whole word) is not a venue's word ([`crate::Venue::from_word`],
    /// exact). Carries the word that was offered.
    UnknownVenue(String),
    /// The text after `#` is not an account label ([`AccountLabel::parse`], which also refuses
    /// `DEFAULT`: the default account's key is the bare venue id). Carries the word and the refusal.
    Label(String, AccountKeyError),
}

impl std::fmt::Display for AccountRefError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccountRefError::UnknownVenue(word) => write!(
                f,
                "{word:?} is no account key: it names no venue this build knows (a key is `<venue>` or \
                 `<venue>#<LABEL>`)"
            ),
            AccountRefError::Label(word, why) => {
                write!(f, "{word:?} is no account key: {why}")
            }
        }
    }
}

impl std::error::Error for AccountRefError {}

impl PartialOrd for AccountRef {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for AccountRef {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.venue.word(), &self.label).cmp(&(other.venue.word(), &other.label))
    }
}

impl AccountRef {
    /// `venue`'s DEFAULT account, and the caller's CLAIM that `venue` has exactly ONE account in this
    /// process, so its default account is the account a payload that names only the venue is for.
    ///
    /// True for every mount this workspace builds (`crates/vike-venues/src/venue_wiring.rs`'s
    /// `VENUE_WIRING` has one row per venue, enforced by `the_wiring_table_is_roster_complete`). With a
    /// second account of one exchange mounted, a payload labelled `binance` can no longer say WHICH
    /// account it is for, so every call spelled this way is one site a second account has to revisit:
    /// a DERIVED roster, `vike_core`'s `CoreThread::engine_index_for_route_key`'s doc carries the one
    /// command that prints it. A caller that holds a real key passes that key instead.
    #[inline]
    #[must_use]
    pub const fn sole_account_of(venue: crate::Venue) -> Self {
        AccountRef { venue, label: AccountLabel::Default }
    }

    /// **The routing key's WORD** — what `vike_execution::Engine`'s `route_key` is written as in every
    /// journal, wire and SQLite row, and the `LIVE-<word>.lock` sentinel
    /// `vike_boot::live_lock::LiveLock::acquire` takes.
    ///
    /// ⚠ For [`AccountLabel::Default`] this is the BARE VENUE ID, which is exactly what
    /// `Engine::new` seeds the field with — so a single-account process's routing is bit-identical, by
    /// construction rather than by care. A labelled account suffixes with `#`, which keeps the word
    /// path-safe (a label is `[A-Z0-9]`).
    ///
    /// It deliberately does NOT carry the tier: an account runs at its row's one tier (decision
    /// 0156), so a tier in the routing key would be a distinction with no second value, and
    /// `LiveLock`'s sentinel would change name for every existing deployment.
    #[must_use]
    pub fn word(&self) -> String {
        route_key_text(self.venue.word(), self.label.text())
    }

    /// **The one exact reading of a routing key's word** ([`Self::word`]'s inverse), at a door where the
    /// text enters: `binance` is binance's default account, `bybit#DEMO` bybit's account `DEMO`.
    /// `from_word(&k.word()) == Ok(k)` for every key, and `from_word(w)?.word() == w` for every word it
    /// reads.
    ///
    /// # Errors
    /// [`AccountRefError::UnknownVenue`] when the text before the first `#` is no venue's exact word,
    /// [`AccountRefError::Label`] when the text after it is no label [`AccountLabel::parse`] reads
    /// (empty, lower case, `DEFAULT`, too long, a second `#`).
    pub fn from_word(word: &str) -> Result<Self, AccountRefError> {
        let (venue, label) = match word.split_once('#') {
            None => (word, None),
            Some((venue, label)) => (venue, Some(label)),
        };
        let venue = crate::Venue::from_word(venue)
            .ok_or_else(|| AccountRefError::UnknownVenue(word.to_string()))?;
        let label = match label {
            None => AccountLabel::Default,
            Some(label) => AccountLabel::parse(label)
                .map_err(|why| AccountRefError::Label(word.to_string(), why))?,
        };
        Ok(AccountRef { venue, label })
    }

    /// Is this the account a single-account box has?
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.label.is_default()
    }
}

impl std::fmt::Display for AccountRef {
    /// The word ([`Self::word`]), written without an allocation; padding is not applied.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.venue.word())?;
        match self.label.text() {
            None => Ok(()),
            Some(label) => write!(f, "#{label}"),
        }
    }
}

impl std::fmt::Debug for AccountRef {
    /// The word QUOTED, as the `String` key it replaced printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.word(), f)
    }
}

impl serde::Serialize for AccountRef {
    /// The word, as a string: the bytes the `String` / `Symbol` key wrote, in JSON and msgpack alike. On a lease that
    /// numbers names, its number there (`crate::lease_names`).
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::put(crate::lease_names::account_number(*self), s);
        }
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for AccountRef {
    /// [`AccountRef::from_word`], from a string or msgpack bytes; any other word is refused, naming it. On a lease that
    /// numbers names, the account its number was declared as.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::get(d, crate::lease_names::account_of);
        }
        struct Word;
        impl serde::de::Visitor<'_> for Word {
            type Value = AccountRef;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an account key: `<venue>` or `<venue>#<LABEL>`")
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<AccountRef, E> {
                AccountRef::from_word(word).map_err(E::custom)
            }

            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<AccountRef, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }
        }
        d.deserialize_str(Word)
    }
}

/// **THE spelling of an account's routing key, for a caller that holds a venue as TEXT** (a peer's
/// word it shows, a test's venue no build knows). [`AccountRef::word`] is the same rendering, reached
/// through a typed key, and a caller that holds a [`crate::Venue`] builds the key instead.
///
/// There is ONE spelling because a second one would be an engine mounted under a key nothing else
/// looks for: the mount fan-out stamps it, `vike_boot::live_lock` names a sentinel file after it, the
/// journal records it, and `vike_core`'s mount resolution matches on it.
#[must_use]
pub fn route_key_of(venue: &str, label: &AccountLabel) -> String {
    route_key_text(venue, label.text())
}

/// The ONE rendering of a routing key, from a label's TEXT: [`AccountRef::word`] and [`route_key_of`]
/// hand it a parsed label's, [`AccountNamed::word`] one received as it was.
fn route_key_text(venue: &str, label: Option<&str>) -> String {
    match label {
        None => venue.to_string(),
        Some(l) => format!("{venue}#{l}"),
    }
}

/// **One account as another process NAMED it**, for a reader that must show it whatever it is (owner
/// ruling 2026-11-12, variant 2B: a NOT RUNNING row, `vike_execution::ArmingNotRunningView`). An account of a venue
/// this build's roster has is an [`AccountRef`]; anything else is ONE explicit case, [`Self::Unknown`],
/// kept as received and never dropped. The routing key is computed ([`Self::word`]), never carried
/// beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountNamed {
    /// A [`VENUES`] id and a label this build reads.
    Known(AccountRef),
    /// ⚠ **An account this build cannot name, kept so the operator still SEES it**: a venue its roster
    /// does not have (version skew: a newer tradehub's `kalshi` on an older desktop; a test's planted
    /// `sim`), or a label its grammar does not read. The venue and the label exactly as received, the
    /// only text left of an account; nothing routes an order by it.
    Unknown {
        /// The venue's name as received.
        venue: String,
        /// The label as received; `None` for the venue's default account.
        label: Option<String>,
    },
}

impl AccountNamed {
    /// The account `label` of `venue`, as THIS process holds it (a parsed label): [`Self::Known`] for a
    /// roster venue, [`Self::Unknown`] for any other.
    #[must_use]
    pub fn of(venue: &str, label: AccountLabel) -> Self {
        match crate::Venue::from_word(venue).filter(|v| v.has_bridge()) {
            Some(venue) => Self::Known(AccountRef { venue, label }),
            None => {
                Self::Unknown { venue: venue.to_string(), label: label.text().map(str::to_string) }
            }
        }
    }

    /// The account a PEER named in text (its wire row; `None`: the default account), the label read by
    /// [`parse_wire_account`]: [`Self::Known`] when the venue is on the roster and the label parses, else
    /// [`Self::Unknown`] with both as received.
    #[must_use]
    pub fn from_wire(venue: &str, label: Option<&str>) -> Self {
        let id = crate::Venue::from_word(venue).filter(|v| v.has_bridge());
        match (id, label.map(parse_wire_account).transpose()) {
            (Some(id), Ok(parsed)) => {
                Self::Known(AccountRef { venue: id, label: parsed.unwrap_or_default() })
            }
            _ => Self::Unknown { venue: venue.to_string(), label: label.map(str::to_string) },
        }
    }

    /// The account a PEER named by its routing key's WORD alone (a stored or received key, no venue
    /// beside it): [`Self::Known`] when [`AccountRef::from_word`] reads it and its venue has a bridge,
    /// else [`Self::Unknown`] split at the first `#` exactly as received, so [`Self::word`] renders the
    /// word back byte for byte whatever it was (`kalshi#X`, `sim`, a label this build does not read).
    #[must_use]
    pub fn from_word(word: &str) -> Self {
        match AccountRef::from_word(word) {
            Ok(account) if account.venue.has_bridge() => Self::Known(account),
            _ => match word.split_once('#') {
                None => Self::Unknown { venue: word.to_string(), label: None },
                Some((venue, label)) => {
                    Self::Unknown { venue: venue.to_string(), label: Some(label.to_string()) }
                }
            },
        }
    }

    /// The venue: the roster id, or the name as received.
    #[must_use]
    pub fn venue(&self) -> &str {
        match self {
            Self::Known(account) => account.venue.word(),
            Self::Unknown { venue, .. } => venue,
        }
    }

    /// The label's text; `None` for the venue's default account.
    #[must_use]
    pub fn label_text(&self) -> Option<&str> {
        match self {
            Self::Known(account) => account.label.text(),
            Self::Unknown { label, .. } => label.as_deref(),
        }
    }

    /// The label as this build reads it: the known account's, a received one through
    /// [`parse_wire_account`] (`None` when it does not parse).
    #[must_use]
    pub fn label(&self) -> Option<AccountLabel> {
        match self {
            Self::Known(account) => Some(account.label),
            Self::Unknown { label: None, .. } => Some(AccountLabel::Default),
            Self::Unknown { label: Some(text), .. } => parse_wire_account(text).ok(),
        }
    }

    /// **The routing key's word**, by the one rule: [`AccountRef::word`] for a known account, the same
    /// rendering of the received text for an unknown one (`kalshi#main`).
    #[must_use]
    pub fn word(&self) -> String {
        match self {
            Self::Known(account) => account.word(),
            Self::Unknown { venue, label } => route_key_text(venue, label.as_deref()),
        }
    }
}

impl From<&str> for AccountNamed {
    /// [`AccountNamed::from_word`]: a routing key's word, never refused.
    fn from(word: &str) -> Self {
        AccountNamed::from_word(word)
    }
}

impl From<AccountRef> for AccountNamed {
    /// A key this build holds is [`AccountNamed::Known`].
    fn from(account: AccountRef) -> Self {
        AccountNamed::Known(account)
    }
}

impl serde::Serialize for AccountNamed {
    /// The routing key's word ([`Self::word`]), as a string: a wire row that SHOWS a peer's account keeps
    /// the bytes its `String` key wrote.
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.word())
    }
}

impl<'de> serde::Deserialize<'de> for AccountNamed {
    /// [`AccountNamed::from_word`]: never refuses a string, so a row from a newer peer (a venue this build
    /// does not know) is read and shown as [`Self::Unknown`], never a decode error of the whole frame. A
    /// door that ROUTES by the key reads an [`AccountRef`] instead, which refuses.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Word;
        impl serde::de::Visitor<'_> for Word {
            type Value = AccountNamed;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an account's routing key word")
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<AccountNamed, E> {
                Ok(AccountNamed::from_word(word))
            }

            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<AccountNamed, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }
        }
        d.deserialize_str(Word)
    }
}

/// **[`route_key_of`]'s INVERSE** — WHICH account of `venue` the routing key `route_key` names, or
/// `None` when that key does not belong to this venue at all.
///
/// `route_key_of(venue, &label_of_route_key(venue, k).unwrap()) == k` for every key this workspace
/// mints, which is the property `crates/vike-model/tests/account_keys.rs` pins.
///
/// # Why this exists rather than a `split_once('#')` at the call site
///
/// An engine carries `venue` and `route_key` and no label (`vike_execution::Engine`), so a
/// reader that wants to SAY which account it is — `vike_execution::VenueBlock::account`, and
/// the operator surfaces after it — has to run this inverse. Doing it inline would be a second
/// spelling of the `#` convention beside [`route_key_of`]'s, and the two would be free to disagree
/// about the empty label, a venue that itself contains a `#`, and a label that is not a legal one.
/// They cannot disagree here.
///
/// ⚠ **The suffix goes through [`AccountLabel::parse`]**, so a malformed one answers `None` rather
/// than minting an `AccountLabel::Named` no file could ever have produced — the same reason that
/// type's `Deserialize` is hand-written. A key equal to the bare venue is [`AccountLabel::Default`],
/// which is what `vike_execution::Engine::new` seeds every single-account engine with.
#[must_use]
pub fn label_of_route_key(venue: &str, route_key: &str) -> Option<AccountLabel> {
    if route_key == venue {
        return Some(AccountLabel::Default);
    }
    let suffix = route_key.strip_prefix(venue)?.strip_prefix('#')?;
    AccountLabel::parse(suffix).ok()
}
