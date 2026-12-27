//! Unit tests of the wire's tables and helpers: the scope/surface/reply classification,
//! paging and reassembly, the feature pairs and the client's pure timing functions. The wire's
//! BYTES are pinned elsewhere (`tests/wire_tag_fixtures.rs`, over committed fixtures; the stream half is the tube's `wire_tests.rs`).

use std::time::Duration;

use vike_hub_protocol::auth::{self, DATAHUB_DOMAIN, Scope, VerbScope, scope_admits};
use vike_hub_protocol::conn::ReplyWait;
use vike_hub_protocol::features::{advertised_market_data_venues, market_data_venue_feature};
use vike_market_stream::opener::stream_deadline;
use vike_marketdata::FundingRatePoint;
use vike_marketdata::{Bar, TickQuote};

use super::*;
use crate::client::stated_heartbeat;

use vike_marketdata::test_support::flat_bar_unit_volume;

/// One of every request variant, so a classification test cannot miss a verb: the `match` in
/// `all_requests_are_listed` fails to COMPILE when a variant is added without being listed here.
fn all_requests() -> Vec<Request> {
    let what = FetchWhat::CatalogList { venue: "binance".into() };
    vec![
        Request::Ping,
        Request::DataOpen { venue: vike_model::Venue::Binance, network: None },
        Request::OptionsFeedOpen { feed: OptionsFeedSpec::MarkPrice { indexes: vec![] } },
        Request::Fetch { rid: 1, what: what.clone() },
        Request::FetchCredentialed { rid: 1, what },
        Request::FetchCancel { rid: 1 },
        Request::CatalogDescribe { venue: "binance".into() },
        Request::OptionsRest { call: OptionsCall::Underlyings },
        Request::ResolveFamily { venue: "polymarket".into(), family: "x-5m".into(), now_ms: 0 },
        Request::CredentialPresence { venue: "oanda".into() },
        Request::GatewayStatus,
        Request::ArmingQuery,
        Request::PreflightQuery {
            venues: vec![vike_model::Venue::Binance],
            step: crate::proto::PreflightStep::Batch,
        },
        Request::CredentialsChanged { account: 7 },
        Request::CredentialWrite {
            key: "a-provider-key".into(),
            value: vike_model::secret::Secret::new(SENT_VALUE.into()),
            actor: ActorWire::default(),
        },
        Request::RegisterInvite {
            invite: "0a1b2c3d".into(),
            proof: vec![1, 2, 3],
            nonce: [7u8; 32],
            proto_version: 1,
            device: "macbook".into(),
            public_key: vec![9u8; 32],
            key_id: "nk-0123456789abcdef".into(),
            ssh_key: "ssh-ed25519 AAAA".into(),
        },
        Request::TradeOpen {
            client_id: "tradehub-1".into(),
            venue: vike_model::Venue::Binance,
            account: vike_model::accounts::account_keys::AccountLabel::Default,
            tier: vike_model::AccountTier::Demo,
            resume: None,
            takeover: false,
            row: None,
        },
        Request::Status,
        Request::GridChangesOpen,
    ]
}

/// **`TradeOpen.row` is optional both ways**: a frame from an older client carries none and reads as `None` (the
/// daemon judges by the label alone), a `None` adds nothing to the bytes (an older daemon reads exactly what it
/// read before), and a named row round-trips.
#[test]
fn a_trade_open_row_is_optional_on_the_wire() {
    let open = |row| Request::TradeOpen {
        client_id: "tradehub-1".into(),
        venue: vike_model::Venue::Binance,
        account: vike_model::accounts::account_keys::AccountLabel::parse("OLD").expect("a label"),
        tier: vike_model::AccountTier::Demo,
        resume: None,
        takeover: false,
        row,
    };
    let without = serde_json::to_string(&open(None)).expect("encodes");
    assert!(!without.contains("row"), "{without}");
    assert_eq!(serde_json::from_str::<Request>(&without).expect("decodes"), open(None));
    let with = serde_json::to_string(&open(Some(2))).expect("encodes");
    assert!(with.contains("\"row\":2"), "{with}");
    assert_eq!(serde_json::from_str::<Request>(&with).expect("decodes"), open(Some(2)));
}

/// **A `TradeOpen` naming no account is refused at its decode**: a venue no build has, or a label the grammar
/// refuses, never reaches the hub, so a session is only ever an account's (and never the default account's under a
/// word it could not read). A well-formed open of the default account reads as before.
#[test]
fn a_trade_open_names_an_account_or_does_not_decode() {
    let open = |venue: &str, account: &str| {
        format!(
            r#"{{"TradeOpen":{{"client_id":"tradehub-1","venue":"{venue}","account":{account},"tier":"demo","resume":null,"takeover":false}}}}"#
        )
    };
    let fine = serde_json::from_str::<Request>(&open("binance", "null")).expect("decodes");
    assert!(matches!(
        fine,
        Request::TradeOpen { venue: vike_model::Venue::Binance, account, .. } if account.is_default()
    ));
    for (venue, account) in [("kalshi", "null"), ("binance", r#""alt""#), ("binance", r#""""#)] {
        let text = open(venue, account);
        assert!(serde_json::from_str::<Request>(&text).is_err(), "{text}");
    }
}

/// **The arming table's venues and route keys are typed and keep the bytes their words wrote**: the facts sorted
/// by the venue's word whatever order they were built in, the route keys as words. **A word this build cannot read
/// is skipped, never a decode error of the table** (which would read every account as `gateway unavailable`): a
/// newer daemon's venue in `properties`, or a route key `AccountRef::from_word` refuses in `key_changed` or
/// `start_inputs`, is dropped, as the tradehub's readers dropped it when the fields were text.
#[test]
fn an_arming_table_keeps_its_bytes_and_skips_a_word_this_build_cannot_read() {
    use vike_model::Venue;
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    let facts = vike_model::VenueAdapterDeclarationView {
        adapter_present: true,
        addresses_accounts: true,
        takes_reconcile_trigger: false,
        grid_source: vike_model::GridSource::InHand,
        clock_declaration_word: vike_model::ClockDeclarationKind::Wired,
    };
    let fact_words = serde_json::to_string(&facts).expect("encodes");
    let alt =
        AccountRef { venue: Venue::Binance, label: AccountLabel::parse("ALT").expect("a label") };
    let okx = AccountRef::sole_account_of(Venue::Okx);
    let table = ArmingTableWire {
        properties: vec![(Venue::Okx, facts.clone()), (Venue::Binance, facts.clone())],
        rows: Vec::new(),
        key_changed: vec![alt, okx],
        start_inputs: [(AccountRef::sole_account_of(Venue::Binance), 3), (alt, 4)].into(),
    };
    let written = format!(
        r#"{{"properties":{{"binance":{fact_words},"okx":{fact_words}}},"rows":[],"key_changed":["binance#ALT","okx"],"start_inputs":{{"binance":3,"binance#ALT":4}}}}"#
    );
    assert_eq!(serde_json::to_string(&table).expect("encodes"), written);
    let read: ArmingTableWire = serde_json::from_str(&written).expect("decodes");
    assert_eq!(serde_json::to_string(&read).expect("encodes"), written, "read back byte for byte");

    let newer = format!(
        r#"{{"properties":{{"binance":{fact_words},"kalshi":{fact_words},"okx":{fact_words}}},"rows":[],"key_changed":["binance#ALT","kalshi","binance#alt","okx"],"start_inputs":{{"binance":3,"binance#ALT":4,"kalshi#X":5}}}}"#
    );
    let read: ArmingTableWire =
        serde_json::from_str(&newer).expect("a word it cannot read is no decode error");
    assert_eq!(read.properties, vec![(Venue::Binance, facts.clone()), (Venue::Okx, facts)]);
    assert_eq!(read.key_changed, vec![alt, okx]);
    assert_eq!(read.start_inputs, table.start_inputs);
}

#[test]
fn all_requests_are_listed() {
    // Exhaustive on purpose: the day a variant is added this stops compiling until it is listed in
    // `all_requests`, which every classification test below iterates.
    for r in all_requests() {
        match r {
            Request::Ping
            | Request::DataOpen { .. }
            | Request::OptionsFeedOpen { .. }
            | Request::Fetch { .. }
            | Request::FetchCredentialed { .. }
            | Request::FetchCancel { .. }
            | Request::CatalogDescribe { .. }
            | Request::OptionsRest { .. }
            | Request::ResolveFamily { .. }
            | Request::CredentialPresence { .. }
            | Request::GatewayStatus
            | Request::ArmingQuery
            | Request::PreflightQuery { .. }
            | Request::CredentialsChanged { .. }
            | Request::CredentialWrite { .. }
            | Request::RegisterInvite { .. }
            | Request::TradeOpen { .. }
            | Request::Status
            | Request::GridChangesOpen => {}
        }
    }
    assert_eq!(all_requests().len(), 19);
}

/// The value a `CredentialWrite` carries in these tests: no `Debug` of the frame may contain it.
const SENT_VALUE: &str = "zzz-value-that-must-never-be-echoed-zzz";

/// **A credential write's VALUE never reaches a `Debug`** (row 1.3): the frame derives `Debug` and the value is a
/// `Secret`, so the key name prints and the value does not; on the wire it is its plain string, read back whole.
#[test]
fn a_credential_writes_value_is_on_the_wire_and_in_no_debug() {
    let write = all_requests()
        .into_iter()
        .find(|r| matches!(r, Request::CredentialWrite { .. }))
        .expect("listed");
    let rendered = format!("{write:?} {write:#?}");
    assert!(!rendered.contains(SENT_VALUE), "Debug printed the value: {rendered}");
    assert!(rendered.contains("a-provider-key") && rendered.contains("<redacted>"), "{rendered}");
    let json = serde_json::to_string(&write).expect("encodes");
    assert!(json.contains(&format!("\"value\":\"{SENT_VALUE}\"")), "{json}");
    let read: Request = serde_json::from_str(&json).expect("decodes");
    assert_eq!(read, write);
}

#[test]
fn request_kinds_are_the_variant_names_and_distinct() {
    let kinds: Vec<&str> = all_requests().iter().map(request_kind).collect();
    let mut sorted = kinds.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), kinds.len(), "two verbs share a name: {kinds:?}");
    for (request, kind) in all_requests().iter().zip(&kinds) {
        let json = serde_json::to_value(request).expect("a request serializes");
        let tag = match &json {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Object(o) => o.keys().next().expect("one tag").clone(),
            other => panic!("unexpected request shape {other}"),
        };
        assert_eq!(&tag, kind, "request_kind must be the WIRE tag");
    }
}

/// The scope table, pinned verb by verb: the cheap verbs are Read, the credentialed fetch is Write (and so
/// is a keyless fetch of a client-named WINDOW: `the_scope_of_a_keyless_fetch_follows_its_lane`).
#[test]
fn the_scope_table_is_pinned_per_verb() {
    for request in all_requests() {
        let expected = match request {
            Request::FetchCredentialed { .. } | Request::CredentialsChanged { .. } => {
                VerbScope::Write
            }
            Request::ArmingQuery
            | Request::PreflightQuery { .. }
            | Request::TradeOpen { .. }
            | Request::CredentialWrite { .. }
            | Request::RegisterInvite { .. } => VerbScope::Trade,
            _ => VerbScope::Read,
        };
        assert_eq!(required_scope(&request), expected, "{}", request_kind(&request));
    }
}

/// One of every fetch lane. The `match` fails to COMPILE when a lane is added without being listed.
fn every_fetch_what() -> Vec<FetchWhat> {
    let what = vec![
        FetchWhat::Klines {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            start_ms: 0,
            end_ms: i64::MAX,
        },
        FetchWhat::Funding {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start_ms: 0,
            end_ms: i64::MAX,
        },
        FetchWhat::Ticks {
            venue: "dukascopy".into(),
            symbol: "EURUSD".into(),
            start_ms: 0,
            end_ms: i64::MAX,
        },
        FetchWhat::CatalogList { venue: "binance".into() },
        FetchWhat::CatalogSearch {
            venue: "binance".into(),
            query: "btc".into(),
            tab: None,
            filter_venue: None,
        },
        FetchWhat::OptionIndex { kind: OptionIndexKind::Option },
        FetchWhat::OptionTrades { currency: "BTC".into(), start_ms: 0, end_ms: i64::MAX },
        FetchWhat::ClosedMarketRules { venue: "polymarket".into(), start_ms: 0, end_ms: i64::MAX },
        FetchWhat::MarketRulesOfToken { venue: "polymarket".into(), token: "123".into() },
        FetchWhat::SeriesMarketRules {
            venue: "polymarket".into(),
            series: "btc-updown-5m".into(),
            start_ms: 0,
            end_ms: i64::MAX,
        },
    ];
    for w in &what {
        match w {
            FetchWhat::Klines { .. }
            | FetchWhat::Funding { .. }
            | FetchWhat::Ticks { .. }
            | FetchWhat::CatalogList { .. }
            | FetchWhat::CatalogSearch { .. }
            | FetchWhat::OptionIndex { .. }
            | FetchWhat::OptionTrades { .. }
            | FetchWhat::ClosedMarketRules { .. }
            | FetchWhat::MarketRulesOfToken { .. }
            | FetchWhat::SeriesMarketRules { .. } => {}
        }
    }
    what
}

/// **A keyless fetch of a client-named WINDOW needs the Write scope**, as the datahub's `Backfill` did;
/// the catalog and option-index lanes, whose cost is the venue's own universe, stay Read. The table is
/// per lane, not per verb: `Request::Fetch` is one variant.
#[test]
fn the_scope_of_a_keyless_fetch_follows_its_lane() {
    for what in every_fetch_what() {
        let expected = match what {
            FetchWhat::Klines { .. }
            | FetchWhat::Funding { .. }
            | FetchWhat::Ticks { .. }
            | FetchWhat::OptionTrades { .. }
            | FetchWhat::ClosedMarketRules { .. }
            | FetchWhat::SeriesMarketRules { .. } => VerbScope::Write,
            FetchWhat::CatalogList { .. }
            | FetchWhat::CatalogSearch { .. }
            | FetchWhat::OptionIndex { .. }
            | FetchWhat::MarketRulesOfToken { .. } => VerbScope::Read,
        };
        let lane = what.lane();
        let fetch = Request::Fetch { rid: 1, what: what.clone() };
        assert_eq!(required_scope(&fetch), expected, "Fetch/{lane}");
        // Only the credentialed klines lane exists, and it is Write whatever the lane says.
        assert_eq!(
            required_scope(&Request::FetchCredentialed { rid: 1, what }),
            VerbScope::Write,
            "FetchCredentialed/{lane}"
        );
        // A Read connection is refused the window lanes and admitted the cheap ones, a Write one both.
        assert_eq!(scope_admits(Scope::Read, required_scope(&fetch)), expected == VerbScope::Read);
        assert!(scope_admits(Scope::Write, required_scope(&fetch)), "Fetch/{lane}");
        for authed in [Scope::Account, Scope::Trade] {
            assert!(!scope_admits(authed, required_scope(&fetch)), "{authed:?} Fetch/{lane}");
        }
    }
}

