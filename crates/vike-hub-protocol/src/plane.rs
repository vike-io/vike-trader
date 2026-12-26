//! Which hub answers which verb: the two daemons that speak the keyed data-plane handshake (the
//! datahub and the backtesthub), how a client tells them apart before authenticating, and the refusal
//! each answers a verb of the other with.
//!
//! Stated BELOW both clients because they cannot see each other (decision 0252's verdict 4), so a table
//! kept in one would be a second copy in the other, and the first divergence is a verb BOTH refuse.
//! Nothing here knows what a verb DOES; these are names, and a name is what crosses the wire first.
//!
//! # ⚠ A verb of the other plane does not DECODE, and the refusal must not read as if it failed to
//!
//! Each daemon's `Request` enum carries only its own verbs, so serde answers a verb of the other plane
//! with `unknown variant ..., expected one of ...`: true, and useless to an operator who dialled the
//! wrong port. So a daemon asks [`foreign_verb`] on the decode's `Err` arm, BEFORE it words the
//! undecodable refusal: the frame's outer tag is read off the body ([`frame_tag`]), and a tag on the
//! other plane's roster gets [`wrong_plane_message`], with the connection kept. A tag on neither roster
//! is what it always was: an unknown verb from a newer peer, answered `undecodable`. Each client's
//! `proto/verbs_tests.rs` holds its own enum's tags equal to its roster here, off serde's own
//! `expected one of` list, so a verb cannot join one and miss the other.
//!
//! A msgpack body names a DATA-plane verb by its CODE (`crate::wire_code`: the datahub's `Request` crosses a binary
//! body so), so the roster carries each data verb's code beside its name ([`DATA_PLANE_CODES`]) and the backtesthub
//! names a msgpack data verb as it names a JSON one. The datahub's `proto/verbs_tests.rs` holds every code against
//! the enum's own.
//!
//! # A RETIRED verb is named too
//!
//! A verb a daemon stopped serving is gone from its enum and its roster, and an older peer may still send it. Its tag
//! is kept in [`RETIRED_BACKTEST_VERBS`], and the backtesthub asks [`retired_verb`] on the same `Err` arm (the verb
//! bare, or inside the `Summarized`/`Fresh` wrappers an older Studio sent it in), answering [`retired_verb_message`]
//! with the connection kept.

use std::fmt;

use serde::Deserialize;
use serde::de::{self, IgnoredAny, MapAccess, Visitor};

/// Which daemon serves a verb, or which daemon a `Welcome` says answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plane {
    /// The DATA plane: the history and catalog reads, the store writes and the store removal. Served by
    /// `vike-backend datahub`.
    Data,
    /// The BACKTEST plane: the verbs that run an engine, or answer out of the compiled-in strategy
    /// roster. Served by `vike-backend backtesthub --addr`.
    Backtest,
}

impl Plane {
    /// The command that SERVES this plane, for the refusal a client gets when it dialled the other
    /// daemon: a command rather than a port, so an operator can start the missing daemon without
    /// looking anything up.
    pub fn served_by(self) -> &'static str {
        match self {
            Plane::Data => "vike-backend datahub",
            Plane::Backtest => "vike-backend backtesthub --addr",
        }
    }

    /// The settings key naming the address this plane's daemon is dialled at: the OTHER half of an
    /// actionable refusal, what to start and where the client is pointing.
    pub fn address_key(self) -> &'static str {
        match self {
            Plane::Data => "config.datahub_addr",
            Plane::Backtest => "config.backtest_addr",
        }
    }

    /// The wire tags of this plane's own verbs, frozen tokens all (a tag is what a deployed peer sends).
    /// `Hello`, `Auth`, `Ping` and `Status` are on neither: both daemons serve them.
    pub fn verbs(self) -> &'static [&'static str] {
        match self {
            Plane::Data => DATA_PLANE_VERBS,
            Plane::Backtest => BACKTEST_PLANE_VERBS,
        }
    }

    /// The verb of this plane whose wire code is `code` ([`DATA_PLANE_CODES`]); the backtest plane's verbs cross by
    /// name only.
    fn verb_of_code(self, code: u64) -> Option<&'static str> {
        let codes: &[u32] = match self {
            Plane::Data => DATA_PLANE_CODES,
            Plane::Backtest => &[],
        };
        let at = codes.iter().position(|c| u64::from(*c) == code)?;
        self.verbs().get(at).copied()
    }

    fn other(self) -> Plane {
        match self {
            Plane::Data => Plane::Backtest,
            Plane::Backtest => Plane::Data,
        }
    }
}

