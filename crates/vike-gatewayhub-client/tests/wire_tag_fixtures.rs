#![cfg(any(feature = "data", feature = "trade"))]
//! THE WIRE'S BYTES, PINNED BY COMMITTED FIXTURES OUTSIDE `crates/`.
//!
//! The serde tags ARE the wire: a variant renamed in `src/proto.rs` is a protocol break that compiles
//! clean and passes every round-trip test, because both ends of a round trip move together. The
//! fixtures are what does not move with the edit: the `v1_*.jsonl` files of `fixtures/gatewayhub_wire/`, one JSON
//! frame BODY per line (the framing is `write_frame`'s, exercised below), kept under `fixtures/` so a
//! rename pass over `crates/` cannot reach them. (They were authored at inception, line-delimited so
//! they can be read and reviewed as text, as `vike-datahub-client`'s `v1_*` goldens are; the one
//! length-prefixed pair in `fixtures/datahub_wire/` is `vike-backtesthub-client`'s, re-recorded once
//! at a ruling rather than captured from a deployed peer: `fixtures/README.md`. A deployed daemon's
//! captures join them as `v1_*` additions, never replacements. The `stream` class's frames are the
//! tube's: their goldens are `fixtures/stream_wire/`, read by
//! `crates/vike-market-stream/tests/stream_tag_fixtures.rs`.)
//!
//! Nothing in this file spells an expected VARIANT tag (`SITES` says only WHERE each enum sits inside a
//! frame, as the goldens already have it). Three checks, all against the fixtures:
//!
//! * **decode** — every golden frame decodes into this build's type;
//! * **re-encode** — this build still PRODUCES every key and value the golden carries (a SUBSET check,
//!   so an additive field is allowed and a renamed one never is);
//! * **coverage** — every variant of every wire enum declared in `src/proto.rs` (and the presence
//!   word in `crates/vike-model/src/accounts/credential_presence.rs`, and the enums of a lower crate a frame carries
//!   as they are, with no mirror) appears in a fixture AT ITS ENUM'S OWN POSITION in a frame (`SITES`),
//!   so a new variant cannot ship uncaptured, and one that reuses another enum's variant name is not
//!   covered by that enum's frames. The trade files carry places, not words, so the check reads them through this
//!   build's lease reader and back as words ([`worded`]): a place maps to its variant through the enum's own table. `vike_model::RefusalOrderDenial`, which rides an `Event` frame as its id word,
//!   has its own row: `every_order_denial_is_covered_by_the_fixtures`.
//!
//! The TRADE class adds two frame files of its own beside the request and response ones: `v1_trade_up.jsonl`
//! (what a client writes on an open lease: `TradeUp`) and `v1_trade_down.jsonl` (what the daemon writes back:
//! `TradeDown`), and the mirror DTOs of `src/proto/backend_dto.rs` are covered where they sit inside those
//! frames and the `Response`s (a `*` segment in a site walks every element of an array or every value of a
//! map).
//!
//! **The two trade files are each ONE lease, read in order** (`src/proto/order_keys.rs`'s module doc): each OPENS with
//! its `OrderSessions` declaration, which declares every session row, foreign id and name (a symbol, an account, a
//! label, an asset: `vike_model::lease_names`) its later lines name, and every order key in a later line is the
//! WRITER's numbers in that declaration (`[session, number, intent, role, generation]`), every name its number. The
//! writer's table is a FRESH one that numbered each row and foreign id in the order the file first names it, so the
//! declaration counts 1, 2, 3, … in order, and a fresh table that takes it in holds the same numbers.
//! The round trip ([`assert_lease_round_trip`]) reads the frames through one `LeaseKeysIn` over such a table and writes
//! each back through one `LeaseKeysOut` over it: a frame re-encodes to its golden (the subset check), and the
//! declarations that writer puts ahead of the frames, together, are the opening line byte for byte.
//!
//! plus the decode-vs-drop pair: an unknown variant from a newer peer is a decode ERROR (a bad
//! request, not a bad connection), and an unknown FIELD on a reply is ignored (no
//! `deny_unknown_fields` on a reply).

use std::io::{Cursor, ErrorKind};
use std::path::PathBuf;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vike_gatewayhub_client::proto::{
    LeaseKeysIn, LeaseKeysOut, OptionsFeedDown, Request, Response, TradeDown, TradeUp,
};
use vike_hub_protocol::frame::{read_frame_raw, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_hub_protocol::test_support::{Goldens, Site, contains};
use vike_model::orders::client_id::OrderKeyDeclarations;
use vike_order_sessions::OrderSessions;

/// A frame of the request goldens: the handshake's (`vike_hub_protocol::handshake`'s, since this protocol's copies
/// were deleted by decision 0288's amendment of 2026-11-21) or a verb. Untagged, so each golden line decodes as the
/// one type that spells it and passes the same subset check as every other line: here that covers the golden
/// `Hello`, `Auth`, `Welcome`, `AuthOk` and `AuthDenied` lines. Every variant of the two shared enums is pinned to
/// its exact bytes by `crates/vike-hub-protocol/src/handshake_tests.rs`'s
/// `every_handshake_frame_is_pinned_to_its_json_bytes`, and none is in `WIRE_ENUMS`.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Up {
    Handshake(HandshakeFrame),
    Verb(Request),
}