/// **Who may call each verb, per authenticated scope**: every verb against every `Scope` (the window
/// fetch lanes are `the_scope_of_a_keyless_fetch_follows_its_lane`'s). A Read connection cannot send
/// the credentialed fetch, `Scope::Account` sends nothing, and `Scope::Trade` is not a superset in
/// either direction: it sends the trade surface and nothing else, and no other scope sends that.
#[test]
fn who_may_call_each_verb_is_pinned_per_scope() {
    for request in all_requests() {
        let callers: &[Scope] = match request {
            Request::FetchCredentialed { .. } | Request::CredentialsChanged { .. } => {
                &[Scope::Write]
            }
            Request::ArmingQuery
            | Request::PreflightQuery { .. }
            | Request::TradeOpen { .. }
            | Request::CredentialWrite { .. }
            | Request::RegisterInvite { .. } => &[Scope::Trade],
            _ => &[Scope::Read, Scope::Write],
        };
        for authed in [Scope::Read, Scope::Write, Scope::Account, Scope::Trade] {
            let admitted = scope_admits(authed, required_scope(&request));
            assert_eq!(
                admitted,
                callers.contains(&authed),
                "{authed:?} {}",
                request_kind(&request)
            );
        }
    }
}

#[test]
fn the_surface_table_is_pinned_per_verb() {
    for request in all_requests() {
        let expected = match request {
            Request::DataOpen { .. } => Surface::Stream,
            Request::OptionsFeedOpen { .. } => Surface::FeedOptions,
            Request::TradeOpen { .. } => Surface::Trade,
            Request::GridChangesOpen => Surface::GridChanges,
            _ => Surface::Rpc,
        };
        assert_eq!(surface_of(&request), expected, "{}", request_kind(&request));
    }
}

#[test]
fn the_reply_class_table_is_pinned_per_verb() {
    for request in all_requests() {
        let expected = match request {
            Request::Fetch { .. } | Request::FetchCredentialed { .. } => ReplyWait::Progress,
            // The two that call a venue's REST endpoint keep the long bound…
            Request::OptionsRest { .. }
            | Request::ResolveFamily { .. }
            | Request::PreflightQuery { .. }
            | Request::CredentialsChanged { .. }
            | Request::CredentialWrite { .. }
            | Request::RegisterInvite { .. } => ReplyWait::Bounded,
            // …every pure lookup gets the short one.
            _ => ReplyWait::Lookup,
        };
        assert_eq!(reply_wait(&request), expected, "{}", request_kind(&request));
    }
}

/// A mac minted for the gateway must not verify at the datahub, even with the same key bytes.
#[test]
fn the_domain_separator_is_disjoint_from_the_datahubs() {
    let key = b"one key reused by mistake";
    let nonce = [7u8; 32];
    let mac = auth::sign(GATEWAYHUB_DOMAIN, key, &nonce, GATEWAYHUB_PROTO_VERSION, Scope::Write);
    assert!(auth::verify(
        GATEWAYHUB_DOMAIN,
        key,
        &nonce,
        GATEWAYHUB_PROTO_VERSION,
        Scope::Write,
        &mac
    ));
    assert!(
        !auth::verify(DATAHUB_DOMAIN, key, &nonce, GATEWAYHUB_PROTO_VERSION, Scope::Write, &mac),
        "a gateway mac replayed at the datahub verified"
    );
    assert!(
        GATEWAYHUB_DOMAIN.as_bytes().ends_with(&[0]),
        "NUL-terminated, so no domain is a prefix"
    );
    assert_ne!(GATEWAYHUB_DOMAIN, DATAHUB_DOMAIN);
}

#[test]
fn a_funding_point_crosses_without_losing_a_bit() {
    let p = FundingRatePoint {
        timestamp_ms: 1_700_000_000_000,
        rate: -0.000_123_456_789_012_3,
        premium: Some(0.1 + 0.2),
        mark: Some(76_038.8 + 1.0 / 3.0),
    };
    let json = serde_json::to_string(&p).unwrap();
    let back: FundingRatePoint = serde_json::from_str(&json).unwrap();
    assert_eq!(back.timestamp_ms, p.timestamp_ms);
    assert_eq!(back.rate.to_bits(), p.rate.to_bits());
    assert_eq!(back.premium.map(f64::to_bits), p.premium.map(f64::to_bits));
    assert_eq!(back.mark.map(f64::to_bits), p.mark.map(f64::to_bits));
    let none = FundingRatePoint { premium: None, mark: None, ..p };
    let json = serde_json::to_string(&none).unwrap();
    assert_eq!(serde_json::from_str::<FundingRatePoint>(&json).unwrap().premium, None);
    assert!(!json.contains("mark"), "no price, no field");
}