/// [`Plane::Data`]'s verb tags. The roster `vike_datahub_client::proto::Request` is held to.
const DATA_PLANE_VERBS: &[&str] = &[
    "LoadBars",
    "ScanQuotes",
    "ScanTrades",
    "ScanBookUpdates",
    "ScanDepth",
    "ScanCohort",
    "ScanPerpMetrics",
    "ScanTexts",
    "ScanChain",
    "ScanFinancialFacts",
    "ScanInstitutionalHoldings",
    "ScanTextScores",
    "ScanForecasts",
    "ScanEquity",
    "ScanExecFills",
    "ScanExecOrders",
    "PropertiesAsOf",
    "ListSeries",
    "Inventory",
    "ExecutionSeries",
    "SeriesFacts",
    "SeriesDays",
    "TradeOrdinal",
    "SeriesGaps",
    "Coverage",
    "Backfill",
    "ListBackfills",
    "CancelBackfill",
    "HistoryChannels",
    "GatewayStatus",
    "GatewayLinks",
    "CredentialsChanged",
    "ImportArchive",
    "FetchArchive",
    "SeedSeries",
    "VenueCatalog",
    "OptionsChain",
    "OptionsRefresh",
    "NewsFeed",
    "EconomicCalendar",
    "EquityCalendar",
    "DeleteSeries",
    "MarketDataSubscribe",
    "MarketDataUpdate",
    "StrategyOpen",
    "StrategyFundingHistory",
    "StrategyInputBars",
    "StrategySymbolFacts",
    "StrategyForecasts",
    "StrategyPerpMetrics",
    "CsvUpload",
    "CsvUploadChunk",
    "CsvUploadEnd",
    "SymbolSets",
    "SetSymbolSet",
    "DeleteSymbolSet",
    "InstrumentLists",
    "InstrumentListsOfVenues",
    "KeptRowsOfVenues",
    "RefreshInstrumentLists",
    "OperatorInstruments",
    "SplitWarnings",
    "LiveFamilyTokens",
    "ExecutionStreamOpen",
    "ExecutionStreams",
    "ExecutionAccountPositions",
    "ImportExecFills",
    "InventoryOf",
    "ScanProperties",
];

/// [`Plane::Data`]'s verbs' wire CODES (`crate::wire_code`), in [`DATA_PLANE_VERBS`]' order: what a msgpack body
/// names each verb by, the datahub's `Request`'s `coded_enum!` numbers. FOR GOOD, as the codes are.
const DATA_PLANE_CODES: &[u32] = &[
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
    27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50,
    51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 69, 70,
];

const _: () = assert!(
    DATA_PLANE_CODES.len() == DATA_PLANE_VERBS.len(),
    "every data-plane verb has its code, in the roster's order"
);

/// [`Plane::Backtest`]'s verb tags, the wire's spelling. The roster `vike_backtesthub_client::proto::Request` is
/// held to.
const BACKTEST_PLANE_VERBS: &[&str] = &[
    "RunBacktest",
    "RunParamscanProfile",
    "RunWalkforwardProfile",
    "RunStudy",
    "ListStrategies",
    "ListStrategyFiles",
    "ReadStrategyFile",
    "SaveStrategyFile",
    "BuildStrategyFile",
    "MigrateStrategyFile",
    "Summarized",
    "ReadTrades",
    "ReadCurve",
    "ListStudies",
    "ListRuns",
    "ReadRunArtifact",
    "ListSdks",
    "ReadSdkFile",
    "ReadParamscanRows",
    "Fresh",
    "CheckRhai",
    "StrategyCatalog",
    "SubmitJob",
    "JobStatus",
    "JobResult",
    "CancelJob",
    "TagRun",
    "ListPrunableRuns",
    "Quota",
    "PriceRun",
    "HomeFile",
];