/// A frame of the response goldens: the handshake's reply or a verb's, as [`Up`].
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Down {
    Handshake(HandshakeReply),
    Verb(Response),
}

const REQUESTS: &str = "fixtures/gatewayhub_wire/v1_requests.jsonl";
const RESPONSES: &str = "fixtures/gatewayhub_wire/v1_responses.jsonl";
const FEED_DOWN: &str = "fixtures/gatewayhub_wire/v1_feed_down.jsonl";
const TRADE_UP: &str = "fixtures/gatewayhub_wire/v1_trade_up.jsonl";
const TRADE_DOWN: &str = "fixtures/gatewayhub_wire/v1_trade_down.jsonl";

/// The sources whose wire enums the coverage check reads, as repo-relative paths in `const`s so the
/// path-key gate sees them.
const PROTO_SOURCE: &str = "crates/vike-gatewayhub-client/src/proto.rs";
const CREDENTIAL_SOURCE: &str = "crates/vike-model/src/accounts/credential_presence.rs";
const TRADE_SOURCE: &str = "crates/vike-gatewayhub-client/src/proto/trade.rs";
const DTO_SOURCE: &str = "crates/vike-gatewayhub-client/src/proto/backend_dto.rs";
/// The lease-wire enums that live in `vike-model`, below every daemon (the grid source; the adapter
/// declaration's clock risk and the start's withhold).
const GRID_SOURCE: &str = "crates/vike-model/src/risk/grid.rs";
const DECLARATION_SOURCE: &str = "crates/vike-model/src/venues/declaration.rs";
/// The `vike-model` sources of the domain enums the wire carries AS THEY ARE (no mirror): their rows below
/// are what pins a variant added there, since no exhaustive conversion here would fail to compile.
const MODEL_CANCEL_SOURCE: &str = "crates/vike-model/src/orders/cancel.rs";
const MODEL_COMMISSIONS_SOURCE: &str = "crates/vike-model/src/money/commissions.rs";
/// The `vike-catalog` source of the picker's tab, which `CatalogSearch` carries as it is (no mirror).
const CATALOG_TAB_SOURCE: &str = "crates/vike-catalog/src/tab.rs";
/// The `vike-catalog` source of the population mode, which `CatalogDescribed` carries as it is.
const CATALOG_PROVIDER_SOURCE: &str = "crates/vike-catalog/src/provider.rs";
/// The `vike-data` source of a fetch's failure, which `FetchFailed` carries as it is.
const DATA_SOURCE_SOURCE: &str = "crates/vike-data/src/source.rs";

/// Every wire enum, by the file that declares it. A new wire enum joins this list or its variants are
/// pinned by nothing — the `every_wire_enum_in_the_source_is_listed` check below refuses that.
const WIRE_ENUMS: &[(&str, &[&str])] = &[
    (
        PROTO_SOURCE,
        &[
            "Request",
            "InviteOutcome",
            "FetchWhat",
            "OptionIndexKind",
            "OptionsCall",
            "OptionsReply",
            "OptionsFeedSpec",
            "Response",
            "FetchState",
            "FetchRows",
            "OptionsFeedDown",
        ],
    ),
    (CREDENTIAL_SOURCE, &["CredentialPresence"]),
    (
        TRADE_SOURCE,
        &[
            "DetachPhase",
            "ResolveState",
            "TradeBye",
            "TradeUp",
            "TradeDown",
            "SymbolPropertiesRefusalCode",
        ],
    ),
    (
        DTO_SOURCE,
        &[
            "NetReadingWire",
            "ServerTimeGapWire",
            "PreflightStep",
            "CredentialGapWire",
            "PreflightLegWire",
            "AdapterReply",
            "ReconcileKind",
            "ReconcilePayload",
        ],
    ),
    (GRID_SOURCE, &["GridSource"]),
    (DECLARATION_SOURCE, &["ClockRisk", "Withhold"]),
    (MODEL_CANCEL_SOURCE, &["OrderCancelIntent"]),
    (MODEL_COMMISSIONS_SOURCE, &["CommissionSchedule"]),
    (CATALOG_TAB_SOURCE, &["PickerTab"]),
    (CATALOG_PROVIDER_SOURCE, &["CatalogMode"]),
    (DATA_SOURCE_SOURCE, &["SourceError"]),
];

