//! One recorded venue SESSION of one socket, as a reader of the history gets it: the row
//! `vike_secrets::link_sessions` reads out of the settings database's `link_session` table, and the
//! row the datahub's `GatewayLinks` answer (`vike_datahub_client::gateway_links::GatewayLinksReply`)
//! carries to an operator. ONE type for both since 2026-11-11, where the wire held a field-for-field
//! copy with the same bytes.
//!
//! ⚠ **Every field here crosses an Observe-scope wire.** A field added to this row reaches every
//! reader of the history the day it is added, so only words and numbers may join it: never a URL and
//! never a key. The one free-text column, `how`, enters the store through
//! `vike_secrets::link_sessions::plain_words` alone. The compiler no longer stops a new store column
//! at the wire (the datahub destructured the store row whole into its copy until the two became
//! one); the test beside this module does, by the owner's ruling of 2026-11-11: it serialises a row
//! with every field set and pins the exact key set, so a new field fails there until somebody
//! decides it may be read under an Observe key.
//!
//! # The route and its plane are typed, their text is the row's bytes
//!
//! A session's ROUTE is an account's ([`LinkRoute::Account`], on the [`LinkPlane::Trade`] plane) or an
//! instrument's ([`LinkRoute::Instrument`], on the [`LinkPlane::Price`] plane): the plane is the route's
//! kind, so it is ONE fact, [`LinkRoute::plane`], never a second field that could disagree with it. Both
//! are read ONCE from the stored or received text ([`LinkPlane::from_word`], then [`LinkRoute::read`]) and
//! written back exactly as they were ([`LinkPlane::word`], [`LinkRoute::word`]): the row's serde goes
//! through a private twin with the old `String` fields, so the JSON and msgpack bytes are the ones the
//! `String` row wrote.

use serde::{Deserialize, Serialize};
use vike_marketdata::Symbol;

use crate::accounts::account_keys::AccountNamed;

vike_utility::word_enum! {
    /// **Which kind of venue socket a session is of**: an account's private stream ([`Self::Trade`]: the
    /// session its fills and venue-side cancels come back on, or its order session) or a price stream
    /// ([`Self::Price`], per symbol and lane). Its word is the `plane` column of `link_session` and the
    /// `plane` key of the `GatewayLinks` row, as written since the table exists.
    ///
    /// ⚠ **A stored or received plane word is read EXACTLY**, through [`LinkPlane::from_word`]: a word no
    /// plane has refuses the row, naming it (a store is never migrated, and only this table's writer writes
    /// the column). The case-insensitive [`LinkPlane::parse`] is never for a column or a wire field.
    ///
    /// Declared in the order of the words, so the derived `Ord` sorts rows as the text did.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
    pub enum LinkPlane {
        Price => "price",
        Trade => "trade",
    }
}

/// **What a session's socket is FOR**: an account's (its trade session, keyed by its routing key) or an
/// instrument's (a price stream, keyed by its symbol).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkRoute {
    /// An account's session, named by its routing key: the account as THIS build reads it, or kept
    /// exactly as stored or received ([`AccountNamed::from_word`]), so an older row or a newer peer's
    /// account is shown, never dropped.
    Account(AccountNamed),
    /// A price stream's instrument, its symbol as the venue's session names it.
    Instrument(Symbol),
}

impl LinkRoute {
    /// **The one reading of a stored or received route**, on its `plane`: on [`LinkPlane::Trade`] the
    /// account its routing key names, on [`LinkPlane::Price`] the instrument.
    #[must_use]
    pub fn read(plane: LinkPlane, route: &str) -> Self {
        match plane {
            LinkPlane::Trade => LinkRoute::Account(AccountNamed::from_word(route)),
            LinkPlane::Price => LinkRoute::Instrument(Symbol::new(route)),
        }
    }

    /// The plane this route's socket is on: an account's is a trade session, an instrument's a price
    /// stream. The plane is the route's kind, never a fact of its own.
    #[must_use]
    pub const fn plane(&self) -> LinkPlane {
        match self {
            LinkRoute::Account(_) => LinkPlane::Trade,
            LinkRoute::Instrument(_) => LinkPlane::Price,
        }
    }

    /// The route's text as the row stores it: the account's routing key ([`AccountNamed::word`]), or the
    /// symbol. [`Self::read`] of it on [`Self::plane`] is this route again.
    #[must_use]
    pub fn word(&self) -> String {
        match self {
            LinkRoute::Account(account) => account.word(),
            LinkRoute::Instrument(symbol) => symbol.as_str().to_string(),
        }
    }
}

/// One venue session of one socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "LinkSessionRowText", into = "LinkSessionRowText")]
pub struct LinkSessionRow {
    /// The venue's roster word.
    pub venue: String,
    /// What the socket is for: the account (`bybit#DEMO`) or, on the price plane, the symbol. Its plane
    /// (the row's `plane` key) is [`LinkRoute::plane`].
    pub route: LinkRoute,
    /// Which socket of that route: a pump's thread name, or a price stream's lane word. Text: a thread
    /// name is no closed set.
    pub lane: String,
    /// When it opened, epoch-ms.
    pub opened_ms: i64,
    /// When it closed, epoch-ms; `None` while it is open.
    pub closed_ms: Option<i64>,
    /// Seconds it lived; `None` while it is open.
    pub lived_s: Option<f64>,
    /// How it ended, in plain words.
    pub how: Option<String>,
    /// We ended it (a stop, a restart), so it is no drop.
    pub ours: bool,
    /// Seconds until the next session of this socket opened; `None` until one has.
    pub next_open_s: Option<f64>,
}

/// [`LinkSessionRow`]'s bytes: the row as text, field for field and attribute for attribute what the row
/// was before its route and plane were typed. Private: nothing holds one but the row's serde.
#[derive(Serialize, Deserialize)]
struct LinkSessionRowText {
    venue: String,
    route: String,
    plane: String,
    lane: String,
    opened_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lived_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    how: Option<String>,
    #[serde(default)]
    ours: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_open_s: Option<f64>,
}

impl TryFrom<LinkSessionRowText> for LinkSessionRow {
    type Error = String;

    /// The row's plane word read exactly ([`LinkPlane::from_word`]), then its route on that plane.
    fn try_from(row: LinkSessionRowText) -> Result<Self, String> {
        let plane = LinkPlane::from_word(&row.plane).ok_or_else(|| {
            format!(
                "a link session's plane {:?} is none of {}",
                row.plane,
                LinkPlane::WORDS.join(", ")
            )
        })?;
        Ok(LinkSessionRow {
            route: LinkRoute::read(plane, &row.route),
            venue: row.venue,
            lane: row.lane,
            opened_ms: row.opened_ms,
            closed_ms: row.closed_ms,
            lived_s: row.lived_s,
            how: row.how,
            ours: row.ours,
            next_open_s: row.next_open_s,
        })
    }
}

impl From<LinkSessionRow> for LinkSessionRowText {
    fn from(row: LinkSessionRow) -> Self {
        LinkSessionRowText {
            plane: row.route.plane().word().to_string(),
            route: row.route.word(),
            venue: row.venue,
            lane: row.lane,
            opened_ms: row.opened_ms,
            closed_ms: row.closed_ms,
            lived_s: row.lived_s,
            how: row.how,
            ours: row.ours,
            next_open_s: row.next_open_s,
        }
    }
}

#[cfg(test)]
#[path = "link_session_tests.rs"]
mod link_session_tests;