/// A frame from a peer older than the `mark` field reads as "no price"; a newer frame carries it.
#[test]
fn a_funding_frame_without_a_mark_is_a_point_with_none() {
    let old: FundingRatePoint =
        serde_json::from_str(r#"{"timestamp_ms":1,"rate":0.0001,"premium":null}"#).unwrap();
    assert_eq!(old.mark, None);
    let new: FundingRatePoint =
        serde_json::from_str(r#"{"timestamp_ms":1,"rate":0.0001,"premium":null,"mark":2.5}"#)
            .unwrap();
    assert_eq!(new.mark, Some(2.5));
}

#[test]
fn the_venue_feature_pairs_read_back_what_they_write_and_do_not_shadow_each_other() {
    let features = vec![
        market_data_venue_feature("binance"),
        credentialed_data_venue_feature("oanda"),
        market_data_venue_feature("polymarket"),
        cs_venue_feature("alpaca"),
        "cs_venue=".to_string(),
        "market_data_venue=".to_string(),
        "market_data_venue=  ".to_string(),
        FEATURE_GATEWAY_DATA.to_string(),
    ];
    assert_eq!(advertised_market_data_venues(&features), ["binance", "polymarket"]);
    assert_eq!(advertised_credentialed_data_venues(&features), ["oanda"]);
    assert_eq!(advertised_cs_venues(&features), ["alpaca"], "cs_venue= reads its own prefix only");
    assert!(welcome_is_gatewayhub(&[GATEWAYHUB_PLANE_SENTINEL.to_string()]));
    assert!(!welcome_is_gatewayhub(&features));
    let msg = plane_mismatch_message("127.0.0.1:1", &features);
    assert!(msg.contains("127.0.0.1:1") && msg.contains(GATEWAYHUB_PLANE_SENTINEL), "{msg}");
}

/// `DataOpen`'s `network` is absent from the frame when none is named, so every old peer's bytes are
/// unchanged and an old frame reads as "no network"; a named network crosses as itself.
#[test]
fn a_data_open_without_a_network_has_the_bytes_it_always_had() {
    let none = serde_json::to_string(&Request::DataOpen {
        venue: vike_model::Venue::Binance,
        network: None,
    });
    assert_eq!(none.unwrap(), r#"{"DataOpen":{"venue":"binance"}}"#);
    let named = Request::DataOpen {
        venue: vike_model::Venue::Hyperliquid,
        network: Some(vike_model::VenueNetwork::Testnet.word().into()),
    };
    let json = serde_json::to_string(&named).unwrap();
    assert_eq!(json, r#"{"DataOpen":{"venue":"hyperliquid","network":"testnet"}}"#);
    let old: Request = serde_json::from_str(r#"{"DataOpen":{"venue":"okx"}}"#).unwrap();
    assert!(matches!(old, Request::DataOpen { network: None, .. }));
}

/// `DataOpen`'s MSGPACK body (named fields, behind its magic), byte for byte, both ways: the verb's tag is its code
/// (protocol 7: `DataOpen` is 1, where protocol 6 wrote `0xa8 "DataOpen"`) and the venue crosses as its word, the bytes
/// a `String` of it wrote. The body a writer before the codes put there (the tag by its name) still reads.
#[test]
fn a_data_open_has_the_msgpack_bytes_it_always_had() {
    use vike_hub_protocol::frame::{BodyCodec, MSGPACK_BODY_MAGIC, decode_body, encode_frame};
    let none = Request::DataOpen { venue: vike_model::Venue::Binance, network: None };
    let named = Request::DataOpen {
        venue: vike_model::Venue::Hyperliquid,
        network: Some(vike_model::VenueNetwork::Testnet.word().into()),
    };
    let (coded, by_name): (&[u8], &[u8]) = (&[0x81, 0x01], &[0x81, 0xa8]);
    let none_fields = [&[0x81, 0xa5][..], b"venue", &[0xa7], b"binance"].concat();
    let named_fields = [
        &[0x82, 0xa5][..],
        b"venue",
        &[0xab],
        b"hyperliquid",
        &[0xa7],
        b"network",
        &[0xa7],
        b"testnet",
    ]
    .concat();
    for (open, fields) in [(none, none_fields), (named, named_fields)] {
        let body = [&MSGPACK_BODY_MAGIC[..], coded, &fields[..]].concat();
        assert_eq!(encode_frame(BodyCodec::Msgpack, &open).unwrap()[4..], body[..], "{open:?}");
        assert_eq!(decode_body::<Request>(&body).unwrap(), open);
        let older = [&MSGPACK_BODY_MAGIC[..], by_name, b"DataOpen", &fields[..]].concat();
        assert_eq!(decode_body::<Request>(&older).unwrap(), open, "the name form still reads");
    }
}

/// **A venue word, a verb's tag and an enum of this wire cross a msgpack body as codes, byte for byte** (protocol 7,
/// the owner's «do» of 2026-12-24), and JSON keeps every word: `CatalogDescribe { venue: "binance" }` was
/// `81 af "CatalogDescribe" 81 a5 "venue" a7 "binance"` and is `81 06 81 a5 "venue" 01`.
#[test]
fn a_venue_word_and_a_tag_cross_msgpack_as_codes() {
    use vike_hub_protocol::frame::{BodyCodec, MSGPACK_BODY_MAGIC, decode_body, encode_frame};
    let describe = Request::CatalogDescribe { venue: "binance".into() };
    let body = [&MSGPACK_BODY_MAGIC[..], &[0x81, 0x06, 0x81, 0xa5], b"venue", &[0x01]].concat();
    assert_eq!(encode_frame(BodyCodec::Msgpack, &describe).unwrap()[4..], body[..]);
    assert_eq!(decode_body::<Request>(&body).unwrap(), describe);
    assert_eq!(
        serde_json::to_string(&describe).unwrap(),
        r#"{"CatalogDescribe":{"venue":"binance"}}"#,
        "JSON keeps the words"
    );
    // a word no venue of this build is crosses as the text it is, so the daemon still refuses it by name
    let unknown = Request::CatalogDescribe { venue: "nosuch".into() };
    let wire = encode_frame(BodyCodec::Msgpack, &unknown).unwrap();
    assert_eq!(decode_body::<Request>(&wire[4..]).unwrap(), unknown);
    // an interval word reads back as it was written, a word the vocabulary does not hold included
    for interval in ["1m", "1h", "1d", "not-an-interval"] {
        let klines = Request::Fetch {
            rid: 1,
            what: FetchWhat::Klines {
                venue: "binance".into(),
                symbol: "BTCUSDT".into(),
                interval: interval.into(),
                start_ms: 0,
                end_ms: 1,
            },
        };
        let wire = encode_frame(BodyCodec::Msgpack, &klines).unwrap();
        assert_eq!(decode_body::<Request>(&wire[4..]).unwrap(), klines, "{interval}");
    }
    // every verb round-trips through a msgpack body
    for request in all_requests() {
        let wire = encode_frame(BodyCodec::Msgpack, &request).unwrap();
        assert_eq!(decode_body::<Request>(&wire[4..]).unwrap(), request, "{request:?}");
    }
}

/// **A code this build holds nothing for is a decode ERROR**, surfaced as a body that does not decode is (the daemon
/// answers `Response::Error` and keeps the connection; a client fails the call): never a default, never a panic.
#[test]
fn an_unknown_code_is_a_decode_error() {
    use vike_hub_protocol::frame::{MSGPACK_BODY_MAGIC, decode_body};
    let body = |bytes: &[u8]| [&MSGPACK_BODY_MAGIC[..], bytes].concat();
    // a verb's tag no `Request` holds
    let err = decode_body::<Request>(&body(&[0x81, 0x7f, 0xc0])).unwrap_err();
    assert!(err.to_string().contains("no variant of this build has the code 127"), "{err}");
    assert!(decode_body::<Response>(&body(&[0x81, 0x7f, 0xc0])).is_err());
    assert!(decode_body::<OptionsFeedDown>(&body(&[0x7f])).is_err());
    // `CatalogDescribe` (6) naming a venue code no venue holds
    assert_eq!(vike_model::Venue::from_code(0x7e), None);
    let no_venue = [&[0x81, 0x06, 0x81, 0xa5][..], b"venue", &[0x7e]].concat();
    assert!(decode_body::<Request>(&body(&no_venue)).is_err());
    // `PreflightQuery` (12) with a step no `PreflightStep` holds
    let no_step =
        [&[0x81, 0x0c, 0x82, 0xa6][..], b"venues", &[0x90, 0xa4], b"step", &[0x7f]].concat();
    assert!(decode_body::<Request>(&body(&no_step)).is_err());
    // `PresenceIs` (12) with a place no presence holds
    let no_presence = [&[0x81, 0x0c, 0x81, 0xa8][..], b"presence", &[0x63]].concat();
    assert!(decode_body::<Response>(&body(&no_presence)).is_err());
}

/// **The arming table skips what this build cannot name, in a msgpack body as in JSON**: a row whose venue is a code
/// (or a word) no venue of this build holds, and a venue's facts keyed by one, are skipped and every other row and
/// fact is read. A table that failed to decode would read every account as `gateway unavailable`.
#[test]
fn an_arming_table_skips_a_venue_this_build_cannot_name() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    use vike_model::{AccountTier, ArmingBlock, Venue, VenueAdapterDeclarationView};
    let row = |venue| ArmingRowWire {
        venue,
        label: Default::default(),
        tier: Some(AccountTier::Demo),
        effective: None,
        block_word: ArmingBlock::None.into(),
        account_ids: vec![7],
        book: Some("spot".into()),
    };
    let table = ArmingTableWire {
        properties: vec![
            (Venue::Binance, VenueAdapterDeclarationView::absent()),
            (Venue::Okx, VenueAdapterDeclarationView::absent()),
        ],
        rows: vec![row(Venue::Okx), row(Venue::Binance)],
        ..Default::default()
    };
    // both forms read back whole (the facts in the words' order)
    let wire = encode_frame(BodyCodec::Msgpack, &table).unwrap();
    assert_eq!(decode_body::<ArmingTableWire>(&wire[4..]).unwrap(), table);
    let json = serde_json::to_string(&table).unwrap();
    assert!(json.contains(r#""venue":"okx","label":null,"tier":"demo""#), "{json}");
    assert_eq!(serde_json::from_str::<ArmingTableWire>(&json).unwrap(), table);
    // a later daemon's table: a venue code no venue of this build holds, keying a fact and naming a row
    #[derive(serde::Serialize)]
    #[serde(untagged)]
    enum Row {
        Ours(ArmingRowWire),
        Later { venue: u8, block_word: u8 },
    }
    #[derive(serde::Serialize)]
    struct Later {
        properties: std::collections::BTreeMap<u8, VenueAdapterDeclarationView>,
        rows: Vec<Row>,
    }
    const NO_VENUE: u8 = 0x7e;
    assert_eq!(Venue::from_code(NO_VENUE), None);
    let later = Later {
        properties: [Venue::Binance.code(), NO_VENUE]
            .map(|code| (code, VenueAdapterDeclarationView::absent()))
            .into(),
        rows: vec![Row::Later { venue: NO_VENUE, block_word: 0 }, Row::Ours(row(Venue::Binance))],
    };
    let wire = encode_frame(BodyCodec::Msgpack, &later).unwrap();
    let read = decode_body::<ArmingTableWire>(&wire[4..]).unwrap();
    assert_eq!(read.properties, vec![(Venue::Binance, VenueAdapterDeclarationView::absent())]);
    assert_eq!(read.rows, vec![row(Venue::Binance)], "the row this build cannot name is skipped");
    // the same table in words
    let json = r#"{"properties":{},"rows":[{"venue":"kalshi","block_word":"none"},{"venue":"binance","label":null,"tier":"demo","effective":null,"block_word":"none","account_ids":[7],"book":"spot"}]}"#;
    assert_eq!(
        serde_json::from_str::<ArmingTableWire>(json).unwrap().rows,
        vec![row(Venue::Binance)]
    );
}

/// **The status report keeps its JSON bytes and carries its venues as codes in a msgpack body.** A held-list refusal
/// is `vike_catalog::held_list::HeldListRefusal`, whose own serde the datahub's relay writes too: its JSON here is that
/// serde's, byte for byte, and only this field's msgpack carries the venue's code. A word no venue of this build is
/// crosses as the text it is.
#[test]
fn a_status_report_codes_its_venues_in_msgpack_and_keeps_its_json() {
    use vike_catalog::held_list::HeldListRefusal;
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    use vike_hub_protocol::test_support::wire_text::text_sites;
    let report = GatewayStatusReport {
        market_data_venues: vec!["binance".into(), "a-later-venue".into()],
        credentialed_data_venues: vec!["oanda".into()],
        list_refusals: vec![HeldListRefusal {
            venue: "ig".into(),
            why: "the list walk was refused".into(),
            refusal_id: None,
            at_ms: 7,
        }],
        ..Default::default()
    };
    let json = serde_json::to_string(&report).unwrap();
    let rows = serde_json::to_string(&report.list_refusals).unwrap();
    assert!(json.ends_with(&format!(r#""list_refusals":{rows}}}"#)), "{json}");
    assert!(json.contains(r#""market_data_venues":["binance","a-later-venue"]"#), "{json}");
    assert_eq!(serde_json::from_str::<GatewayStatusReport>(&json).unwrap(), report);
    let wire = encode_frame(BodyCodec::Msgpack, &report).unwrap();
    assert_eq!(decode_body::<GatewayStatusReport>(&wire[4..]).unwrap(), report);
    // the text a msgpack body still carries: the word no venue is, and the refusal's sentence
    let sites: Vec<String> = text_sites(&report).into_iter().collect();
    assert_eq!(sites, ["GatewayStatusReport.market_data_venues: text", "ListRefusalRow.why: text"]);
}

/// **The enums of the crates below that this wire carries cross a msgpack body as their PLACES**
/// (`vike_model::lease_codes`), every place pinned here: append a variant, never insert or reorder. A body from
/// before the places (the name) still reads, a place no variant holds is a decode error, and JSON keeps each word.
#[test]
fn the_enums_of_the_crates_below_cross_msgpack_as_their_places() {
    use vike_catalog::{CatalogMode, PickerTab};
    use vike_hub_protocol::frame::{BodyCodec, MSGPACK_BODY_MAGIC, decode_body, encode_frame};
    use vike_marketdata::OptionKind;
    use vike_model::CredentialPresence;
    use vike_model::lease_codes::first_misread_place;
    use vike_venues::BudgetScope;
    fn packed<T: serde::Serialize>(value: &T) -> Vec<u8> {
        encode_frame(BodyCodec::Msgpack, value).unwrap()[4 + MSGPACK_BODY_MAGIC.len()..].to_vec()
    }
    fn read<T: serde::de::DeserializeOwned>(msgpack: &[u8]) -> std::io::Result<T> {
        decode_body(&[&MSGPACK_BODY_MAGIC[..], msgpack].concat())
    }
    macro_rules! places {
        ($t:ty: $($variant:ident),+) => {{
            let all = [$(<$t>::$variant),+];
            for (place, value) in all.into_iter().enumerate() {
                assert_eq!(packed(&value), [place as u8], "{value:?}");
                assert_eq!(read::<$t>(&[place as u8]).unwrap(), value);
                // the name a writer before the places put in a binary body
                let name = serde_json::to_value(value).unwrap();
                assert_eq!(read::<$t>(&packed(&name)).unwrap(), value);
            }
            assert!(read::<$t>(&[all.len() as u8]).is_err(), "a place no variant holds");
            assert_eq!(first_misread_place::<$t>(), None);
        }};
    }
    places!(PickerTab: Stocks, Forex, Crypto, Perps, Options, Futures, Indices, Prediction);
    places!(CatalogMode: Enumerable, QueryBacked);
    places!(BudgetScope: Ip, Account, Key, Connection);
    assert_eq!(serde_json::to_string(&PickerTab::Perps).unwrap(), r#""Perps""#);
    assert_eq!(serde_json::to_string(&BudgetScope::Account).unwrap(), r#""account""#);

    // a field's codec alone (the type's own serde, which other wires carry, still writes its word)
    let presences = [
        CredentialPresence::NotNeeded,
        CredentialPresence::Present,
        CredentialPresence::Absent,
        CredentialPresence::Unreadable,
        CredentialPresence::NotChecked,
    ];
    for (place, presence) in presences.into_iter().enumerate() {
        let reply = packed(&Response::PresenceIs { presence });
        assert_eq!(reply, [&[0x81, 0x0c, 0x81, 0xa8][..], b"presence", &[place as u8]].concat());
        assert!(matches!(
            read::<Response>(&reply).unwrap(),
            Response::PresenceIs { presence: got } if got == presence
        ));
        let word = serde_json::to_value(presence).unwrap();
        assert_eq!(packed(&presence), packed(&word), "its own serde is its word");
    }
    let trade = |kind| OptionTradeRow {
        ts: 1,
        underlying: "BTC".into(),
        instrument: "BTC-30OCT26-100000-C".into(),
        expiry_ms: 2,
        strike: 100_000.0,
        kind,
        trade_id: "303871231".into(),
        price: 0.05,
        amount: 1.0,
        is_buyer_maker: false,
        iv: None,
        mark_price: None,
        index_price: 99_000.0,
        premium_in_coin: true,
    };
    for (place, kind) in [OptionKind::Call, OptionKind::Put].into_iter().enumerate() {
        let row = packed(&trade(kind));
        let at = row.windows(5).position(|w| w == b"\xa4kind").expect("the kind's key") + 5;
        assert_eq!(row[at], place as u8, "{kind:?}");
        assert_eq!(read::<OptionTradeRow>(&row).unwrap(), trade(kind));
        let word = serde_json::to_value(kind).unwrap();
        assert_eq!(packed(&kind), packed(&word), "its own serde is its word");
    }

    // a failure is `[place, text]`
    for (place, failure) in
        [SourceError::Fetch("venue down".into()), SourceError::Refused("venue down".into())]
            .into_iter()
            .enumerate()
    {
        let body = [&[0x92, place as u8, 0xaa][..], b"venue down"].concat();
        assert_eq!(packed(&failure), body, "{failure:?}");
        assert_eq!(read::<SourceError>(&body).unwrap(), failure);
        let named = serde_json::to_value(&failure).unwrap();
        assert_eq!(
            read::<SourceError>(&packed(&named)).unwrap(),
            failure,
            "the name form still reads"
        );
    }
    assert!(read::<SourceError>(&[0x92, 0x02, 0xa1, b'x']).is_err(), "a place no variant holds");
}

/// The `trade_venue=` pair is a third set beside `market_data_venue=` and `credentialed_data_venue=`, read through ONE prefix.
#[test]
fn the_trade_venue_pair_reads_back_what_it_writes_and_shadows_nothing() {
    let features = vec![
        trade_venue_feature("binance"),
        market_data_venue_feature("binance"),
        credentialed_data_venue_feature("oanda"),
        trade_venue_feature("oanda"),
        "trade_venue=".to_string(),
        FEATURE_GATEWAY_TRADE.to_string(),
    ];
    assert_eq!(advertised_trade_venues(&features), ["binance", "oanda"]);
    assert_eq!(advertised_market_data_venues(&features), ["binance"]);
    assert_eq!(advertised_credentialed_data_venues(&features), ["oanda"]);
}

/// The trade strings are disjoint from the data vocabulary: a data build must never advertise one by
/// accident, and a trade daemon appends exactly these.
#[test]
fn the_trade_vocabulary_is_disjoint_from_the_data_vocabulary() {
    for f in KNOWN_TRADE_FEATURES {
        assert!(!KNOWN_FEATURES.contains(&f), "{f} is in both vocabularies");
    }
    assert_eq!(KNOWN_TRADE_FEATURES.len(), 21);
}

#[test]
fn every_fetch_lane_names_its_feature() {
    let (v, s) = (String::from("v"), String::from("s"));
    let lanes = [
        (
            FetchWhat::Klines {
                venue: v.clone(),
                symbol: s.clone(),
                interval: "1m".into(),
                start_ms: 0,
                end_ms: 1,
            },
            FEATURE_GATEWAY_FETCH,
            "klines",
        ),
        (
            FetchWhat::Funding { venue: v.clone(), symbol: s.clone(), start_ms: 0, end_ms: 1 },
            FEATURE_GATEWAY_FETCH,
            "funding",
        ),
        (
            FetchWhat::Ticks { venue: "dukascopy".into(), symbol: s, start_ms: 0, end_ms: 1 },
            FEATURE_GATEWAY_TICKS,
            "ticks",
        ),
        (FetchWhat::CatalogList { venue: v.clone() }, FEATURE_GATEWAY_CATALOG, "catalog_list"),
        (
            FetchWhat::CatalogSearch { venue: v, query: "q".into(), tab: None, filter_venue: None },
            FEATURE_GATEWAY_CATALOG,
            "catalog_search",
        ),
        (
            FetchWhat::OptionIndex { kind: OptionIndexKind::Option },
            FEATURE_GATEWAY_OPTIONS,
            "option_index",
        ),
        (
            FetchWhat::OptionTrades { currency: "BTC".into(), start_ms: 0, end_ms: 1 },
            FEATURE_GATEWAY_OPTION_TRADES,
            "option_trades",
        ),
        (
            FetchWhat::ClosedMarketRules { venue: "polymarket".into(), start_ms: 0, end_ms: 1 },
            FEATURE_GATEWAY_MARKET_RULES,
            "closed_market_rules",
        ),
        (
            FetchWhat::MarketRulesOfToken { venue: "polymarket".into(), token: "1".into() },
            FEATURE_GATEWAY_MARKET_RULES,
            "market_rules_of_token",
        ),
        (
            FetchWhat::SeriesMarketRules {
                venue: "polymarket".into(),
                series: "btc-updown-5m".into(),
                start_ms: 0,
                end_ms: 1,
            },
            FEATURE_GATEWAY_MARKET_RULES_SERIES,
            "series_market_rules",
        ),
    ];
    for (what, feature, lane) in lanes {
        assert_eq!(what.feature(), feature);
        assert_eq!(what.lane(), lane);
    }
}

// ---- Paging and reassembly -----------------------------------------------------------------------

#[test]
fn pages_of_splits_by_payload_and_loses_no_row() {
    let rows: Vec<Bar> = (0..500).map(|i| flat_bar_unit_volume(i, 100.0 + i as f64)).collect();
    let one = serde_json::to_vec(&rows[0]).unwrap().len();
    // A ceiling that fits about 40 rows beside the envelope allowance.
    let pages: Vec<Vec<Bar>> = pages_of(rows.clone(), 256 + 40 * (one + 1)).collect();
    assert!(pages.len() > 10, "500 rows at ~40 a page is a dozen pages, got {}", pages.len());
    assert!(pages.iter().all(|p| !p.is_empty()));
    let flat: Vec<Bar> = pages.into_iter().flatten().collect();
    assert_eq!(flat, rows, "order and content survive the split");
}

#[test]
fn a_row_larger_than_the_ceiling_is_its_own_page_and_nothing_is_no_pages() {
    let big = vec![
        flat_bar_unit_volume(1, 1.0),
        flat_bar_unit_volume(2, 2.0),
        flat_bar_unit_volume(3, 3.0),
    ];
    let pages: Vec<Vec<Bar>> = pages_of(big, 1).collect();
    assert_eq!(pages.len(), 3, "one row per page when the ceiling is smaller than a row");
    assert_eq!(pages_of(Vec::<Bar>::new(), FETCH_PAGE_CEILING_BYTES).count(), 0);
}

/// The splitter this crate shipped before the pages were made lazily, copied verbatim as the REFERENCE:
/// the wire's page boundaries are the daemon's contract with every client reassembling them, and the
/// lazy pager must draw exactly the lines this one drew.
fn eager_pages<T: serde::Serialize>(rows: Vec<T>, ceiling_bytes: usize) -> Vec<Vec<T>> {
    const PAGE_ENVELOPE_BYTES: usize = 256;
    let mut pages: Vec<Vec<T>> = Vec::new();
    let mut page: Vec<T> = Vec::new();
    let mut bytes = PAGE_ENVELOPE_BYTES;
    for row in rows {
        let n = serde_json::to_vec(&row).unwrap().len() + 1;
        if !page.is_empty() && bytes + n > ceiling_bytes {
            pages.push(std::mem::take(&mut page));
            bytes = PAGE_ENVELOPE_BYTES;
        }
        bytes += n;
        page.push(row);
    }
    if !page.is_empty() {
        pages.push(page);
    }
    pages
}

/// **The lazy pager draws the eager splitter's boundaries**, row for row, over rows of every size
/// (a symbol of 0 to 40 bytes makes the JSON size of a quote vary) and ceilings from smaller than one
/// row to larger than the whole answer.
#[test]
fn the_lazy_pager_draws_the_eager_splits_boundaries() {
    let quotes: Vec<TickQuote> = (0..700)
        .map(|i: i64| TickQuote {
            timestamp: i,
            local_timestamp: i * 3,
            bid: 1.0 + (i as f64) * 0.013,
            ask: 1.5 + (i as f64) * 0.017,
            bid_size: 3.0,
            ask_size: 4.0,
            symbol: "S".repeat(usize::try_from(i * 7 % 41).unwrap()).into(),
        })
        .collect();
    for ceiling in [0, 1, 255, 256, 300, 400, 1_000, 4_096, 20_000, 1_000_000] {
        let lazy: Vec<Vec<TickQuote>> = pages_of(quotes.clone(), ceiling).collect();
        let eager = eager_pages(quotes.clone(), ceiling);
        assert_eq!(lazy.len(), eager.len(), "ceiling {ceiling}: the page COUNT differs");
        for (n, (l, e)) in lazy.iter().zip(&eager).enumerate() {
            assert_eq!(l, e, "ceiling {ceiling}: page {n} differs");
        }
    }
    // The same through the typed wrapper the daemon pulls: one `FetchRows` per page, same boundaries.
    let eager = eager_pages(quotes.clone(), 4_096);
    let wrapped: Vec<FetchRows> = FetchRows::Quotes(quotes).into_pages(4_096).collect();
    assert_eq!(wrapped.len(), eager.len());
    for (w, e) in wrapped.into_iter().zip(eager) {
        assert_eq!(w, FetchRows::Quotes(e));
    }
}

thread_local! {
    /// How many times a [`Counted`] row has been serialized on this thread.
    static SERIALIZED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A row whose serialization counts itself, so a test can see how much of an answer the pager has
/// looked at.
#[derive(Debug, PartialEq)]
struct Counted(u32);

impl serde::Serialize for Counted {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        SERIALIZED.with(|c| c.set(c.get() + 1));
        s.serialize_u32(self.0)
    }
}

/// **A page is made when it is pulled, not before.** The eager split looked at (and moved) every row of
/// the answer before the first page was written, which is what doubled the daemon's peak for a large
/// answer. Here pulling the first page measures that page's rows plus the one row that did not fit
/// (it opens the next page), and nothing else.
#[test]
fn pages_are_made_one_at_a_time_not_up_front() {
    // Each row is four JSON digits plus a comma: 5 bytes. The envelope is 256, so a ceiling of 306
    // holds exactly ten rows, and the eleventh is the one that does not fit.
    let rows: Vec<Counted> = (1_000..1_100).map(Counted).collect();
    SERIALIZED.with(|c| c.set(0));
    let mut pages = pages_of(rows, 256 + 50);
    assert_eq!(SERIALIZED.with(std::cell::Cell::get), 0, "building the pager looks at no row");

    let first = pages.next().expect("a first page");
    assert_eq!(first.len(), 10);
    assert_eq!(
        SERIALIZED.with(std::cell::Cell::get),
        11,
        "the first page costs its ten rows and the one that did not fit, not the whole answer"
    );
    let second = pages.next().expect("a second page");
    assert_eq!((second[0].0, second.len()), (1_010, 10), "the carried row opens the next page");
    assert_eq!(
        SERIALIZED.with(std::cell::Cell::get),
        21,
        "the carried row is not measured twice: the second page adds ten rows"
    );
    assert_eq!(pages.count(), 8, "the other eighty rows are eight more pages");
}

/// The memory arithmetic of `deploy/vike-gatewayhub.service`'s `MemoryMax=` comment is made of these
/// sizes: a fetch answer is held whole, so a row's size times the rows of the largest window is the
/// buffer. Measured here (the test writes all four to its output) and pinned for the ones the unit's
/// figures are built on.
#[cfg(target_pointer_width = "64")]
#[test]
fn the_row_sizes_the_unit_memory_arithmetic_uses() {
    println!(
        "size_of: Bar {} B, TickQuote {} B, FundingRatePoint {} B, Instrument {} B",
        size_of::<Bar>(),
        size_of::<TickQuote>(),
        size_of::<FundingRatePoint>(),
        size_of::<vike_model::Instrument>()
    );
    assert_eq!(
        size_of::<Bar>(),
        56,
        "deploy/vike-gatewayhub.service sizes MemoryMax from 56 B per bar (counted as 120): re-derive it \
         if a Bar changes"
    );
    // ts, rate, premium and the venue's mark (`FundingRatePoint::mark`).
    assert_eq!(size_of::<FundingRatePoint>(), 48);
    // A quote is its struct alone: its symbol is an interned `vike_marketdata::Symbol`, one pointer.
    assert_eq!(size_of::<TickQuote>(), 56);
}

/// A payload above the page ceiling splits and reassembles identically (drift register R9), through the
/// real `FetchRows` page type and the assembler the client uses.
#[test]
fn a_payload_above_the_ceiling_reassembles_identically() {
    let rows: Vec<TickQuote> = (0..2_000)
        .map(|i| TickQuote {
            timestamp: i,
            local_timestamp: i + 1,
            bid: 1.0 + (i as f64) * 0.1,
            ask: 1.5 + (i as f64) * 0.1,
            bid_size: 3.0,
            ask_size: 4.0,
            symbol: "EURUSD".into(),
        })
        .collect();
    let pages: Vec<FetchRows> = FetchRows::Quotes(rows.clone()).into_pages(8 * 1024).collect();
    assert!(pages.len() > 4);
    let mut asm = FetchAssembler::new(9);
    for (n, page) in pages.into_iter().enumerate() {
        asm.push(9, u32::try_from(n).unwrap(), page).unwrap();
    }
    let (p, r) = (asm.pages(), asm.rows() as u64);
    assert_eq!(asm.finish_quotes(p, r).unwrap(), rows);
}

#[test]
fn the_assembler_refuses_a_lost_page_a_foreign_page_a_kind_change_and_a_short_total() {
    let page = |n: i64| FetchRows::Bars(vec![flat_bar_unit_volume(n, 1.0)]);
    let mut asm = FetchAssembler::new(1);
    asm.push(1, 0, page(0)).unwrap();
    assert!(asm.push(1, 2, page(2)).unwrap_err().contains("lost or repeated"));
    assert!(asm.push(1, 0, page(0)).unwrap_err().contains("lost or repeated"));
    assert!(asm.push(2, 1, page(1)).unwrap_err().contains("one fetch at a time"));
    assert!(asm.push(1, 1, FetchRows::Quotes(vec![])).unwrap_err().contains("Quotes"));
    asm.push(1, 1, page(1)).unwrap();
    assert!(
        FetchAssembler::new(1).finish_bars(1, 1).is_err(),
        "no page arrived but the server said one did"
    );
    let (p, r) = (asm.pages(), asm.rows() as u64);
    assert_eq!((p, r), (2, 2));
    assert!(
        asm.finish_bars(2, 3).unwrap_err().contains("lost on the way"),
        "a short total is an error"
    );
}

#[test]
fn zero_pages_is_a_legitimate_empty_result_and_only_when_the_server_said_so() {
    assert_eq!(FetchAssembler::new(5).finish_bars(0, 0).unwrap(), Vec::<Bar>::new());
    assert!(FetchAssembler::new(5).finish_instruments(0, 1).is_err());
}

// ---- Client timing functions ---------------------------------------------------------------------

#[test]
fn a_stated_heartbeat_is_clamped_into_the_protocol_range() {
    assert_eq!(stated_heartbeat(0), GATEWAY_STREAM_HEARTBEAT_MIN);
    assert_eq!(stated_heartbeat(15_000), GATEWAY_STREAM_HEARTBEAT);
    assert_eq!(stated_heartbeat(86_400_000), GATEWAY_STREAM_HEARTBEAT_MAX);
}

#[test]
fn the_stream_deadline_follows_the_stated_period_over_the_floor() {
    assert_eq!(
        stream_deadline(GATEWAY_STREAM_READ_FLOOR, GATEWAY_STREAM_HEARTBEAT),
        GATEWAY_STREAM_READ_FLOOR
    );
    assert_eq!(
        stream_deadline(GATEWAY_STREAM_READ_FLOOR, Duration::from_secs(60)),
        Duration::from_secs(180)
    );
    assert_eq!(
        stream_deadline(GATEWAY_STREAM_READ_FLOOR, Duration::from_secs(1)),
        GATEWAY_STREAM_READ_FLOOR
    );
}

// ---- Features and the options focus cap ------------------------------------------------------------

/// `KNOWN_FEATURES` is complete against `proto/features.rs`: every `pub const FEATURE_GATEWAY_*` (and
/// `FEATURE_GATEWAY_*`, the spelling the P4.3 renames gave two of them), the plane sentinel and the two words
/// this wire shares from `vike_hub_protocol::features` are in it (the prefixes `market_data_venue=` /
/// `credentialed_data_venue=` are not capabilities).
#[test]
fn every_fixed_feature_is_known() {
    use vike_hub_protocol::features::{
        FEATURE_DAEMON_STATUS, FEATURE_GATEWAY_STATUS, FEATURE_WIRE_MSGPACK,
    };
    let src = include_str!("proto/features.rs");
    let mut declared = vec![
        "gatewayhub".to_string(),
        FEATURE_GATEWAY_STATUS.to_string(),
        FEATURE_DAEMON_STATUS.to_string(),
        FEATURE_WIRE_MSGPACK.to_string(),
    ];
    for line in src.lines() {
        let Some(rest) = line
            .strip_prefix("pub const FEATURE_GATEWAY_")
            .or_else(|| line.strip_prefix("pub const FEATURE_GATEWAY_"))
        else {
            continue;
        };
        let Some(i) = rest.find("&str = \"") else { continue };
        let value = &rest[i + "&str = \"".len()..];
        declared.push(value[..value.find('"').unwrap()].to_string());
    }
    // The DATA vocabulary and the TRADE vocabulary are two lists (the daemon's own test holds a full
    // data build equal to the first); together they are every `FEATURE_GATEWAY_*` constant.
    let mut known: Vec<String> = KNOWN_FEATURES
        .iter()
        .chain(KNOWN_TRADE_FEATURES.iter())
        .map(|s| (*s).to_string())
        .collect();
    known.sort();
    declared.sort();
    assert_eq!(
        known, declared,
        "KNOWN_FEATURES + KNOWN_TRADE_FEATURES and the FEATURE_GATEWAY_* constants disagree"
    );
    let mut unique = known.clone();
    unique.dedup();
    assert_eq!(unique.len(), known.len(), "a feature string is listed twice");
}

#[test]
fn an_options_feed_spec_names_something_within_its_cap() {
    let names = |n: usize| (0..n).map(|i| format!("n{i}")).collect::<Vec<_>>();
    assert!(OptionsFeedSpec::MarkPrice { indexes: names(3) }.refusal().is_none());
    assert!(
        OptionsFeedSpec::Ticker { instruments: names(GATEWAY_OPTIONS_MAX_INSTRUMENTS) }
            .refusal()
            .is_none()
    );
    let empty = OptionsFeedSpec::MarkPrice { indexes: vec![] }.refusal().unwrap();
    assert!(empty.contains("at least one"), "{empty}");
    let big = OptionsFeedSpec::MarkPrice { indexes: names(GATEWAY_OPTIONS_MAX_INDEXES + 1) }
        .refusal()
        .unwrap();
    assert!(big.contains("at most"), "{big}");
    let big = OptionsFeedSpec::Ticker { instruments: names(GATEWAY_OPTIONS_MAX_INSTRUMENTS + 1) }
        .refusal()
        .unwrap();
    assert!(big.contains(&GATEWAY_OPTIONS_MAX_INSTRUMENTS.to_string()), "{big}");
    let blank = OptionsFeedSpec::Ticker { instruments: vec!["BTC-1".into(), "  ".into()] }
        .refusal()
        .unwrap();
    assert!(blank.contains("BLANK"), "{blank}");
}

/// A name is spliced into a venue channel string (`markprice.options.<index>`,
/// `ticker.<instrument>.100ms`), so `refusal` bounds its length and its bytes: a name that is a
/// paragraph, or carries a dot, a space, a slash, a comma or a control byte, cannot reach a channel.
#[test]
fn an_options_feed_name_is_a_short_channel_safe_word() {
    for ok in ["btc_usd", "sol_usdc", "BTC-27JUL26-58000-C", "BTC_USDC-27JUL26-58000-C", "a", "9"] {
        assert!(
            OptionsFeedSpec::MarkPrice { indexes: vec![ok.to_string()] }.refusal().is_none(),
            "{ok}"
        );
        assert!(
            OptionsFeedSpec::Ticker { instruments: vec![ok.to_string()] }.refusal().is_none(),
            "{ok}"
        );
    }
    let at_bound = "x".repeat(GATEWAY_OPTIONS_MAX_NAME_BYTES);
    assert!(OptionsFeedSpec::Ticker { instruments: vec![at_bound] }.refusal().is_none());
    let over = "x".repeat(GATEWAY_OPTIONS_MAX_NAME_BYTES + 1);
    let text = OptionsFeedSpec::Ticker { instruments: vec!["BTC-1".into(), over] }
        .refusal()
        .expect("a name over the bound is refused");
    assert!(text.contains(&GATEWAY_OPTIONS_MAX_NAME_BYTES.to_string()), "{text}");
    for bad in [
        "btc_usd.raw",
        "btc usd",
        "btc/usd",
        "btc_usd,eth_usd",
        "btc_usd\n",
        "btc\u{0}usd",
        "btc_usd*",
        "ürün",
    ] {
        let text = OptionsFeedSpec::MarkPrice { indexes: vec![bad.to_string()] }
            .refusal()
            .unwrap_or_else(|| panic!("{bad:?} was accepted"));
        assert!(text.contains("[A-Za-z0-9_-]"), "{text}");
        assert!(
            OptionsFeedSpec::Ticker { instruments: vec!["BTC-1".into(), bad.to_string()] }
                .refusal()
                .is_some(),
            "{bad:?}"
        );
    }
}

/// **The asked leverage is ADDITIVE on the wire** (decision 0182): a start from a tradehub that predates
/// `account_leverage` decodes with `None` (a newer daemon then does exactly what it always did), a start
/// carrying it round-trips, and a frame with a key this build does not know still decodes (an older
/// daemon ignores `account_leverage`, answers no `leverage_cap`, and the tradehub stays at 1x).
#[test]
fn an_adapter_start_without_an_asked_leverage_decodes_as_none_and_a_carried_one_round_trips() {
    let old = r#"{"rid":1,"symbol":"BTCUSDT","reconcile_enabled":true,"route_key":"bybit"}"#;
    let start: AdapterStart = serde_json::from_str(old).expect("an old frame still decodes");
    assert_eq!(start.account_leverage, None);

    let newer = r#"{"rid":1,"symbol":"BTCUSDT","reconcile_enabled":true,"route_key":"bybit",
                    "account_leverage":10.0,"a_field_from_the_future":[1,2]}"#;
    let start: AdapterStart = serde_json::from_str(newer).expect("an unknown key is ignored");
    assert_eq!(start.account_leverage, Some(10.0));

    let text = serde_json::to_string(&start).unwrap();
    assert!(text.contains(r#""account_leverage":10.0"#), "{text}");
    assert_eq!(serde_json::from_str::<AdapterStart>(&text).unwrap(), start);

    // It is part of the start's identity: the daemon compares whole starts to decide "the same one".
    let mut other = start.clone();
    other.account_leverage = Some(4.0);
    assert_ne!(other, start);
    other.account_leverage = None;
    assert_ne!(other, start);
}

/// **The confirmed per-symbol leverage is ADDITIVE on the wire, in both directions** (decision 0182's
/// per-symbol twin): a reply from a daemon that predates it decodes with `None` (the node leaves the
/// symbol at the engine's rate, as it always did); `None` is never written, so a reply that confirms
/// nothing carries the old keys only; a carried figure round-trips, alone and inside its frame; and a
/// node that predates the field reads a reply that carries one and ignores the key.
#[test]
fn a_symbol_facts_reply_without_a_leverage_decodes_as_none_and_the_two_halves_interoperate() {
    let old = r#"{"properties":{"tick_size":0.01,"step_size":1.0,"min_qty":1.0,"max_qty":0.0,
                   "min_notional":5.0,"contract_size":0.0,"taker_hold_ms":0},"contract_value":null}"#;
    let facts: SymbolPropertiesWire =
        serde_json::from_str(old).expect("an old reply still decodes");
    assert_eq!(facts.leverage, None);
    let text = serde_json::to_string(&facts).unwrap();
    assert!(!text.contains("leverage"), "a reply that confirms nothing is the old reply: {text}");

    let confirmed = SymbolPropertiesWire { leverage: Some(10.0), ..facts.clone() };
    let text = serde_json::to_string(&confirmed).unwrap();
    assert!(text.contains(r#""leverage":10.0"#), "{text}");
    assert_eq!(serde_json::from_str::<SymbolPropertiesWire>(&text).unwrap(), confirmed);

    // An older NODE: the same struct before the field existed. An unknown key is ignored.
    #[derive(serde::Deserialize)]
    struct BeforeTheField {
        properties: vike_model::SymbolProperties,
        #[serde(default)]
        contract_value: Option<vike_model::ContractValue>,
    }
    let before: BeforeTheField = serde_json::from_str(&text).expect("an old node ignores the key");
    assert_eq!(before.properties, confirmed.properties);
    assert_eq!(before.contract_value, None);

    let frame = TradeDown::SymbolPropertiesReply { rid: 3, properties: Ok(confirmed) };
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(serde_json::from_str::<TradeDown>(&text).unwrap(), frame);
}

/// Decision 0170's wire leg: a `Live` reply from a daemon that predates `contract_value` (it sent
/// the old scalar `contract_size`) still decodes, with the value ABSENT, and a reply that carries
/// the value round-trips it.
#[test]
fn a_live_reply_without_a_contract_value_decodes_as_none_and_a_carried_one_round_trips() {
    let old = r#"{"Running":{"bound_tier":"demo","contract_size":10.0,"reconcile":true}}"#;
    match serde_json::from_str::<AdapterReply>(old).expect("an old frame still decodes") {
        AdapterReply::Running { contract_value, reconcile: recon, .. } => {
            assert_eq!(contract_value, None, "the old scalar is ignored, not read as a value");
            assert!(recon);
        }
        other => panic!("{other:?}"),
    }
    let reply = AdapterReply::Running {
        bound_tier: vike_model::AccountTier::Demo,
        grid: None,
        contract_value: Some(vike_model::ContractValue::inverse(1.0)),
        margin_mode: None,
        leg_grids: Vec::new(),
        reconcile: false,
        leverage_cap: None,
        account_currency: None,
        account_currency_assumed: false,
        native_time_release: false,
        broker_code_len: 0,
    };
    let text = serde_json::to_string(&reply).unwrap();
    assert!(text.contains(r#""contract_value":{"kind":"inverse","per_unit":1.0}"#), "{text}");
    assert!(!text.contains("account_currency"), "an absent currency is not written: {text}");
    assert_eq!(serde_json::from_str::<AdapterReply>(&text).unwrap(), reply);
}

/// **The quote currency, its rate and the account's currency are ADDITIVE on the wire, in both
/// directions** (decision 0183): an old reply decodes with none of them (the node reads the symbol as
/// quoted in the account's own currency, which an old daemon's fence guarantees); none is written when
/// absent, so a reply that carries nothing is the old reply; a foreign-quoted answer round-trips with
/// the rate beside the currency; `TradeUp::SymbolProperties::quoted` is absent while false (a frame a node
/// that does not convert sends is the old frame) and an old frame decodes as not quoted; an old node
/// ignores every new key; and the account's currency rides `Live`.
#[test]
fn the_quote_rate_account_currency_and_quoted_ask_are_additive_on_the_wire() {
    let old = r#"{"properties":{"tick_size":0.00001,"step_size":1.0,"min_qty":1.0,"max_qty":0.0,
                   "min_notional":0.0,"contract_size":0.0,"taker_hold_ms":0},"contract_value":null}"#;
    let facts: SymbolPropertiesWire =
        serde_json::from_str(old).expect("an old reply still decodes");
    assert_eq!((&facts.quote_currency, facts.quote_rate, facts.rate_as_of_ms), (&None, None, None));
    let text = serde_json::to_string(&facts).unwrap();
    for key in [
        "quote_currency",
        "quote_rate",
        "rate_as_of_ms",
        "account_currency",
        "margin_rate",
        "symbol",
    ] {
        assert!(!text.contains(key), "{key} is not written when absent: {text}");
    }
    // The symbol the facts are FOR (polymarket's market name resolved to its token id) is additive the same way.
    assert_eq!(facts.symbol, None, "an older daemon names no symbol");
    let named = SymbolPropertiesWire { symbol: Some("7132104567".to_string()), ..facts.clone() };
    let text = serde_json::to_string(&named).unwrap();
    assert!(text.contains(r#""symbol":"7132104567""#), "{text}");
    assert_eq!(serde_json::from_str::<SymbolPropertiesWire>(&text).unwrap(), named);

    let quoted = SymbolPropertiesWire {
        quote_currency: vike_model::Asset::from_word("GBP"),
        quote_rate: Some(1.35),
        rate_as_of_ms: Some(1_700_000_000_000),
        ..facts.clone()
    };
    let text = serde_json::to_string(&quoted).unwrap();
    assert!(
        text.contains(r#""quote_currency":"GBP""#) && text.contains(r#""quote_rate":1.35"#),
        "{text}"
    );
    assert_eq!(serde_json::from_str::<SymbolPropertiesWire>(&text).unwrap(), quoted);
    // The venue's own margin rate (IG's `marginFactor`) is additive the same way: written when stated, read back.
    let margined = SymbolPropertiesWire { margin_rate: Some(0.0333), ..facts.clone() };
    let text = serde_json::to_string(&margined).unwrap();
    assert!(text.contains(r#""margin_rate":0.0333"#), "{text}");
    assert_eq!(serde_json::from_str::<SymbolPropertiesWire>(&text).unwrap(), margined);
    let frame = TradeDown::SymbolPropertiesReply { rid: 4, properties: Ok(quoted.clone()) };
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(serde_json::from_str::<TradeDown>(&text).unwrap(), frame);

    // The ask: absent while false, read as false when absent, round-tripped when true.
    let plain = TradeUp::SymbolProperties {
        rid: 5,
        symbol: "EURGBP".into(),
        probe: true,
        quoted: false,
        forget: false,
        modes: false,
    };
    let text = serde_json::to_string(&plain).unwrap();
    assert!(!text.contains("quoted"), "a node that does not convert sends the old frame: {text}");
    assert!(!text.contains("forget"), "nor does one that forgets nothing: {text}");
    assert!(
        !text.contains("modes"),
        "a node that books no margin mode sends the old frame: {text}"
    );
    assert_eq!(serde_json::from_str::<TradeUp>(&text).unwrap(), plain);
    let asking = TradeUp::SymbolProperties {
        rid: 6,
        symbol: "EURGBP".into(),
        probe: false,
        quoted: true,
        forget: false,
        modes: true,
    };
    let text = serde_json::to_string(&asking).unwrap();
    assert!(text.contains(r#""quoted":true"#), "{text}");
    assert!(text.contains(r#""modes":true"#), "{text}");
    assert_eq!(serde_json::from_str::<TradeUp>(&text).unwrap(), asking);
    // The pre-field frame (`fixtures/gatewayhub_wire`'s) reads back with `modes` false.
    assert_eq!(
        serde_json::from_str::<TradeUp>(r#"{"SymbolProperties":{"rid":8,"symbol":"SOLUSDT.P"}}"#)
            .unwrap(),
        TradeUp::SymbolProperties {
            rid: 8,
            symbol: "SOLUSDT.P".into(),
            probe: false,
            quoted: false,
            forget: false,
            modes: false
        }
    );

    // The margin mode a symbol is held in rides the facts, and is written only when it is not cross.
    let isolated = SymbolPropertiesWire {
        margin_mode: Some(vike_model::MarginMode::Isolated),
        ..facts.clone()
    };
    let text = serde_json::to_string(&isolated).unwrap();
    assert!(text.contains(r#""margin_mode":"Isolated""#), "{text}");
    assert_eq!(serde_json::from_str::<SymbolPropertiesWire>(&text).unwrap(), isolated);
    assert!(!serde_json::to_string(&facts).unwrap().contains("margin_mode"));

    // The forget (decision 0205): the key travels when true, and a frame from before it reads as no forget.
    let forgetting = TradeUp::SymbolProperties {
        rid: 7,
        symbol: "ETHUSDT.P".into(),
        probe: true,
        quoted: false,
        forget: true,
        modes: false,
    };
    let text = serde_json::to_string(&forgetting).unwrap();
    assert!(text.contains(r#""forget":true"#) && text.contains(r#""probe":true"#), "{text}");
    assert_eq!(serde_json::from_str::<TradeUp>(&text).unwrap(), forgetting);
    let old = r#"{"SymbolProperties":{"rid":8,"symbol":"ETHUSDT.P","probe":true}}"#;
    assert!(
        matches!(
            serde_json::from_str::<TradeUp>(old).unwrap(),
            TradeUp::SymbolProperties { forget: false, probe: true, .. }
        ),
        "a frame from before the key forgets nothing"
    );

    // The account's currency rides `Live`, and an older Live decodes without it.
    let reply = AdapterReply::Running {
        bound_tier: vike_model::AccountTier::Demo,
        grid: None,
        contract_value: None,
        margin_mode: None,
        leg_grids: Vec::new(),
        reconcile: true,
        leverage_cap: None,
        account_currency: vike_model::Asset::from_word("USD"),
        account_currency_assumed: false,
        native_time_release: false,
        broker_code_len: 0,
    };
    let text = serde_json::to_string(&reply).unwrap();
    assert!(text.contains(r#""account_currency":"USD""#), "{text}");
    assert!(
        !text.contains("assumed"),
        "a currency the venue stated carries no assumption flag at all: {text}"
    );
    assert_eq!(serde_json::from_str::<AdapterReply>(&text).unwrap(), reply);
    match serde_json::from_str::<AdapterReply>(
        r#"{"Running":{"bound_tier":"demo","reconcile":true}}"#,
    )
    .unwrap()
    {
        AdapterReply::Running {
            account_currency: account_ccy,
            account_currency_assumed: account_currency_assumed_value,
            ..
        } => {
            assert_eq!(account_ccy, None);
            assert!(!account_currency_assumed_value, "an older Live assumes nothing");
        }
        other => panic!("{other:?}"),
    }
}

/// **An ASSUMED account currency is marked on the wire** (FXCM, owner ruling 2026-10-19: the API's word, else
/// USD, never silently): the flag rides `Live` beside the currency, round-trips, and is absent while false.
#[test]
fn an_assumed_account_currency_is_marked_on_the_wire() {
    let assumed = AdapterReply::Running {
        bound_tier: vike_model::AccountTier::Demo,
        grid: None,
        contract_value: None,
        margin_mode: None,
        leg_grids: Vec::new(),
        reconcile: true,
        leverage_cap: None,
        account_currency: vike_model::Asset::from_word("USD"),
        account_currency_assumed: true,
        native_time_release: false,
        broker_code_len: 0,
    };
    let text = serde_json::to_string(&assumed).unwrap();
    assert!(
        text.contains(r#""account_currency":"USD""#)
            && text.contains(r#""account_currency_assumed":true"#),
        "{text}"
    );
    assert_eq!(serde_json::from_str::<AdapterReply>(&text).unwrap(), assumed);
    // A reply that assumes nothing differs from the assumed one in exactly that key.
    let stated = text.replace(r#","account_currency_assumed":true"#, "");
    match serde_json::from_str::<AdapterReply>(&stated).unwrap() {
        AdapterReply::Running {
            account_currency: account_ccy,
            account_currency_assumed: account_currency_assumed_value,
            ..
        } => {
            assert_eq!(account_ccy, Some(vike_model::Asset::USD));
            assert!(!account_currency_assumed_value);
        }
        other => panic!("{other:?}"),
    }
}

/// **A venue that holds a time-only release itself is said on `Live`, additively** (decision 0267's 2.6): `true`
/// rides the reply and round-trips; `false` is not written, so the reply is the reply before the field, byte for
/// byte; an older daemon's `Live`, which has no such key, reads `false` (the core holds every release).
#[test]
fn a_native_time_release_rides_live_additively() {
    let native = AdapterReply::Running {
        bound_tier: vike_model::AccountTier::Demo,
        grid: None,
        contract_value: None,
        margin_mode: None,
        leg_grids: Vec::new(),
        reconcile: true,
        leverage_cap: None,
        account_currency: vike_model::Asset::from_word("USD"),
        account_currency_assumed: false,
        native_time_release: true,
        broker_code_len: 0,
    };
    let text = serde_json::to_string(&native).unwrap();
    assert!(text.contains(r#""native_time_release":true"#), "{text}");
    assert_eq!(serde_json::from_str::<AdapterReply>(&text).unwrap(), native);
    // `false` writes no key: the bytes are those of the reply without the field.
    let mut plain = native.clone();
    if let AdapterReply::Running { native_time_release, .. } = &mut plain {
        *native_time_release = false;
    }
    let plain_text = serde_json::to_string(&plain).unwrap();
    assert!(!plain_text.contains("native_time_release"), "{plain_text}");
    assert_eq!(plain_text, text.replace(r#","native_time_release":true"#, ""));
    // An older daemon's Live, with no such key, reads `false`.
    match serde_json::from_str::<AdapterReply>(
        r#"{"Running":{"bound_tier":"demo","reconcile":true}}"#,
    )
    .unwrap()
    {
        AdapterReply::Running { native_time_release, .. } => {
            assert!(!native_time_release, "an older Live: the core holds every release");
        }
        other => panic!("{other:?}"),
    }
}

/// **The broker code's LENGTH rides `Live` additively** (decision 0270): a length rides and round-trips; `0` writes
/// no key, so the reply is the reply before the field byte for byte; an older daemon's `Live` reads `0` (the node
/// fits the id shape for no code).
#[test]
fn a_broker_code_length_rides_live_additively() {
    let plain = AdapterReply::Running {
        bound_tier: vike_model::AccountTier::Demo,
        grid: None,
        contract_value: None,
        margin_mode: None,
        leg_grids: Vec::new(),
        reconcile: true,
        leverage_cap: None,
        account_currency: None,
        account_currency_assumed: false,
        native_time_release: false,
        broker_code_len: 0,
    };
    let plain_text = serde_json::to_string(&plain).unwrap();
    assert!(!plain_text.contains("broker_code_len"), "{plain_text}");
    let mut coded = plain.clone();
    if let AdapterReply::Running { broker_code_len, .. } = &mut coded {
        *broker_code_len = 8;
    }
    let text = serde_json::to_string(&coded).unwrap();
    assert_eq!(text, plain_text.replace("}}", r#","broker_code_len":8}}"#));
    assert_eq!(serde_json::from_str::<AdapterReply>(&text).unwrap(), coded);
    match serde_json::from_str::<AdapterReply>(
        r#"{"Running":{"bound_tier":"demo","reconcile":true}}"#,
    )
    .unwrap()
    {
        AdapterReply::Running { broker_code_len, .. } => assert_eq!(broker_code_len, 0),
        other => panic!("{other:?}"),
    }
}

/// **The rate's ledger currency and the start's request to read the account's currency are ADDITIVE on the
/// wire** (decision 0183, IBKR): a start from a node that predates `read_account_currency` decodes as `false` (a newer
/// daemon then reads and spends exactly what it did), `false` is not written (the start is the old start, byte
/// for byte), `true` round-trips and is part of the start's identity; a facts answer states the currency its rate
/// is expressed in (`account_currency`) beside the rate and an old one decodes with none.
#[test]
fn the_start_s_currency_read_and_the_rates_ledger_currency_are_additive_on_the_wire() {
    let old = r#"{"rid":1,"symbol":"AAPL.SMART.USD","reconcile_enabled":true,"route_key":"ibkr"}"#;
    let start: AdapterStart = serde_json::from_str(old).expect("an old frame still decodes");
    assert!(!start.read_account_currency, "a node that predates the field asks nothing");
    let text = serde_json::to_string(&start).unwrap();
    assert!(!text.contains("read_account_currency"), "false is not written: {text}");

    let asking = AdapterStart { read_account_currency: true, ..start.clone() };
    let text = serde_json::to_string(&asking).unwrap();
    assert!(text.contains(r#""read_account_currency":true"#), "{text}");
    assert_eq!(serde_json::from_str::<AdapterStart>(&text).unwrap(), asking);
    let mut same_but_rid = asking.clone();
    same_but_rid.rid = 9;
    assert_ne!(
        AdapterStart { rid: 9, ..start },
        same_but_rid,
        "asking for the currency is part of what makes a start the same start"
    );

    let old = r#"{"properties":{"tick_size":0.01,"step_size":1.0,"min_qty":1.0,"max_qty":0.0,
                   "min_notional":0.0,"contract_size":0.0,"taker_hold_ms":0},"contract_value":null}"#;
    let facts: SymbolPropertiesWire =
        serde_json::from_str(old).expect("an old reply still decodes");
    assert_eq!(facts.account_currency, None);
    let stated = SymbolPropertiesWire {
        quote_currency: vike_model::Asset::from_word("EUR"),
        quote_rate: Some(1.10),
        rate_as_of_ms: Some(1_700_000_000_000),
        account_currency: vike_model::Asset::from_word("USD"),
        ..facts
    };
    let text = serde_json::to_string(&stated).unwrap();
    assert!(text.contains(r#""account_currency":"USD""#), "{text}");
    assert_eq!(serde_json::from_str::<SymbolPropertiesWire>(&text).unwrap(), stated);
    assert!(!text.contains("account_currency_stated"), "an unproven stamp writes no proof: {text}");

    // The PROOF that the venue named that currency (A52) is one more additive key: an old answer decodes as
    // "not proven", `false` is not written (the answer is the old answer, byte for byte), `true` round-trips.
    assert!(!stated.account_currency_stated, "an older daemon proves nothing");
    let proven = SymbolPropertiesWire { account_currency_stated: true, ..stated.clone() };
    let proven_text = serde_json::to_string(&proven).unwrap();
    assert!(proven_text.contains(r#""account_currency_stated":true"#), "{proven_text}");
    assert_eq!(serde_json::from_str::<SymbolPropertiesWire>(&proven_text).unwrap(), proven);
    assert_eq!(
        serde_json::to_string(&SymbolPropertiesWire { account_currency_stated: false, ..proven })
            .unwrap(),
        text,
        "false is not written"
    );
}

/// **A venue path is stated on the status reply only when the venue has one, and every old/new pairing reads**
/// (decision 0112 verdict 3: a pure addition to a REPLY, `#[serde(default, skip_serializing_if)]`, no feature
/// string, no version): a daemon that predates the field sends the committed golden bytes and this reader reads "no
/// report" (never "up"); a reply with no report writes those same bytes; a reply with one decodes under a reader
/// that does not know the key (the struct as v0.1.91 had it) and reads back whole under this one.
#[test]
fn a_status_reply_states_a_venue_path_additively_and_old_and_new_peers_read_each_other() {
    // What a v0.1.91 daemon sends: `fixtures/gatewayhub_wire/v1_trade_down.jsonl`'s `TradeStatusIs` line.
    let golden = r#"{"TradeStatusIs":{"rid":7,"status":{"adapter_up":true,"last_sequence":44,"ring_floor":5,"commands_received":9}}}"#;
    let TradeDown::TradeStatusIs { rid, status } =
        serde_json::from_str(golden).expect("an old daemon's reply decodes")
    else {
        panic!("the golden is a TradeStatusIs")
    };
    assert_eq!(
        (rid, status.adapter_up, status.venue_link.clone()),
        (7, true, None),
        "absent is no report"
    );
    assert_eq!(
        serde_json::to_string(&TradeDown::TradeStatusIs { rid, status: status.clone() }).unwrap(),
        golden,
        "a reply with no report is byte-identical to the one the old daemon wrote"
    );

    let stated = TradeStatusReport {
        venue_link: Some(VenueLinkWire {
            up: false,
            why: "JForex session disconnected".to_string(),
            failed_restarts: 2,
            retry_in_ms: 20_000,
            effect: String::new(),
            why_says: None,
            effect_says: None,
        }),
        ..status
    };
    let text =
        serde_json::to_string(&TradeDown::TradeStatusIs { rid, status: stated.clone() }).unwrap();
    assert!(
        text.contains(r#""venue_link":{"up":false,"why":"JForex session disconnected""#),
        "{text}"
    );
    let TradeDown::TradeStatusIs { status: back, .. } = serde_json::from_str(&text).unwrap() else {
        panic!("a TradeStatusIs")
    };
    assert_eq!(back, stated, "a new daemon's reply reads back whole");

    // The v0.1.91 reader: this struct before the field. Serde ignores the key it does not know.
    #[derive(serde::Deserialize)]
    struct Before {
        adapter_up: bool,
        last_sequence: u64,
        ring_floor: u64,
        commands_received: u64,
    }
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let old: Before = serde_json::from_value(value["TradeStatusIs"]["status"].clone())
        .expect("an old reader decodes a new daemon's reply");
    assert_eq!(
        (old.adapter_up, old.last_sequence, old.ring_floor, old.commands_received),
        (true, 44, 5, 9)
    );

    // A path that works is stated as such, which is not the same as no report.
    let up = TradeStatusReport {
        venue_link: Some(VenueLinkWire::working()),
        ..TradeStatusReport::default()
    };
    let text = serde_json::to_string(&up).unwrap();
    assert!(text.contains(r#""venue_link":{"up":true}"#), "{text}");
    assert_ne!(
        serde_json::from_str::<TradeStatusReport>(&text).unwrap(),
        TradeStatusReport::default()
    );
}

/// **The status reply states the daemon's foreign-id count additively, and every old/new pairing reads** (decision
/// 0112 verdict 3, as `venue_link`): the committed golden of a daemon that predates the field reads "not stated"
/// (never zero) and a reply without it writes those same bytes; a reply with it carries the number, reads back whole
/// in either codec, and decodes under a reader that does not know the key (the struct before the field).
#[test]
fn a_status_reply_states_foreign_ids_additively_and_old_and_new_peers_read_each_other() {
    // `fixtures/gatewayhub_wire/v1_trade_down.jsonl`'s `TradeStatusIs` line without the field.
    let golden = r#"{"TradeStatusIs":{"rid":7,"status":{"adapter_up":true,"last_sequence":44,"ring_floor":5,"commands_received":9}}}"#;
    let TradeDown::TradeStatusIs { rid, status } =
        serde_json::from_str(golden).expect("an old daemon's reply decodes")
    else {
        panic!("the golden is a TradeStatusIs")
    };
    assert_eq!(status.foreign_ids, None, "absent is not stated, never zero");
    assert_eq!(
        serde_json::to_string(&TradeDown::TradeStatusIs { rid, status: status.clone() }).unwrap(),
        golden,
        "a reply without the count is byte-identical to the old daemon's"
    );

    let stated = TradeStatusReport { foreign_ids: Some(3), ..status };
    let frame = TradeDown::TradeStatusIs { rid, status: stated.clone() };
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(
        text,
        r#"{"TradeStatusIs":{"rid":7,"status":{"adapter_up":true,"last_sequence":44,"ring_floor":5,"commands_received":9,"foreign_ids":3}}}"#,
        "the count follows the fields it extends, as a number"
    );
    let TradeDown::TradeStatusIs { status: back, .. } = serde_json::from_str(&text).unwrap() else {
        panic!("a TradeStatusIs")
    };
    assert_eq!(back, stated, "a new daemon's reply reads back whole");
    let packed = vike_hub_protocol::frame::encode_frame(
        vike_hub_protocol::frame::BodyCodec::Msgpack,
        &stated,
    )
    .expect("encodes");
    let unpack = vike_hub_protocol::frame::decode_body::<TradeStatusReport>;
    assert_eq!(unpack(&packed[4..]).unwrap(), stated, "msgpack too");

    // The reader before the field: serde ignores the key it does not know, in either codec.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Before {
        adapter_up: bool,
        last_sequence: u64,
        ring_floor: u64,
        commands_received: u64,
    }
    let old = Before { adapter_up: true, last_sequence: 44, ring_floor: 5, commands_received: 9 };
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        serde_json::from_value::<Before>(value["TradeStatusIs"]["status"].clone()).unwrap(),
        old,
        "an old reader decodes a new daemon's reply"
    );
    let unpack_old = vike_hub_protocol::frame::decode_body::<Before>;
    assert_eq!(unpack_old(&packed[4..]).unwrap(), old, "an old msgpack reader too");
}

/// **A venue path's phrases carry their typed twins additively** (decision 0319; the observe spec's §3 row L, the lease
/// first): a path whose bridge says its words by catalog writes each twin after the words, under `why_says` and
/// `effect_says`, pinned here byte for byte in JSON and read back whole from msgpack; a reader from before the twins
/// (the struct as v0.1.102 had it) reads the words and ignores the keys; a path with no twin writes the bytes it always
/// did; a twin this build cannot read leaves the words and never fails the report.
#[test]
fn a_venue_paths_phrases_carry_their_typed_twins_additively() {
    use vike_errors::{ErrorCode, ErrorId, KeptError, ParamValue};
    let twin = |id: u64, words: &str| {
        KeptError::from(ErrorCode::new(ErrorId(id), &[ParamValue::text(words)]).expect("one param"))
    };
    let link = VenueLinkWire {
        up: false,
        why: "JForex session disconnected".to_string(),
        failed_restarts: 2,
        retry_in_ms: 20_000,
        effect: "orders wait".to_string(),
        why_says: Some(twin(7, "JForex session disconnected")),
        effect_says: Some(twin(8, "orders wait")),
    };
    let bare = r#"{"up":false,"why":"JForex session disconnected","failed_restarts":2,"retry_in_ms":20000,"effect":"orders wait""#;
    let text = serde_json::to_string(&link).unwrap();
    assert_eq!(
        text,
        format!(
            r#"{bare},"why_says":{{"id":7,"params":[{{"text":"JForex session disconnected"}}]}},"effect_says":{{"id":8,"params":[{{"text":"orders wait"}}]}}}}"#
        ),
        "the twins follow the words"
    );
    assert_eq!(serde_json::from_str::<VenueLinkWire>(&text).unwrap(), link, "read back whole");
    // A frame is four reserved bytes, then the body.
    let frame =
        vike_hub_protocol::frame::encode_frame(vike_hub_protocol::frame::BodyCodec::Msgpack, &link)
            .expect("encodes");
    let packed = &frame[4..];
    let unpack = vike_hub_protocol::frame::decode_body::<VenueLinkWire>;
    assert_eq!(unpack(packed).unwrap(), link, "msgpack too");

    // The reader from before the twins: serde ignores the keys it does not know, in either codec.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Before {
        up: bool,
        why: String,
        failed_restarts: u32,
        retry_in_ms: u64,
        effect: String,
    }
    let old = Before {
        up: false,
        why: "JForex session disconnected".to_string(),
        failed_restarts: 2,
        retry_in_ms: 20_000,
        effect: "orders wait".to_string(),
    };
    assert_eq!(
        serde_json::from_str::<Before>(&text).unwrap(),
        old,
        "an old reader keeps the words"
    );
    let unpack_old = vike_hub_protocol::frame::decode_body::<Before>;
    assert_eq!(unpack_old(packed).unwrap(), old, "an old msgpack reader too");

    let none = VenueLinkWire { why_says: None, effect_says: None, ..link };
    assert_eq!(
        serde_json::to_string(&none).unwrap(),
        format!("{bare}}}"),
        "no twin: the bytes it always wrote"
    );
    let unreadable = r#"{"up":false,"why":"x","why_says":{"id":"a newer kind"}}"#;
    let read: VenueLinkWire = serde_json::from_str(unreadable).expect("the report still reads");
    assert_eq!((read.why.as_str(), read.why_says), ("x", None), "the words stay");
}

/// **A reconcile reply names the symbols the daemon's client read only when it has a list, and every old/new
/// pairing reads** (decision 0112 verdict 3: a pure addition to a REPLY, `#[serde(default, skip_serializing_if)]`,
/// the capability string `gateway_trade_reconcile_read` only tells a node WHETHER to believe it): a daemon that predates
/// the field sends the committed golden bytes and this reader reads "does not say" (`None`, which is not
/// "read nothing"); a reply that names nothing writes those same bytes; a named list (an empty one included)
/// decodes under a reader that does not know the key and reads back whole under this one.
#[test]
fn a_reconcile_reply_names_what_the_client_read_additively_and_old_and_new_peers_read_each_other() {
    let golden =
        r#"{"ReconcileReply":{"rid":6,"page":0,"more":false,"payload":{"Balance":1234.5}}}"#;
    let TradeDown::ReconcileReply { rid, page, more, payload, read } =
        serde_json::from_str(golden).expect("an old daemon's reply decodes")
    else {
        panic!("the golden is a ReconcileReply")
    };
    assert_eq!(read, None, "absent is `does not say`");
    assert_eq!(
        serde_json::to_string(&TradeDown::ReconcileReply {
            rid,
            page,
            more,
            payload: payload.clone(),
            read: None
        })
        .unwrap(),
        golden,
        "a reply that names nothing is byte-identical to the one the old daemon wrote"
    );

    for named in [vec!["ETHUSDT.P".to_string(), "SOLUSDT.P".to_string()], Vec::new()] {
        let text = serde_json::to_string(&TradeDown::ReconcileReply {
            rid,
            page,
            more,
            payload: payload.clone(),
            read: Some(named.clone()),
        })
        .unwrap();
        let TradeDown::ReconcileReply { read: back, .. } = serde_json::from_str(&text).unwrap()
        else {
            panic!("a ReconcileReply")
        };
        assert_eq!(
            back,
            Some(named),
            "a new daemon's reply reads back whole, an empty list included"
        );

        // The old reader: this variant before the field. Serde ignores the key it does not know.
        #[derive(serde::Deserialize)]
        struct Before {
            rid: u64,
            page: u32,
            more: bool,
        }
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let old: Before = serde_json::from_value(value["ReconcileReply"].clone())
            .expect("an old reader decodes a new daemon's reply");
        assert_eq!((old.rid, old.page, old.more), (6, 0, false));
    }
}

/// **An operator's venue read is two additive frames** (feature `gateway_trade_venue_read`): the request
/// carries only the read's kind, and the reply is the answer OR the sentence for why there is none. Both
/// directions round-trip, and the kind is spelled as the unit variant it is.
#[test]
fn a_venue_read_and_its_reply_round_trip_and_the_kind_is_a_plain_word() {
    use vike_model::{
        VenueRead, VenueReadAllowance, VenueReadBalance, VenueReadKind, VenueReadOpenOrder,
    };
    let ask = TradeUp::VenueRead { rid: 9, kind: VenueReadKind::OpenOrders };
    let text = serde_json::to_string(&ask).unwrap();
    assert_eq!(text, r#"{"VenueRead":{"rid":9,"kind":"OpenOrders"}}"#);
    assert_eq!(serde_json::from_str::<TradeUp>(&text).unwrap(), ask);

    let balance = VenueRead::Balance(VenueReadBalance {
        asset: "pUSD".into(),
        balance: 20.0,
        allowances: vec![VenueReadAllowance {
            spender: "0xE111180000d2663C0091e4f400237545B87B996B".into(),
            name: "CTF exchange".into(),
            amount: 0.0,
            unlimited: true,
        }],
        other_assets: Vec::new(),
    });
    let orders = VenueRead::OpenOrders {
        orders: vec![VenueReadOpenOrder {
            venue_order_id: "0xabc".into(),
            order_client_id: None,
            symbol: "6710259892".into(),
            side: 1,
            price: Some(0.2),
            trigger_price: None,
            order_type: None,
            qty: 5.0,
            filled_qty: 0.0,
            status: vike_model::OrderStatus::Accepted,
            timestamp_ms: 1_700_000_000_000,
        }],
        truncated: false,
    };
    let positions = VenueRead::Positions {
        positions: vec![vike_model::VenueReadPosition {
            symbol: "1484".into(),
            title: "Solana Up or Down".into(),
            outcome: "Down".into(),
            qty: 11.11,
            average_price: Some(0.2099),
            price: None,
            value: Some(0.0),
            redeemable: true,
        }],
        truncated: false,
    };
    for answer in
        [Ok(balance), Ok(orders), Ok(positions), Err("not offered by binance: no read".to_string())]
    {
        let frame = TradeDown::VenueReadReply { rid: 9, answer, refusal_id: None };
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(serde_json::from_str::<TradeDown>(&text).unwrap(), frame, "{text}");
    }
}

/// **The third kind is a NEW NAME on an existing frame, which is why it owes its own feature string.**
/// The request's bytes for the older kinds did not move, and the new kind is the bare word `Positions`,
/// which a daemon built before it cannot decode (an unknown variant): that daemon ends the lease on the
/// frame, so `gateway_trade_venue_positions` is its own capability, advertised by the same build that decodes
/// the name, and `gateway_trade_venue_read` does not imply it.
#[test]
fn the_positions_kind_is_a_new_name_with_its_own_capability_string() {
    use vike_model::VenueReadKind;
    assert_eq!(
        serde_json::to_string(&TradeUp::VenueRead { rid: 12, kind: VenueReadKind::Positions })
            .unwrap(),
        r#"{"VenueRead":{"rid":12,"kind":"Positions"}}"#
    );
    assert_eq!(FEATURE_GATEWAY_TRADE_VENUE_POSITIONS, "gateway_trade_venue_positions");
    assert_ne!(FEATURE_GATEWAY_TRADE_VENUE_POSITIONS, FEATURE_GATEWAY_TRADE_VENUE_READ);
    assert!(KNOWN_TRADE_FEATURES.contains(&FEATURE_GATEWAY_TRADE_VENUE_POSITIONS));
    assert!(KNOWN_TRADE_FEATURES.contains(&FEATURE_GATEWAY_TRADE_VENUE_READ));
}

/// **The three refusal ids are additive** (decision 0112; `SymbolPropertiesRefusal::refusal_id`, `FetchFailed`'s and
/// `VenueReadReply`'s `refusal_id`): a frame without an id is the bytes it always was (its golden line in
/// `fixtures/gatewayhub_wire/`), an older peer's frame reads `None`, and a frame WITH an id decodes in an older
/// build's mirror that has no such field (an unknown key on a reply is ignored), its text the bare words.
#[test]
fn the_three_refusal_ids_are_additive_and_old_and_new_peers_read_each_other() {
    use vike_utility::errors::{CarriedRefusal, Declared};
    let carried = |id: &str, text: &str| CarriedRefusal::new(Some(id.into()), text.into());

    // W1: the symbol facts' refusal.
    let reason = "binance: no instrument NOPEUSDT in the venue instrument list";
    let plain = SymbolPropertiesRefusal {
        code: SymbolPropertiesRefusalCode::NoInstrument,
        reason: reason.into(),
        refusal_id: None,
    };
    let old = r#"{"SymbolPropertiesReply":{"rid":9,"properties":{"Err":{"code":"NoInstrument","reason":"binance: no instrument NOPEUSDT in the venue instrument list"}}}}"#;
    let frame = TradeDown::SymbolPropertiesReply { rid: 9, properties: Err(plain.clone()) };
    assert_eq!(serde_json::to_string(&frame).unwrap(), old);
    assert_eq!(serde_json::from_str::<TradeDown>(old).unwrap(), frame);
    let with_id = SymbolPropertiesRefusal {
        refusal_id: Some("binance.symbol.no_instrument".into()),
        ..plain
    };
    let new = serde_json::to_string(&with_id).unwrap();
    assert_eq!(
        new,
        r#"{"code":"NoInstrument","reason":"binance: no instrument NOPEUSDT in the venue instrument list","refusal_id":"binance.symbol.no_instrument"}"#
    );
    #[derive(serde::Deserialize)]
    struct RefusalBefore {
        code: SymbolPropertiesRefusalCode,
        reason: String,
    }
    let before: RefusalBefore = serde_json::from_str(&new).unwrap();
    assert_eq!(
        (before.code, before.reason.as_str()),
        (SymbolPropertiesRefusalCode::NoInstrument, reason)
    );
    assert_eq!(with_id.carried(), carried("binance.symbol.no_instrument", reason));

    // W2: a fetch's failure; `SourceError` writes its text alone, the id beside it.
    let old = r#"{"FetchFailed":{"rid":7,"failure":{"Refused":"no such pair"}}}"#;
    let frame = Response::fetch_failed(7, SourceError::Refused("no such pair".into()));
    assert_eq!(serde_json::to_string(&frame).unwrap(), old);
    let Response::FetchFailed { rid, failure, refusal_id } = serde_json::from_str(old).unwrap()
    else {
        panic!("a FetchFailed")
    };
    assert_eq!((rid, failure, refusal_id), (7, SourceError::Refused("no such pair".into()), None));
    let new = serde_json::to_string(&Response::fetch_failed(
        7,
        SourceError::Refused(carried("ig.history.interval_not_served", "no such pair")),
    ))
    .unwrap();
    assert_eq!(
        new,
        r#"{"FetchFailed":{"rid":7,"failure":{"Refused":"no such pair"},"refusal_id":"ig.history.interval_not_served"}}"#
    );
    #[derive(serde::Deserialize)]
    enum ResponseBefore {
        FetchFailed { rid: u64, failure: SourceError },
    }
    let ResponseBefore::FetchFailed { rid, failure } = serde_json::from_str(&new).unwrap();
    assert_eq!((rid, failure.declared_id(), failure.text()), (7, None, "no such pair"));
    let Ok(Response::FetchFailed { failure, refusal_id, .. }) = serde_json::from_str(&new) else {
        panic!("a FetchFailed")
    };
    let back = Response::source_failure(failure, refusal_id);
    assert_eq!(
        back,
        SourceError::Refused(carried("ig.history.interval_not_served", "no such pair"))
    );

    // W3: a venue read's refusal.
    let words = "not offered by binance: its bridge has no account-wide open-orders read";
    let old = r#"{"VenueReadReply":{"rid":11,"answer":{"Err":"not offered by binance: its bridge has no account-wide open-orders read"}}}"#;
    let frame = TradeDown::venue_read_reply(11, Err(words.into()));
    assert_eq!(serde_json::to_string(&frame).unwrap(), old);
    assert_eq!(serde_json::from_str::<TradeDown>(old).unwrap(), frame);
    let new = serde_json::to_string(&TradeDown::venue_read_reply(
        11,
        Err(carried("ibkr.venue_read.account_does_not_arm", "ibkr: no arm")),
    ))
    .unwrap();
    assert_eq!(
        new,
        r#"{"VenueReadReply":{"rid":11,"answer":{"Err":"ibkr: no arm"},"refusal_id":"ibkr.venue_read.account_does_not_arm"}}"#
    );
    #[derive(serde::Deserialize)]
    enum DownBefore {
        VenueReadReply { rid: u64, answer: Result<vike_model::VenueRead, String> },
    }
    let DownBefore::VenueReadReply { rid, answer } = serde_json::from_str(&new).unwrap();
    assert_eq!((rid, answer), (11, Err("ibkr: no arm".to_string())));
}

/// **`ReconcileFailed::outcome` is additive and its words are pinned** (decision 0112): a frame without one is the
/// frame before the field, byte for byte, and reads back as unclassified; each outcome is written as its word, here
/// written out so a rename is a visible edit; a word this build does not know reads as unclassified, never a
/// decode error of the frame.
#[test]
fn the_failure_outcome_words_are_pinned() {
    use vike_utility::errors::FailureOutcome;
    let old = r#"{"ReconcileFailed":{"rid":6,"error":"binance: HTTP 503"}}"#;
    let plain =
        TradeDown::ReconcileFailed { rid: 6, error: "binance: HTTP 503".into(), outcome: None };
    assert_eq!(serde_json::to_string(&plain).unwrap(), old);
    assert_eq!(serde_json::from_str::<TradeDown>(old).unwrap(), plain);
    for (outcome, word) in [
        (FailureOutcome::NotSent, "not_sent"),
        (FailureOutcome::OutcomeUnknown, "outcome_unknown"),
        (FailureOutcome::NotNow, "not_now"),
        (FailureOutcome::Refused, "refused"),
    ] {
        let frame = TradeDown::ReconcileFailed {
            rid: 6,
            error: "binance: HTTP 503".into(),
            outcome: Some(outcome),
        };
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(
            text,
            format!(
                r#"{{"ReconcileFailed":{{"rid":6,"error":"binance: HTTP 503","outcome":"{word}"}}}}"#
            )
        );
        assert_eq!(serde_json::from_str::<TradeDown>(&text).unwrap(), frame);
    }
    let later =
        r#"{"ReconcileFailed":{"rid":6,"error":"binance: HTTP 503","outcome":"a_later_outcome"}}"#;
    assert_eq!(serde_json::from_str::<TradeDown>(later).unwrap(), plain);
}

/// **A grid difference and its record cross both codecs whole** (decision 0337's `grid_changes` class): JSON keeps the
/// words, msgpack carries the tags and the venue as their codes, and each reads back as it was written.
#[test]
fn the_grid_changes_frames_cross_both_codecs_whole() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    let properties =
        vike_model::SymbolProperties { tick_size: 0.5, step_size: 0.001, ..Default::default() };
    let change = GridChange {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        properties,
        status: GridStatus::Listed,
        seen_ms: 1_766_000_000_000,
        cause: GridChangeCause::Reject,
        row: None,
    };
    for frame in [GridChangesDown::Change(Box::new(change)), GridChangesDown::Heartbeat] {
        for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
            let bytes = encode_frame(codec, &frame).expect("encodes");
            assert_eq!(decode_body::<GridChangesDown>(&bytes[4..]).expect("decodes"), frame);
        }
    }
    let up = GridChangesUp::Recorded(GridRecorded {
        venue: vike_model::Venue::Okx,
        symbol: "BTC-USDT-SWAP".into(),
        stamp: 9,
    });
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let bytes = encode_frame(codec, &up).expect("encodes");
        assert_eq!(decode_body::<GridChangesUp>(&bytes[4..]).expect("decodes"), up);
    }
    let json = serde_json::to_string(&GridChangesDown::Heartbeat).expect("encodes");
    assert_eq!(json, "\"Heartbeat\"", "JSON keeps the word");
}

/// ⚠ **Every coded enum of this wire reads each place as the variant written there**: `first_misread_place` finds a
/// `#[serde(alias)]` or a skipped variant that shifts a place (`vike_model::lease_codes`; `vike-model`'s own list is
/// `lease_codes_tests`). A new `lease_coded_enum!` invocation of this crate is added to this list.
///
/// **NOT guarded**: a bare place reads only a unit variant, so a data variant is seen only through the unit variants
/// after it. `AdapterReply` and `ReconcilePayload` have no unit variant: they are listed and checked for nothing. And
/// no data variant with no unit variant after it is seen: `TradeUp` after `Ping`, `TradeDown` after `Pong`.
#[test]
fn every_coded_enum_of_the_wire_reads_each_place_as_the_variant_written_there() {
    use vike_model::lease_codes::first_misread_place;
    macro_rules! agree {
        ($($t:ty),+ $(,)?) => {$(
            assert_eq!(first_misread_place::<$t>(), None, "{}", stringify!($t));
        )+};
    }
    agree!(
        AdapterReply,
        ReconcileKind,
        ReconcilePayload,
        SymbolPropertiesRefusalCode,
        DetachPhase,
        ResolveState,
        TradeBye,
        TradeUp,
        TradeDown,
    );
}

/// The msgpack body of `value`, its magic left off.
fn packed<T: serde::Serialize>(value: &T) -> Vec<u8> {
    use vike_hub_protocol::frame::{BodyCodec, MSGPACK_BODY_MAGIC, encode_frame};
    encode_frame(BodyCodec::Msgpack, value).unwrap()[4 + MSGPACK_BODY_MAGIC.len()..].to_vec()
}

/// `msgpack` (a body without its magic) read as a `T`.
fn unpacked<T: serde::de::DeserializeOwned>(msgpack: &[u8]) -> T {
    use vike_hub_protocol::frame::{MSGPACK_BODY_MAGIC, decode_body};
    decode_body(&[&MSGPACK_BODY_MAGIC[..], msgpack].concat()).unwrap()
}

/// 2026-10-30's day number, 739919 (chrono's `num_days_from_ce`, the datahub wire's), as msgpack writes it.
const DAY_2026_10_30: [u8; 5] = [0xce, 0x00, 0x0b, 0x4a, 0x4f];

/// **A budget row's pool and host cross a msgpack body as codes** (protocol 8): the pool its place (`order` 0, `shared`
/// 1), the host its code (`all` 0, `spot` 1, `perp` 2). A word neither holds (the frozen golden's `live` and `fapi`)
/// crosses as the text it is, the word form a daemon of 7 wrote still reads, and JSON keeps every word.
#[test]
fn a_budget_rows_pool_and_host_cross_msgpack_as_codes() {
    use vike_venues::{BudgetCounter, BudgetScope};
    let row = |host: &str, class: &str| BudgetCounter {
        venue: vike_model::Venue::Binance,
        host: host.into(),
        scope: BudgetScope::Ip,
        class: class.into(),
        used: 10,
        cap: 2400,
        window_ms: 60_000,
        would_throttle: 0,
    };
    let bytes = |host: &[u8], class: &[u8]| {
        [
            &[0x88, 0xa5][..],
            b"venue",
            &[0x01, 0xa4],
            b"host",
            host,
            &[0xa5],
            b"scope",
            &[0x00, 0xa5],
            b"class",
            class,
            &[0xa4],
            b"used",
            &[0x0a, 0xa3],
            b"cap",
            &[0xcd, 0x09, 0x60, 0xa9],
            b"window_ms",
            &[0xcd, 0xea, 0x60, 0xae],
            b"would_throttle",
            &[0x00],
        ]
        .concat()
    };
    let report = |budget| GatewayStatusReport { budget, ..Default::default() };
    let coded = report(vec![row("all", "order"), row("spot", "shared"), row("perp", "shared")]);
    let field = [
        &[0xa6][..],
        b"budget",
        &[0x93],
        &bytes(&[0x00], &[0x00])[..],
        &bytes(&[0x01], &[0x01])[..],
        &bytes(&[0x02], &[0x01])[..],
    ]
    .concat();
    let body = packed(&coded);
    assert!(body.windows(field.len()).any(|at| at == field), "{body:02x?}");
    assert_eq!(unpacked::<GatewayStatusReport>(&body), coded);
    // a daemon of 7 wrote the words
    let worded = [&[0xa6][..], b"budget", &[0x91], &bytes(b"\xa3all", b"\xa5order")[..]].concat();
    let at = body.windows(field.len()).position(|w| w == field).expect("the field");
    let older = [&body[..at], &worded[..], &body[at + field.len()..]].concat();
    assert_eq!(unpacked::<GatewayStatusReport>(&older), report(vec![row("all", "order")]));
    // a word neither vocabulary holds crosses as text
    let frozen = report(vec![row("fapi", "live")]);
    let body = packed(&frozen);
    let field = [&[0xa6][..], b"budget", &[0x91], &bytes(b"\xa4fapi", b"\xa4live")[..]].concat();
    assert!(body.windows(field.len()).any(|at| at == field), "{body:02x?}");
    assert_eq!(unpacked::<GatewayStatusReport>(&body), frozen);
    let json = serde_json::to_string(&coded).unwrap();
    assert!(json.contains(r#""host":"perp","scope":"ip","class":"shared""#), "{json}");
    assert_eq!(serde_json::from_str::<GatewayStatusReport>(&json).unwrap(), coded);
}

/// **A registration's role crosses a msgpack body as its place in `ROLES`** (protocol 8), and the reader gets the
/// role's stored word back (`Role::stored`), which the tradehub reads with `Role::from_stored`. A role's own word (the
/// moved list's) codes too and reads back as the stored word of the same role; a word no role holds crosses as text;
/// the word form a daemon of 7 wrote still reads; JSON keeps the word.
#[test]
fn a_registered_role_crosses_msgpack_as_its_place_in_roles() {
    use vike_hub_protocol::access::{ROLES, Role};
    let registered =
        |role: &str| InviteOutcome::Registered { person: "alice".into(), role: role.into() };
    let bytes = |role: &[u8]| {
        [&[0x81, 0x00, 0x82, 0xa6][..], b"person", &[0xa5], b"alice", &[0xa4], b"role", role]
            .concat()
    };
    for (place, role) in ROLES.into_iter().enumerate() {
        let coded = registered(role.stored());
        assert_eq!(packed(&coded), bytes(&[place as u8]), "{role}");
        assert_eq!(unpacked::<InviteOutcome>(&packed(&coded)), coded);
        assert_eq!(unpacked::<InviteOutcome>(&packed(&registered(role.word()))), coded, "{role}");
    }
    let older = bytes(&[&[0xa7][..], b"observe"].concat());
    assert_eq!(unpacked::<InviteOutcome>(&older), registered(Role::Reader.stored()));
    let nobody = registered("nobody");
    assert_eq!(packed(&nobody), bytes(&[&[0xa6][..], b"nobody"].concat()));
    assert_eq!(unpacked::<InviteOutcome>(&packed(&nobody)), nobody);
    assert_eq!(
        serde_json::to_string(&registered("observe")).unwrap(),
        r#"{"Registered":{"person":"alice","role":"observe"}}"#
    );
}

/// **An option chain's days, source and underlying's kind cross a msgpack body as codes** (protocol 8): a canonical
/// day its number (`vike_model::time::iso_day_code`, the datahub wire's), the source `vike_model::SeriesOrigin::code`, the
/// kind its place (`crypto` 0, `equity` 1), in the request's expiry, an expiries reply and a chain reply. A text no
/// vocabulary holds (`2026-1-5`, `yfinance`) crosses as itself, the word forms a daemon of 7 wrote still read, and JSON
/// keeps every word.
#[test]
fn an_option_chains_days_source_and_kind_cross_msgpack_as_codes() {
    use vike_marketdata::{OptionChain, OptionChainExpiry, OptionUnderlyingKind};
    use vike_model::{SeriesOrigin, Venue};
    let call = |expiry: &str| OptionsCall::Chain {
        underlying: "BTC".into(),
        expiry: expiry.into(),
        strike_window: None,
        r: 0.04,
    };
    let call_bytes = |expiry: &[u8]| {
        [
            &[0x81, 0x02, 0x84, 0xaa][..],
            b"underlying",
            &[0xa3],
            b"BTC",
            &[0xa6],
            b"expiry",
            expiry,
            &[0xad],
            b"strike_window",
            &[0xc0, 0xa1],
            b"r",
            &[0xcb],
            &0.04f64.to_be_bytes()[..],
        ]
        .concat()
    };
    assert_eq!(packed(&call("2026-10-30")), call_bytes(&DAY_2026_10_30));
    assert_eq!(unpacked::<OptionsCall>(&call_bytes(&DAY_2026_10_30)), call("2026-10-30"));
    assert_eq!(unpacked::<OptionsCall>(&call_bytes(b"\xaa2026-10-30")), call("2026-10-30"));
    assert_eq!(packed(&call("2026-1-5")), call_bytes(b"\xa82026-1-5"));
    assert_eq!(unpacked::<OptionsCall>(&packed(&call("2026-1-5"))), call("2026-1-5"));

    let expiry =
        |date: &str| OptionChainExpiry { date: date.into(), dte: 17, label: "30 Oct".into() };
    let expiry_bytes = |date: &[u8]| {
        [
            &[0x83, 0xa4][..],
            b"date",
            date,
            &[0xa3],
            b"dte",
            &[0x11, 0xa5],
            b"label",
            &[0xa6],
            b"30 Oct",
        ]
        .concat()
    };
    let expiries = OptionsReply::Expiries(vec![expiry("2026-10-30")]);
    let expiries_bytes = |date: &[u8]| [&[0x81, 0x01, 0x91][..], &expiry_bytes(date)[..]].concat();
    assert_eq!(packed(&expiries), expiries_bytes(&DAY_2026_10_30));
    assert_eq!(unpacked::<OptionsReply>(&expiries_bytes(&DAY_2026_10_30)), expiries);
    assert_eq!(unpacked::<OptionsReply>(&expiries_bytes(b"\xaa2026-10-30")), expiries);

    let chain = |kind, source: &str, date: &str| {
        OptionsReply::Chain(Box::new(OptionChain {
            underlying: "BTC".into(),
            underlying_kind: kind,
            underlying_price: None,
            expiry: expiry(date),
            asof_ms: 0,
            source: source.into(),
            rows: Vec::new(),
        }))
    };
    let chain_bytes = |kind: &[u8], source: &[u8], date: &[u8]| {
        [
            &[0x81, 0x02, 0x87, 0xaa][..],
            b"underlying",
            &[0xa3],
            b"BTC",
            &[0xaf],
            b"underlying_kind",
            kind,
            &[0xb0],
            b"underlying_price",
            &[0xc0, 0xa6],
            b"expiry",
            &expiry_bytes(date)[..],
            &[0xa7],
            b"asof_ms",
            &[0x00, 0xa6],
            b"source",
            source,
            &[0xa4],
            b"rows",
            &[0x90],
        ]
        .concat()
    };
    let deribit = packed(&u64::from(SeriesOrigin::venue(Venue::Deribit).code()));
    let coded = chain(OptionUnderlyingKind::Crypto, "deribit", "2026-10-30");
    assert_eq!(packed(&coded), chain_bytes(&[0x00], &deribit, &DAY_2026_10_30));
    assert_eq!(unpacked::<OptionsReply>(&packed(&coded)), coded);
    let worded = chain_bytes(b"\xa6crypto", b"\xa7deribit", b"\xaa2026-10-30");
    assert_eq!(unpacked::<OptionsReply>(&worded), coded, "a daemon of 7 wrote the words");
    let other = chain(OptionUnderlyingKind::Equity, "yfinance", "2026-1-5");
    assert_eq!(packed(&other), chain_bytes(&[0x01], b"\xa8yfinance", b"\xa82026-1-5"));
    assert_eq!(unpacked::<OptionsReply>(&packed(&other)), other);
    let json = serde_json::to_string(&coded).unwrap();
    assert!(
        json.contains(r#""underlying_kind":"crypto""#)
            && json.contains(r#""date":"2026-10-30""#)
            && json.contains(r#""source":"deribit""#),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<OptionsReply>(&json).unwrap(), coded);
}