/// The goldens, read under the repository root this binary was built in (the shared checks live in
/// `crates/vike-hub-protocol/src/test_support.rs`, compiled once for every protocol tag suite).
fn goldens() -> Goldens {
    Goldens::at(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// **The goldens as the coverage checks read them**: the two trade files are CODED (a frame's tag and every enum of
/// ours is its variant's place, `vike_model::lease_codes`; a name is its declared number), so each is read as one
/// lease reads it, which maps every place back to its variant through the enum's own table and every number back to
/// its name, and written back with no lease, where a variant is its word again (`Goldens::with_view`).
fn worded() -> Goldens {
    goldens()
        .with_view(TRADE_UP, worded_lease::<TradeUp>(TRADE_UP))
        .with_view(TRADE_DOWN, worded_lease::<TradeDown>(TRADE_DOWN))
}

/// The frames of the trade golden `rel`, read in order by one lease reader and written back as words (keys as their
/// text under the reader's table).
fn worded_lease<T: Leased>(rel: &str) -> Vec<String> {
    let sessions = Arc::new(OrderSessions::new());
    let keys = LeaseKeysIn::default();
    let mut lines = Vec::new();
    for golden in goldens().lines(rel) {
        let frame: T = keys
            .read_frame(&sessions, || serde_json::from_str(&golden))
            .unwrap_or_else(|e| panic!("{rel}'s line does not decode ({e}): {golden}"));
        let words = vike_model::orders::client_id::with_order_table(&sessions, || {
            serde_json::to_string(&frame)
        })
        .expect("a decoded frame writes back as words");
        lines.push(words);
        if let Ok(declared) = frame.declared() {
            keys.take(declared, &sessions).expect("a golden declaration is in bounds");
        }
    }
    lines
}

#[test]
fn the_golden_requests_decode_and_re_encode() {
    goldens().assert_round_trip::<Up>(REQUESTS, 52, PROTO_SOURCE);
}

#[test]
fn the_golden_responses_decode_and_re_encode() {
    goldens().assert_round_trip::<Down>(RESPONSES, 56, PROTO_SOURCE);
}

#[test]
fn the_golden_feed_frames_decode_and_re_encode() {
    goldens().assert_round_trip::<OptionsFeedDown>(FEED_DOWN, 4, PROTO_SOURCE);
}

#[test]
fn the_golden_trade_up_frames_decode_and_re_encode() {
    assert_lease_round_trip::<TradeUp>(TRADE_UP, 40);
}

#[test]
fn the_golden_trade_down_frames_decode_and_re_encode() {
    assert_lease_round_trip::<TradeDown>(TRADE_DOWN, 120);
}

/// A lease frame either way: its declaration's spelling.
trait Leased: Serialize + DeserializeOwned {
    fn declaring(due: OrderKeyDeclarations) -> Self;
    fn declared(self) -> Result<OrderKeyDeclarations, Self>;
}

impl Leased for TradeUp {
    fn declaring(due: OrderKeyDeclarations) -> TradeUp {
        TradeUp::OrderSessions(due)
    }

    fn declared(self) -> Result<OrderKeyDeclarations, TradeUp> {
        match self {
            TradeUp::OrderSessions(due) => Ok(due),
            frame => Err(frame),
        }
    }
}

impl Leased for TradeDown {
    fn declaring(due: OrderKeyDeclarations) -> TradeDown {
        TradeDown::OrderSessions(due)
    }

    fn declared(self) -> Result<OrderKeyDeclarations, TradeDown> {
        match self {
            TradeDown::OrderSessions(due) => Ok(due),
            frame => Err(frame),
        }
    }
}

/// **A trade golden, read as ONE lease's reader reads it and written back by one lease's writer** (the module doc):
/// `Goldens::assert_round_trip`'s checks (the count, every frame decodes, re-encodes THROUGH THE FRAME CODEC and the
/// golden survives it) with the order keys translated by one `LeaseKeysIn` over a fresh table that took the opening
/// declaration in, and written back by one `LeaseKeysOut` over that table, whose declarations, together, must be the
/// opening line byte for byte. A key a line names and the opening line does not declare fails the decode.
fn assert_lease_round_trip<T: Leased>(rel: &str, expect_frames: usize) {
    let lines = goldens().lines(rel);
    assert_eq!(
        lines.len(),
        expect_frames,
        "{rel} should hold {expect_frames} frames, not {} — a frame was added or dropped without \
         updating this assertion, and a shrunken fixture guards less than it claims",
        lines.len()
    );
    let (opening, frames) = lines.split_first().expect("a trade golden holds frames");
    let sessions = Arc::new(OrderSessions::new());
    let (keys_in, keys_out) = (LeaseKeysIn::default(), LeaseKeysOut::default());
    take_opening::<T>(rel, opening, &sessions, &keys_in);
    let mut redeclared = OrderKeyDeclarations::default();
    for golden in frames {
        let expected: Value = serde_json::from_str(golden)
            .unwrap_or_else(|e| panic!("{rel} holds a line that is not JSON ({e}): {golden}"));
        let decoded: T =
            keys_in.read_frame(&sessions, || serde_json::from_str(golden)).unwrap_or_else(|e| {
                panic!(
                    "A GOLDEN FRAME NO LONGER DECODES — a wire tag or field in {TRADE_SOURCE} changed, \
                     or the line names a key its opening line does not declare.\nfixture: {rel}\n  \
                     frame: {golden}\n  serde: {e}\nRestore the source; do not touch the fixture."
                )
            });
        let Err(decoded) = decoded.declared() else {
            panic!("{rel} declares once, on its opening line: {golden}")
        };
        let mut wire = Vec::new();
        keys_out
            .write_frame(
                &mut wire,
                &sessions,
                |w| write_frame(w, &decoded),
                |_, due| {
                    redeclared.rows.extend(due.rows);
                    redeclared.foreign.extend(due.foreign);
                    redeclared.names.extend(due.names);
                    Ok(())
                },
            )
            .expect("the wire types encode");
        let body = read_frame_raw(&mut Cursor::new(wire)).expect("a frame written reads back");
        let reencoded: Value = serde_json::from_slice(&body).expect("the body is JSON");
        contains(&reencoded, &expected, "", "golden frame").unwrap_or_else(|why| {
            panic!(
                "THIS BUILD NO LONGER PRODUCES A GOLDEN FRAME'S BYTES.\nfixture: {rel}\n  frame: \
                 {golden}\n  {why}\nA wire tag or field in {TRADE_SOURCE} was renamed. Restore it."
            )
        });
    }
    // a declaration is a lease frame too (its tag is its place): written by a writer of its own, which declares nothing
    let mut wire = Vec::new();
    LeaseKeysOut::default()
        .write_frame(
            &mut wire,
            &sessions,
            |w| write_frame(w, &T::declaring(redeclared)),
            |_, _| Ok(()),
        )
        .expect("a declaration encodes");
    let body = read_frame_raw(&mut Cursor::new(wire)).expect("a frame written reads back");
    assert_eq!(
        String::from_utf8(body).expect("the body is JSON"),
        *opening,
        "the declarations a lease's writer puts ahead of {rel}'s frames, together, are its opening line"
    );
}

/// The opening line of the trade golden `rel`, read by `keys_in` as a lease's first frame and taken in: its
/// `OrderSessions` declaration, coded as every lease frame is.
fn take_opening<T: Leased>(
    rel: &str,
    opening: &str,
    sessions: &Arc<OrderSessions>,
    keys_in: &LeaseKeysIn,
) {
    let opening_frame: T = keys_in
        .read_frame(sessions, || serde_json::from_str(opening))
        .unwrap_or_else(|e| panic!("{rel}'s opening line does not decode ({e}): {opening}"));
    let Ok(declared) = opening_frame.declared() else {
        panic!("{rel} opens with its OrderSessions declaration, not: {opening}")
    };
    keys_in.take(declared, sessions).expect("the opening declaration is in bounds");
}

/// **Every wire enum's golden sites.** A variant is covered only by a frame that carries it AT ITS
/// ENUM'S OWN POSITION: `StreamDown::Quote` is the top-level tag of a stream-down frame, and the
/// `"Quote"` a `Gap` frame carries under `verb` is `StreamGapVerb::Quote`, a different variant of a
/// different enum that must not stand in for it. (A text search for the quoted name, over all the
/// fixtures at once, did exactly that: `StreamDown::{Seed, BarClose, Quote, Trade, Book, BookDelta}`
/// were "covered" by `StreamGapVerb`, and `StreamDown::{Heartbeat, Bye}` by `OptionsFeedDown`.)
///
/// A new wire enum joins `WIRE_ENUMS` AND this table, or `every_wire_enum_has_a_golden_site` refuses it.
const SITES: &[(&str, &[Site])] = &[
    ("Request", &[Site { file: REQUESTS, path: &[] }]),
    (
        "FetchWhat",
        &[
            Site { file: REQUESTS, path: &["Fetch", "what"] },
            Site { file: REQUESTS, path: &["FetchCredentialed", "what"] },
        ],
    ),
    (
        "OptionIndexKind",
        &[Site { file: REQUESTS, path: &["Fetch", "what", "OptionIndex", "kind"] }],
    ),
    ("OptionsCall", &[Site { file: REQUESTS, path: &["OptionsRest", "call"] }]),
    ("OptionsReply", &[Site { file: RESPONSES, path: &["OptionsReplied"] }]),
    ("OptionsFeedSpec", &[Site { file: REQUESTS, path: &["OptionsFeedOpen", "feed"] }]),
    ("PickerTab", &[Site { file: REQUESTS, path: &["Fetch", "what", "CatalogSearch", "tab"] }]),
    ("CatalogMode", &[Site { file: RESPONSES, path: &["CatalogDescribed", "mode"] }]),
    ("Response", &[Site { file: RESPONSES, path: &[] }]),
    ("InviteOutcome", &[Site { file: RESPONSES, path: &["Registration", "outcome"] }]),
    ("FetchState", &[Site { file: RESPONSES, path: &["FetchProgress", "state"] }]),
    ("SourceError", &[Site { file: RESPONSES, path: &["FetchFailed", "failure"] }]),
    ("FetchRows", &[Site { file: RESPONSES, path: &["FetchPage", "rows"] }]),
    ("OptionsFeedDown", &[Site { file: FEED_DOWN, path: &[] }]),
    ("CredentialPresence", &[Site { file: RESPONSES, path: &["PresenceIs", "presence"] }]),
    // ---- the trade class: the lease frames
    ("TradeUp", &[Site { file: TRADE_UP, path: &[] }]),
    ("TradeDown", &[Site { file: TRADE_DOWN, path: &[] }]),
    (
        "OrderCancelIntent",
        &[
            Site { file: TRADE_UP, path: &["Cancel", "intent"] },
            Site { file: TRADE_UP, path: &["CancelBatch", "intent"] },
        ],
    ),
    ("DetachPhase", &[Site { file: TRADE_UP, path: &["Detach", "phase"] }]),
    (
        "ResolveState",
        &[Site { file: TRADE_DOWN, path: &["OrdersResolved", "results", "*", "state"] }],
    ),
    ("TradeBye", &[Site { file: TRADE_DOWN, path: &["Bye"] }]),
    (
        "SymbolPropertiesRefusalCode",
        &[Site { file: TRADE_DOWN, path: &["SymbolPropertiesReply", "properties", "Err", "code"] }],
    ),
    // ---- the trade class: the mirror DTOs, where they sit
    (
        "GridSource",
        &[Site { file: RESPONSES, path: &["ArmingTable", "properties", "*", "grid_source"] }],
    ),
    ("PreflightLegWire", &[Site { file: RESPONSES, path: &["PreflightLegs", "legs", "*"] }]),
    (
        "ServerTimeGapWire",
        &[Site { file: RESPONSES, path: &["PreflightLegs", "legs", "*", "Clock", "leg"] }],
    ),
    (
        "CredentialGapWire",
        &[Site { file: RESPONSES, path: &["PreflightLegs", "legs", "*", "Credential", "leg"] }],
    ),
    (
        "NetReadingWire",
        &[Site { file: RESPONSES, path: &["PreflightLegs", "legs", "*", "Network", "reading"] }],
    ),
    ("PreflightStep", &[Site { file: REQUESTS, path: &["PreflightQuery", "step"] }]),
    (
        "ClockRisk",
        &[Site { file: RESPONSES, path: &["PreflightLegs", "plan", "clock_risks", "*", "class"] }],
    ),
    ("Withhold", &[Site { file: TRADE_UP, path: &["AdapterStart", "withhold"] }]),
    ("AdapterReply", &[Site { file: TRADE_DOWN, path: &["AdapterReply", "reply"] }]),
    ("ReconcileKind", &[Site { file: TRADE_UP, path: &["Reconcile", "kind"] }]),
    ("ReconcilePayload", &[Site { file: TRADE_DOWN, path: &["ReconcileReply", "payload"] }]),
    (
        "CommissionSchedule",
        &[Site { file: TRADE_DOWN, path: &["ReconcileReply", "payload", "CommissionRates"] }],
    ),
];

/// Every variant of every wire enum appears in a golden frame **at that enum's own position**. The
/// check is keyed on `(enum, variant)`: a same-named variant of another enum, or the same word in
/// another position, covers nothing.
#[test]
fn every_wire_variant_is_covered_by_the_fixtures() {
    worded().assert_every_variant_is_covered(WIRE_ENUMS, SITES, "fixtures/gatewayhub_wire/");
}

/// **`vike_model::RefusalOrderDenial` rides the trade wire as its ID WORD** (`OrderDenied::denial`,
/// `OrderModifyRejected::denial`, decision 0305), never as a variant tag, and it is declared through
/// `vike_errors::error_enum!`, whose `pub enum RefusalOrderDenial with ids RefusalOrderDenialId {` header the `WIRE_ENUMS`
/// scanner (`variants_of`, which reads a `pub enum NAME {` block's variant names) cannot read. So its
/// `WIRE_ENUMS` row is this check, over the same goldens and the same site rule: every denial this build
/// declares (`RefusalOrderDenialId::ALL`) is carried at its own position in a trade-down `Event` frame, and no golden
/// carries one it does not declare. A new denial ships with its captured frame.
#[test]
fn every_order_denial_is_covered_by_the_fixtures() {
    // read as words (`worded`): on the lease a denial is its place, an event its kind's number and its payload
    let site = Site { file: TRADE_DOWN, path: &["Event", "event", "denial"] };
    let golden = worded().tags_at(&site);
    let declared: Vec<&str> =
        vike_model::RefusalOrderDenialId::ALL.iter().map(|id| id.word()).collect();
    let missing: Vec<&&str> = declared.iter().filter(|w| !golden.contains(**w)).collect();
    assert!(
        missing.is_empty(),
        "denial(s) no golden frame carries at Event/event/denial: {missing:?}"
    );
    let stray: Vec<&String> = golden.iter().filter(|w| !declared.contains(&w.as_str())).collect();
    assert!(stray.is_empty(), "a golden denial this build does not declare: {stray:?}");
}

/// `SITES` and `WIRE_ENUMS` name the same enums, so a coverage row cannot be forgotten or left behind.
#[test]
fn every_wire_enum_has_a_golden_site() {
    worded().assert_every_enum_has_a_golden_site(WIRE_ENUMS, SITES);
}

/// The list above is complete: every `pub enum` in `proto.rs`, the two trade wire files and the two
/// `vike-model` files the lease wire carries enums of that derives `Serialize` is named in it (or is one
/// of the few that serialize as a DTO inside another and are covered through it).
#[test]
fn every_wire_enum_in_the_source_is_listed() {
    let mut unlisted = Vec::new();
    for file in [PROTO_SOURCE, TRADE_SOURCE, DTO_SOURCE, GRID_SOURCE, DECLARATION_SOURCE] {
        let src = goldens().read_text(file);
        let listed = WIRE_ENUMS
            .iter()
            .find(|(f, _)| *f == file)
            .map(|(_, names)| *names)
            .unwrap_or_else(|| panic!("{file} has no WIRE_ENUMS row"));
        let all: Vec<&str> = src.lines().collect();
        for (i, line) in all.iter().enumerate() {
            let Some(rest) = line.strip_prefix("pub enum ") else { continue };
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            let derives_serialize = all[..i]
                .iter()
                .rev()
                .take_while(|l| l.starts_with("#[") || l.starts_with("///") || l.is_empty())
                .any(|l| l.starts_with("#[derive(") && l.contains("Serialize"));
            if derives_serialize && !listed.contains(&name.as_str()) {
                unlisted.push(name);
            }
        }
    }
    assert!(
        unlisted.is_empty(),
        "wire enum(s) not in WIRE_ENUMS, so their variants are pinned by nothing: {unlisted:?}"
    );
}

/// ATTRIBUTE lines only: a `#[serde(rename = "…")]` argument is a wire spelling, so every one the source
/// declares must appear in a golden. (There are none today; the day one is added, it arrives with a
/// captured frame.)
#[test]
fn every_serde_rename_pin_is_covered_by_the_fixtures() {
    let goldens = goldens();
    let src = [PROTO_SOURCE, TRADE_SOURCE, DTO_SOURCE, GRID_SOURCE, DECLARATION_SOURCE]
        .map(|f| goldens.read_text(f))
        .join("\n");
    let mut frozen = String::new();
    for rel in [REQUESTS, RESPONSES, FEED_DOWN, TRADE_UP, TRADE_DOWN] {
        frozen.push_str(&goldens.read_text(rel));
    }
    const OPEN: &str = "rename = \"";
    let mut missing = Vec::new();
    for line in src.lines() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("#[serde(") {
            continue;
        }
        let mut rest = trimmed;
        while let Some(i) = rest.find(OPEN) {
            rest = &rest[i + OPEN.len()..];
            let Some(end) = rest.find('"') else { break };
            let pin = &rest[..end];
            if !frozen.contains(&format!("\"{pin}\"")) {
                missing.push(pin.to_string());
            }
            rest = &rest[end..];
        }
    }
    assert!(missing.is_empty(), "rename pin(s) no golden frame carries: {missing:?}");
}

#[test]
fn an_unknown_variant_is_a_decode_error_and_an_unknown_reply_field_is_ignored() {
    // A verb from a newer client: the server reads raw, fails to decode, answers Error and KEEPS the
    // connection (decode-vs-drop) — so decoding must fail cleanly, not panic.
    assert!(serde_json::from_str::<Request>(r#"{"FromTheFuture":{"x":1}}"#).is_err());
    // A reply may grow a field: an old client must still read it (no `deny_unknown_fields`).
    let grown = r#"{"FetchDone":{"rid":1,"pages":0,"rows":0,"checksum":"abc"}}"#;
    assert!(serde_json::from_str::<Response>(grown).is_ok());
}

/// The frame codec is `vike_hub_protocol::frame`'s: a golden written and read back is the same bytes.
#[test]
fn a_frame_is_a_big_endian_length_then_the_body() {
    let mut wire = Vec::new();
    write_frame(&mut wire, &Request::Ping).unwrap();
    assert_eq!(&wire[..4], &(u32::try_from(wire.len() - 4).unwrap()).to_be_bytes());
    assert_eq!(&wire[4..], br#""Ping""#);
    let mut cursor = Cursor::new(wire);
    assert_eq!(read_frame_raw(&mut cursor).unwrap(), br#""Ping""#);
    let eof = read_frame_raw(&mut cursor).unwrap_err();
    assert_eq!(eof.kind(), ErrorKind::UnexpectedEof, "a clean end of stream is UnexpectedEof");
}

/// What the gatewayhub's frames write as TEXT today, each with its reason (`vike_hub_protocol::test_support::wire_text`): a value
/// that a number would carry goes on this wire only with the owner's yes. The handshake's frames are JSON by decision
/// and are not read; a lease's opening declaration is its names, said once.
///
/// A request's, a reply's and every nested enum's tag is its code in a msgpack body (`vike_hub_protocol::coded_enum!`,
/// protocol 7), so a variant's fields are named by the variant alone: `CatalogSearch.query`, where protocol 6's row
/// read `FetchWhat::CatalogSearch.query`. Protocol 8 coded the last of our own words (a budget row's pool and host, a
/// registration's role, an option chain's source, its underlying's kind and its days) and dropped the adapter's
/// `process_exclusive`, which nothing read: no row is `DEBT`. A row carried through a private twin of this wire is
/// named by the twin (`BudgetRow`, `ChainRow`, `ExpiryRow`).
const GATEWAYHUB_TEXT: &[(&str, &str)] = {
    use vike_hub_protocol::test_support::wire_text::{BUILD, ONCE, PERSON, SETTINGS, USER, VENUE};
    &[
        // a lease frame is `[place, payload]` (no struct around it): `TradeBye::Protocol`'s words for a person
        ("(root): text", PERSON),
        ("ActorWire.device: text", USER),
        ("ActorWire.key_id: text", USER),
        ("ActorWire.peer: text", USER),
        ("ActorWire.person: text", USER),
        ("ActorWire.scope: text", USER),
        ("AdoptRestored.venue_ids: text", VENUE),
        // a known block is its place in `ArmingBlock::ALL`; a word this build does not know (a golden's) crosses as
        // received
        ("ArmingRowWire.block_word: text", PERSON),
        // the venue's own account id (an address, a broker code): an open set, as `ReconcileReply.payload`
        ("ArmingRowWire.book: text", VENUE),
        ("ArmingRowWire.label: text", USER),
        // a known pool (`vike_venues::BudgetPool`) and host (`vike_venues::venue_rate_limits::SINGLE_HOST`, a market)
        // are codes; a word this build does not know (the frozen golden's `live` and `fapi`) crosses as received
        ("BudgetRow.class: text", PERSON),
        ("BudgetRow.host: text", PERSON),
        ("CatalogSearch.query: text", USER),
        ("Chain.underlying: text", VENUE),
        // `OptionsReply::Chain`'s twin
        ("ChainRow.underlying: text", VENUE),
        // `PreflightLegWire::Clock`
        ("Clock.at_stake: text", PERSON),
        ("Clock.reason: text", PERSON),
        ("ClockRiskInfoWire.remedy: text", PERSON),
        ("CredentialWrite.key: text", USER),
        ("CredentialWrite.value: text", USER),
        ("CredentialWritten.store: text", USER),
        ("CredentialsReloaded.reconnected: text", PERSON),
        ("DaemonStatus.build: text", BUILD),
        ("DataOpen.venue: text", ONCE),
        // `NetReadingWire::Dead`
        ("Dead.0: text", PERSON),
        // `Response::Error`
        ("Error.0: text", PERSON),
        ("Expiries.underlying: text", VENUE),
        // an expiry's display label (`30 Oct`), as the bridge writes it
        ("ExpiryRow.label: text", VENUE),
        // the venue's ids a family resolves to (polymarket's outcome tokens)
        ("FamilyResolved.symbols: text", VENUE),
        // `SourceError`'s sentence, beside its variant's place
        ("FetchFailed.failure: text", PERSON),
        ("FillEvent.trade_id: text", VENUE),
        ("FillReport.trade_id: text", VENUE),
        ("FillReport.venue_order_id: text", VENUE),
        // a fetch's symbol (`FetchWhat::Funding`, `Klines`, `Ticks`): an instrument's name, an open set named once a
        // request, as the datahub's pin marks the same values
        ("Funding.symbol: text", VENUE),
        ("HubRefusal.text: text", PERSON),
        // `PreflightLegWire::Identity`: the venue's own account id, as `ArmingRowWire.book`
        ("Identity.book: text", VENUE),
        ("Identity.label: text", USER),
        ("IdentityRecorded.note: text", PERSON),
        ("Klines.symbol: text", VENUE),
        ("LeaseHeld.holder_key_id: text", ONCE),
        ("MarkPrice.indexes: text", VENUE),
        ("MarketRulesOfToken.token: text", VENUE),
        // a known block is its place in `ArmingBlock::ALL`; a word this build does not know crosses as received
        ("NotRunning.block_word: text", PERSON),
        ("NotRunning.refusal_text: text", PERSON),
        ("OptionTicker.symbol: text", VENUE),
        ("OptionTradeRow.instrument: text", VENUE),
        ("OptionTradeRow.trade_id: text", VENUE),
        ("OptionTradeRow.underlying: text", VENUE),
        // `FetchWhat::OptionTrades`: the venue's currency word, as the datahub's pin marks a contract's currency
        ("OptionTrades.currency: text", VENUE),
        ("OptionsUnderlying.index: text", VENUE),
        ("OptionsUnderlying.name: text", VENUE),
        ("OrderAccepted.venue_order_id: text", VENUE),
        ("OrderStatusReport.venue_order_id: text", VENUE),
        ("ReconcileFailed.error: text", PERSON),
        ("ReconcileNotReady.reason: text", PERSON),
        ("ReconcileNow.reason: text", PERSON),
        // `ReconcilePayload::AccountIdentity`: the venue's own account id
        ("ReconcileReply.payload: text", VENUE),
        // `Err`'s sentence
        ("ReconnectReply.answer: text", PERSON),
        ("RegisterInvite.device: text", USER),
        ("RegisterInvite.invite: text", USER),
        ("RegisterInvite.key_id: text", USER),
        ("RegisterInvite.ssh_key: text", USER),
        // `InviteOutcome::Registered`: the role is its place in `ROLES`
        ("Registered.person: text", USER),
        // `CredentialGapWire::Rejected`
        ("Rejected.0: text", PERSON),
        // the recorder's family setting, as the datahub's pin marks `LiveFamilyToken.family`
        ("ResolveFamily.family: text", SETTINGS),
        // the venue's own slug stem of its recurring markets, as `MarketRulesOfToken.token`
        ("SeriesMarketRules.series: text", VENUE),
        ("SymbolPropertiesRefusal.reason: text", PERSON),
        ("Takeover.by_key_id: text", ONCE),
        ("TextRow.actual: text", USER),
        ("TextRow.amends: text", USER),
        ("TextRow.body: text", USER),
        ("TextRow.currency: text", USER),
        ("TextRow.forecast: text", USER),
        ("TextRow.impact: text", USER),
        ("TextRow.kind: text", USER),
        ("TextRow.market: text", USER),
        ("TextRow.period: text", USER),
        ("TextRow.previous: text", USER),
        ("TextRow.source: text", USER),
        ("TextRow.source_id: text", USER),
        ("TextRow.subject: text", USER),
        ("TextRow.summary: text", USER),
        ("TextRow.tags: text", USER),
        ("TextRow.title: text", USER),
        ("TextRow.url: text", USER),
        // an instrument's name, as the datahub's pin marks it; a row the host lends a strategy file (SDK boundary)
        ("TickQuote.symbol: text", VENUE),
        // `OptionsFeedSpec::Ticker`
        ("Ticker.instruments: text", VENUE),
        ("Ticks.symbol: text", VENUE),
        ("TradeOpen.account: text", ONCE),
        ("TradeOpen.client_id: text", ONCE),
        ("TradeOpen.tier: AccountTier variant", ONCE),
        ("TradeOpen.venue: text", ONCE),
        ("TradeOpened.project_token: text", ONCE),
        // a known block is its place in `ArmingBlock::ALL`; a word this build does not know (the golden's) crosses as
        // received
        ("TradeRefused.block_word: text", PERSON),
        ("TradeRefused.text: text", PERSON),
        // `CredentialGapWire::Unanswered`
        ("Unanswered.detail: text", PERSON),
        // `OptionsReply::Underlyings`
        ("Underlyings.0: text", VENUE),
        // `ServerTimeGapWire::Unreachable`
        ("Unreachable.0: text", PERSON),
        // a known kind is its code; a word this build does not know (the first golden line's) crosses as received
        ("VenueAdapterDeclarationView.clock_declaration_word: text", PERSON),
        ("VenueReadAllowance.name: text", VENUE),
        ("VenueReadAllowance.spender: text", VENUE),
        // an operator's venue read: the venue's own words for its assets and instruments
        ("VenueReadBalance.asset: text", VENUE),
        ("VenueReadOpenOrder.symbol: text", VENUE),
        ("VenueReadOpenOrder.venue_order_id: text", VENUE),
        ("VenueReadPosition.outcome: text", VENUE),
        ("VenueReadPosition.symbol: text", VENUE),
        ("VenueReadPosition.title: text", VENUE),
        // `Err`'s sentence
        ("VenueReadReply.answer: text", PERSON),
        ("WireIdsReply.pairs: text", VENUE),
    ]
};

/// **Every text the gatewayhub's frames write is on [`GATEWAYHUB_TEXT`]** (the owner's rule: the wire carries
/// numbers), over every golden frame, so over every variant of every wire enum (the coverage check above): a new
/// enum crossing by its variant NAME, or a new id as a string, fails here.
#[test]
fn every_text_on_the_gatewayhub_wire_is_pinned() {
    use vike_hub_protocol::test_support::wire_text::{
        assert_pinned, golden_text_sites, text_sites,
    };
    let goldens = goldens();
    let mut found = std::collections::BTreeSet::new();
    for line in goldens.lines(REQUESTS) {
        if let Ok(Up::Verb(request)) = serde_json::from_str(&line) {
            found.extend(text_sites(&request));
        }
    }
    for line in goldens.lines(RESPONSES) {
        if let Ok(Down::Verb(response)) = serde_json::from_str(&line) {
            found.extend(text_sites(&response));
        }
    }
    found.extend(golden_text_sites::<OptionsFeedDown>(&goldens, FEED_DOWN));
    found.extend(lease_text_sites::<TradeUp>(TRADE_UP));
    found.extend(lease_text_sites::<TradeDown>(TRADE_DOWN));
    assert_pinned("gatewayhub wire", &found, GATEWAYHUB_TEXT);
}

/// The text sites of a trade golden's frames, each read as one lease reads it and probed inside a lease's writing
/// scope, where an order key is its numbers ([`assert_lease_round_trip`]'s reading).
fn lease_text_sites<T: Leased>(rel: &str) -> std::collections::BTreeSet<String> {
    let lines = goldens().lines(rel);
    let (opening, frames) = lines.split_first().expect("a trade golden holds frames");
    let sessions = Arc::new(OrderSessions::new());
    let (keys_in, keys_out) = (LeaseKeysIn::default(), LeaseKeysOut::default());
    take_opening::<T>(rel, opening, &sessions, &keys_in);
    let mut found = std::collections::BTreeSet::new();
    for golden in frames {
        let decoded: T = keys_in
            .read_frame(&sessions, || serde_json::from_str(golden))
            .expect("the frame decodes");
        keys_out
            .write_frame(
                &mut Vec::new(),
                &sessions,
                |_| {
                    found.extend(vike_hub_protocol::test_support::wire_text::text_sites(&decoded));
                    Ok::<(), ()>(())
                },
                |_, _| Ok(()),
            )
            .expect("probed");
    }
    found
}