/// The backtest verbs RETIRED from the wire, frozen tags an older Studio still sends (the research-cloud plan's row 5.4,
/// the owner's "yes" of 2026-12-09: one run request, the profile): the Studio's three runs and its scan's point read.
/// On no plane's roster; [`retired_verb`] names them.
pub const RETIRED_BACKTEST_VERBS: &[&str] =
    &["RunSlice", "RunParamscan", "RunWalkforward", "ReadPoint"];

/// The capability the backtesthub pushes UNCONDITIONALLY in its `Welcome`, so a client learns BEFORE
/// authenticating which daemon answered.
///
/// ⚠ A constant rather than a literal because something REFUSES on it: `HubConnection::connect_authed_on`
/// will not sign a key toward a server whose plane [`welcome_plane`] cannot confirm, so a sentinel
/// renamed on one side only would refuse EVERY keyed Studio Run. The VALUE is the frozen token it always
/// was; an older peer compares it literally.
pub const BACKTEST_PLANE_SENTINEL: &str = "backtest";

/// The DATA daemon's unconditional twin of [`BACKTEST_PLANE_SENTINEL`]. Its presence in a `Welcome` is
/// what [`welcome_plane`] reads as "this socket reaches the store": the plane that carries `Backfill` (a
/// store write spending venue budget) and `DeleteSeries` (the destructive verb) at `VerbScope::Write`.
pub const DATA_PLANE_SENTINEL: &str = "load_bars";

/// **Which plane a server's PRE-AUTH `Welcome` says it serves**, or `None` when the feature list does
/// not name exactly one.
///
/// `Some(Plane::Backtest)` needs [`BACKTEST_PLANE_SENTINEL`] AND the absence of [`DATA_PLANE_SENTINEL`];
/// `Some(Plane::Data)` the mirror image. BOTH present is a pre-split daemon (one process serving both
/// planes, from before ruling 7) and answers `None` deliberately: it serves `Backfill` and
/// `DeleteSeries` too, so a caller that must not open a Write session on the data plane cannot treat it
/// as a backtesthub. NEITHER present is an unknown peer: `None`.
///
/// It reads the `Welcome` because that is the one frame both daemons send before authentication.
pub fn welcome_plane(features: &[String]) -> Option<Plane> {
    let has = |f: &str| features.iter().any(|x| x == f);
    match (has(BACKTEST_PLANE_SENTINEL), has(DATA_PLANE_SENTINEL)) {
        (true, false) => Some(Plane::Backtest),
        (false, true) => Some(Plane::Data),
        (true, true) | (false, false) => None,
    }
}

/// The `Response::Error` text a daemon answers a verb from the OTHER plane with: one spelling, so the
/// two refusals mirror each other and neither drifts into being less useful.
///
/// A wrong-plane dial is a CONFIGURATION mistake, so it names each step of the fix: the verb, the
/// daemon that serves it, and the settings key the client dialled from. It deliberately prints NO
/// address: this side knows only where IT listens, and a tunnelled client's port may differ. It rides an
/// `Error` frame, never a dropped connection: the decode-vs-drop contract.
pub fn wrong_plane_message(verb: &str, serves: Plane, wanted: Plane) -> String {
    format!(
        "{verb} is a {wanted:?}-plane verb and this is the {serves:?} daemon — it is served by \
         `{}`. Point the client at that daemon ({}); this connection stays open and every \
         {serves:?}-plane verb still works on it.",
        wanted.served_by(),
        wanted.address_key(),
    )
}

/// The outer tag of an externally-tagged frame body (`"Ping"` or `{"RunBacktest":...}`), or `None` when
/// the body has no such shape or names its verb by a code (a msgpack data-plane verb: [`foreign_verb`] reads it).
/// The payload is skipped unread: this runs on a frame that already failed to decode, and a refusal must not
/// cost a tree the size of the frame.
pub fn frame_tag(body: &[u8]) -> Option<String> {
    match frame_tags(body)?.pop()? {
        Tag::Name(tag) => Some(tag),
        Tag::Code(_) => None,
    }
}

/// A frame's tag as its body spells it: a variant name, or a wire code (`crate::wire_code`).
enum Tag {
    Name(String),
    Code(u64),
}

/// The wrappers a request may ride in (`Request::Summarized`, `Request::Fresh`): [`frame_tags`] reads the tag
/// inside them.
const WRAPPERS: [&str; 2] = ["Summarized", "Fresh"];

/// A frame body's tags, innermost first: its outer tag, after the tag inside each of [`WRAPPERS`] it is. Every payload
/// but a wrapper's is skipped unread ([`frame_tag`]'s doc).
fn frame_tags(body: &[u8]) -> Option<Vec<Tag>> {
    struct Tags(Vec<Tag>);
    struct TagsVisitor;
    impl<'de> Visitor<'de> for TagsVisitor {
        type Value = Tags;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a variant name or code, or an object with one key")
        }

        fn visit_str<E: de::Error>(self, tag: &str) -> Result<Tags, E> {
            Ok(Tags(vec![Tag::Name(tag.to_string())]))
        }

        fn visit_u64<E: de::Error>(self, code: u64) -> Result<Tags, E> {
            Ok(Tags(vec![Tag::Code(code)]))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Tags, A::Error> {
            let tag =
                map.next_key::<TagKey>()?.ok_or_else(|| de::Error::invalid_length(0, &self))?.0;
            let mut tags = vec![];
            if matches!(&tag, Tag::Name(name) if WRAPPERS.contains(&name.as_str())) {
                tags = map.next_value::<Tags>()?.0;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
            tags.push(tag);
            Ok(Tags(tags))
        }
    }
    /// An object's one key: a name, or a code.
    struct TagKey(Tag);
    impl<'de> Deserialize<'de> for TagKey {
        fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_any(TagsVisitor).and_then(|mut tags| {
                tags.0.pop().map(TagKey).ok_or_else(|| de::Error::invalid_length(0, &TagsVisitor))
            })
        }
    }
    impl<'de> Deserialize<'de> for Tags {
        fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_any(TagsVisitor)
        }
    }
    // In whichever codec the body is written (`crate::frame::BodyCodec`): a msgpack verb names its tag the same way.
    crate::frame::decode_body::<Tags>(body).ok().map(|t| t.0)
}

/// The verb of the OTHER plane this body names, or `None`. Asked by a daemon on `here` when the body did
/// not decode into its own `Request` (the module doc).
pub fn foreign_verb(body: &[u8], here: Plane) -> Option<&'static str> {
    let other = here.other();
    match frame_tags(body)?.pop()? {
        Tag::Name(tag) => other.verbs().iter().copied().find(|verb| *verb == tag),
        Tag::Code(code) => other.verb_of_code(code),
    }
}

/// The [`RETIRED_BACKTEST_VERBS`] tag this body names, bare or inside a `Summarized`/`Fresh` wrapper, or `None`.
/// Asked by the backtesthub when the body did not decode into its own `Request` (the module doc).
pub fn retired_verb(body: &[u8]) -> Option<&'static str> {
    let tags = frame_tags(body)?;
    tags.iter().find_map(|tag| match tag {
        Tag::Name(name) => RETIRED_BACKTEST_VERBS.iter().copied().find(|verb| verb == name),
        Tag::Code(_) => None,
    })
}

/// The `Response::Error` text the backtesthub answers a [`retired_verb`] with: what replaced it and what to update,
/// riding an `Error` frame with the connection kept (the decode-vs-drop contract).
pub fn retired_verb_message(verb: &str) -> String {
    format!(
        "{verb} is retired: this backtest server runs a strategy FILE through a profile (RunBacktest, \
         RunParamscanProfile, RunWalkforwardProfile), and a Studio saves its editor buffer as a draft file \
         first. Update the desktop to this server's release; this connection stays open."
    )
}

#[cfg(test)]
#[path = "plane_tests.rs"]
mod plane_tests;
