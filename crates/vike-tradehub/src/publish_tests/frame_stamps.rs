//! What a frame is stamped with beside the projection: key changes, held balances, links, and a NOT RUNNING row's cause.

use super::*;
use crate::publish::projection::frame_snapshot;
use vike_tradehub_client::wire::block_key;

/// A framed snapshot decodes back into a `Response::SnapshotFrame` whose wire matches the direct
/// projection — the "serialize once" bytes are a valid frame.
#[test]
fn frame_snapshot_round_trips_as_a_snapshot_frame() {
    let mut snap =
        CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.sequence = 3;
    let bytes = frame_snapshot(&snap, None, &[], &[], &NodeReadings::default(), BodyCodec::Json);
    let mut cursor = std::io::Cursor::new(bytes.as_slice());
    match read_frame::<_, Response>(&mut cursor).expect("decode frame") {
        Response::SnapshotFrame(w) => {
            assert_eq!(w.sequence, 3);
            // A frame is the projection plus what the publisher reads off the node: the uptime is
            // always stamped, and a publisher never handed a sentinel path says nothing about it.
            assert!(w.uptime_ms.is_some());
            assert_eq!(w.halt_sentinel, None);
            let mut expected = project(&snap, None, &[]);
            expected.uptime_ms = w.uptime_ms;
            assert!(w.published_ms > 0, "a frame says when it was framed");
            expected.published_ms = w.published_ms;
            // A publisher never handed the alert mount's count says none failed.
            expected.alert_deliveries_failed = Some(0);
            assert_eq!(*w, expected);
        }
        other => panic!("expected SnapshotFrame, got {other:?}"),
    }
}

/// The key-changed list is stamped into the frame beside `not_running` (route keys only), and a frame
/// without any carries none.
#[test]
fn frame_snapshot_stamps_the_key_changed_route_keys() {
    let snap = CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    let framed = |keys: &[AccountRef]| match read_frame::<_, Response>(&mut std::io::Cursor::new(
        frame_snapshot(&snap, None, &[], keys, &NodeReadings::default(), BodyCodec::Json).to_vec(),
    ))
    .expect("decode frame")
    {
        Response::SnapshotFrame(w) => w.key_changed,
        other => panic!("expected SnapshotFrame, got {other:?}"),
    };
    assert!(framed(&[]).is_empty());
    assert_eq!(
        framed(&[vike_execution::testing::account_key("binance#ALT")]),
        vec![AccountNamed::from_word("binance#ALT")]
    );
}

/// **A frame lists the accounts whose venue balance the node holds back, for the engines that RUN**: the lease
/// registry's gates report them (`TradeLeaseRegistry::set_balance_held`), the publisher stamps them beside the rest of its
/// own readings, a hold whose engine has no block in the frame is history and not listed, a publisher with no lease
/// registry lists none, and a frame that lists none carries no key (byte-identical to an older node's).
#[test]
fn frame_snapshot_stamps_the_balance_held_of_the_running_accounts_only() {
    use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
    let mut snap =
        CoreSnapshot::empty("oanda", "EURUSD", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Oanda,
        route_key: vike_execution::testing::account_key("oanda"),
        ..Default::default()
    }];
    let source = Arc::new(TradeLeaseRegistry::default());
    let facts = NodeReadings::default();
    assert!(facts.readiness.set(source.clone()).is_ok());
    assert!(facts.link_health.set(source.clone()).is_ok());

    let framed = |facts: &NodeReadings| {
        let bytes = frame_snapshot(&snap, None, &[], &[], facts, BodyCodec::Json);
        let json = String::from_utf8_lossy(&bytes).into_owned();
        match read_frame::<_, Response>(&mut std::io::Cursor::new(bytes.as_slice().to_vec()))
            .expect("decode frame")
        {
            Response::SnapshotFrame(w) => (w.balance_withheld, json),
            other => panic!("expected SnapshotFrame, got {other:?}"),
        }
    };
    let (none, json) = framed(&facts);
    assert!(none.is_empty() && !json.contains("balance_withheld"), "nothing held: no key: {json}");

    use crate::refusals::NoteTradehubBalanceHold;
    use crate::server::symbol_admission::BalanceHoldReason;
    source.set_balance_held(
        vike_execution::testing::account_key("oanda"),
        Some(&NoteTradehubBalanceHold::AssumedUsd.into()),
    );
    source.set_balance_held(
        vike_execution::testing::account_key("fxcm"),
        Some(&BalanceHoldReason::from(NoteTradehubBalanceHold::StatedNotAnchored {
            currency: vike_model::Asset::from_word("EUR").expect("a code"),
        })),
    );
    let (held, json) = framed(&facts);
    assert_eq!(
        held,
        vec![BalanceWithheldWire {
            route_key: "oanda".into(),
            says: Some(NoteTradehubBalanceHold::AssumedUsd.error_code().into()),
        }],
        "fxcm has no engine block in this frame: its hold is not listed; the words travel with their twin"
    );
    assert_eq!(
        held[0].reason_words(vike_errors::HubKey::LOCAL),
        "assumed USD",
        "a screen says the twin's words"
    );
    assert!(json.contains("\"balance_withheld\"") && json.contains("\"says\":{\"id\":"), "{json}");

    // A hold the catalog cannot say (a currency word no `Asset` holds): the gate's words, under the node's own note.
    let words = format!("stated {} not anchored", "Q".repeat(vike_model::Asset::MAX_WORD_LEN + 1));
    source.set_balance_held(
        vike_execution::testing::account_key("oanda"),
        Some(&BalanceHoldReason::from(words.clone())),
    );
    let (held, json) = framed(&facts);
    assert_eq!(
        held,
        vec![BalanceWithheldWire {
            route_key: "oanda".into(),
            says: NoteTradehubBalanceHold::Said { words: words.clone() }
                .checked_error()
                .map(Into::into),
        }]
    );
    assert_eq!(
        held[0].reason_words(vike_errors::HubKey::LOCAL),
        words,
        "a screen says the gate's words"
    );
    assert!(json.contains("\"says\":{\"id\":"), "the words cross as a twin: {json}");

    let (none, _) = framed(&NodeReadings::default());
    assert!(none.is_empty(), "a publisher with no lease registry lists none");
}

/// **A frame lists the venue paths that are down, for the engines that RUN**: the lease worker's poll reports them
/// (`TradeLeaseRegistry::set_venue_link_down`), the publisher stamps them beside `balance_withheld`, an outage whose engine has
/// no block in the frame is history and not listed, an outage that ended is not listed, a publisher with no lease
/// registry lists none, and a frame that lists none carries no key (byte-identical to an older node's).
#[test]
fn frame_snapshot_stamps_the_down_venue_paths_of_the_running_accounts_only() {
    use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
    use vike_tradehub_client::wire::VenueLinkDownWire;
    let mut snap =
        CoreSnapshot::empty("dukascopy", "EURUSD", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Dukascopy,
        route_key: vike_execution::testing::account_key("dukascopy"),
        ..Default::default()
    }];
    let source = Arc::new(TradeLeaseRegistry::default());
    let facts = NodeReadings::default();
    assert!(facts.readiness.set(source.clone()).is_ok());
    assert!(facts.link_health.set(source.clone()).is_ok());
    let down = |key: &str| VenueLinkDownWire {
        route_key: key.into(),
        failed_restarts: 0,
        retry_in_ms: 5_000,
        no_adapter: false,
        why_says: None,
        effect_says: None,
    };

    let framed = |facts: &NodeReadings| {
        let bytes = frame_snapshot(&snap, None, &[], &[], facts, BodyCodec::Json);
        let json = String::from_utf8_lossy(&bytes).into_owned();
        match read_frame::<_, Response>(&mut std::io::Cursor::new(bytes.as_slice().to_vec()))
            .expect("decode frame")
        {
            Response::SnapshotFrame(w) => (w.venue_link_down, json),
            other => panic!("expected SnapshotFrame, got {other:?}"),
        }
    };
    let (none, json) = framed(&facts);
    assert!(none.is_empty() && !json.contains("venue_link_down"), "all up: no key: {json}");

    source.set_venue_link_down(
        vike_execution::testing::account_key("dukascopy"),
        Some(down("dukascopy")),
    );
    source.set_venue_link_down(vike_execution::testing::account_key("fxcm"), Some(down("fxcm")));
    let (listed, json) = framed(&facts);
    assert_eq!(
        listed,
        vec![down("dukascopy")],
        "fxcm has no engine block in this frame: its outage is not listed"
    );
    assert!(json.contains("\"venue_link_down\""), "{json}");

    source.set_venue_link_down(vike_execution::testing::account_key("dukascopy"), None);
    let (back, json) = framed(&facts);
    assert!(back.is_empty() && !json.contains("venue_link_down"), "an ended outage is not listed");

    source.set_venue_link_down(
        vike_execution::testing::account_key("dukascopy"),
        Some(down("dukascopy")),
    );
    let (none, _) = framed(&NodeReadings::default());
    assert!(none.is_empty(), "a publisher with no lease registry lists none");
}

/// **A frame lists the lost links of the accounts that RUN, and every price link**: an account with no block in the
/// frame, or a stopped one that keeps its block (its lease is over on purpose), is not listed; a price feed is the
/// node's and names no account; a publisher with no lease registry lists none, and no key is written for none.
#[test]
fn frame_snapshot_stamps_the_lost_hub_links_of_the_accounts_that_run() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let block = |key: &str| vike_execution::VenueBlock {
        venue: vike_execution::testing::account_key(key).venue,
        route_key: vike_execution::testing::account_key(key),
        ..Default::default()
    };
    snap.portfolio.venues = vec![block("binance"), block("bybit")];
    let stopped = [ArmingNotRunningView {
        account: default_account_of("bybit"),
        tier: None,
        reason: "account inactive".into(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }];
    let source = Arc::new(Links::default());
    let facts = NodeReadings::default();
    assert!(facts.readiness.set(source.clone()).is_ok());
    assert!(facts.link_health.set(source.clone()).is_ok());
    let framed = |facts: &NodeReadings| {
        let bytes = frame_snapshot(&snap, None, &stopped, &[], facts, BodyCodec::Json);
        let json = String::from_utf8_lossy(&bytes).into_owned();
        match read_frame::<_, Response>(&mut std::io::Cursor::new(bytes.as_slice().to_vec()))
            .expect("decode frame")
        {
            Response::SnapshotFrame(w) => (w, json),
            other => panic!("expected SnapshotFrame, got {other:?}"),
        }
    };
    let (w, json) = framed(&facts);
    assert!(w.trade_link_down.is_empty() && w.price_link_down.is_empty());
    assert!(!json.contains("trade_link_down") && !json.contains("price_link_down"), "{json}");

    *source.trade.lock().unwrap() =
        vec![lost_link("binance"), lost_link("bybit"), lost_link("okx")];
    *source.price.lock().unwrap() = vec![lost_feed("okx")];
    let (w, json) = framed(&facts);
    assert_eq!(w.trade_link_down, vec![lost_link("binance")], "bybit is stopped, okx has no block");
    assert_eq!(w.price_link_down, vec![lost_feed("okx")]);
    assert!(json.contains("\"trade_link_down\"") && json.contains("\"price_link_down\""), "{json}");

    let (w, _) = framed(&NodeReadings::default());
    assert!(w.trade_link_down.is_empty() && w.price_link_down.is_empty(), "no registry, none");

    // The positive readings follow the same rule: only an account that runs, and a count that is not invented.
    *source.path_up.lock().unwrap() =
        ["binance", "bybit", "okx"].map(AccountNamed::from_word).to_vec();
    *source.dials_up.lock().unwrap() = Some(0);
    let (w, json) = framed(&facts);
    assert_eq!(
        w.venue_path_up,
        [AccountNamed::from_word("binance")],
        "bybit is stopped, okx has no block"
    );
    assert_eq!(w.price_dials_up, Some(0), "zero is a reading, and is written");
    assert!(json.contains("\"price_dials_up\":0"), "{json}");
    let (w, json) = framed(&NodeReadings::default());
    assert_eq!((w.venue_path_up.len(), w.price_dials_up), (0, None), "no registry, not said");
    assert!(!json.contains("venue_path_up") && !json.contains("price_dials_up"), "{json}");
}

/// **`adapter failed` and `venue unreachable` carry their cause, from the registry and not from the core's row** (the
/// second: "IBKR gateway not logged in yet", owner ruling 2026-11-16); a row with another block does not, so the last
/// refused start's words never hang on a stop that came later. Read off the row's BLOCK, never its words: a row
/// worded `adapter failed` that no block stopped carries nothing.
#[test]
fn only_a_refused_start_row_carries_the_cause_of_the_refused_start() {
    use vike_model::ArmingBlock;
    let snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let row = |venue: &str, block: Option<ArmingBlock>| ArmingNotRunningView {
        account: default_account_of(venue),
        tier: None,
        reason: block.map_or("adapter failed", ArmingBlock::as_str).into(),
        block,
        refusal_id: None,
    };
    let not_running = [
        row("ibkr", Some(ArmingBlock::AdapterFailed)),
        row("oanda", Some(ArmingBlock::AccountInactive)),
        row("ibkr", Some(ArmingBlock::VenueUnreachable)),
        row("ibkr", None),
    ];
    let source = Arc::new(Links::default());
    *source.refusal.lock().unwrap() = Some("the lease is held by key-9".to_string().into());
    let facts = NodeReadings::default();
    assert!(facts.readiness.set(source.clone()).is_ok());
    assert!(facts.link_health.set(source).is_ok());
    let bytes = frame_snapshot(&snap, None, &not_running, &[], &facts, BodyCodec::Json);
    let Response::SnapshotFrame(w) =
        read_frame::<_, Response>(&mut std::io::Cursor::new(bytes.as_slice().to_vec()))
            .expect("decode frame")
    else {
        panic!("expected SnapshotFrame");
    };
    assert_eq!(
        w.not_running[0].detail_words(vike_errors::HubKey::LOCAL).as_deref(),
        Some("the lease is held by key-9")
    );
    assert_eq!(w.not_running[1].detail_error, None);
    assert_eq!(
        w.not_running[2].detail_words(vike_errors::HubKey::LOCAL).as_deref(),
        Some("the lease is held by key-9")
    );
    assert_eq!(w.not_running[3].detail_error, None, "no block, whatever the words");
    // Another party's words cross under the node's own note, the words its one param (protocol 6: no text beside).
    let request_failed = crate::refusals::RefusalTradehubAdapterStart::RequestFailed {
        error: "the lease is held by key-9".into(),
    };
    let code = w.not_running[0].detail_error.as_ref().expect("the twin").code();
    assert_eq!(code.id, request_failed.checked_error().expect("renders back").id);
}

/// **A start the node refused in its own words crosses as their twin** (`detail_error`, row S): the row carries their
/// code, and a reader says the very words from it.
#[test]
fn a_refused_starts_own_words_ride_with_their_twin() {
    use vike_model::ArmingBlock;
    let snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let not_running = [ArmingNotRunningView {
        account: default_account_of("ibkr"),
        tier: None,
        reason: ArmingBlock::AdapterFailed.as_str().into(),
        block: Some(ArmingBlock::AdapterFailed),
        refusal_id: None,
    }];
    let refusal = crate::refusals::RefusalTradehubAdapterStart::NoContractValue;
    let source = Arc::new(Links::default());
    *source.refusal.lock().unwrap() = Some(refusal.clone().into());
    let facts = NodeReadings::default();
    assert!(facts.readiness.set(source.clone()).is_ok());
    assert!(facts.link_health.set(source).is_ok());
    let bytes = frame_snapshot(&snap, None, &not_running, &[], &facts, BodyCodec::Json);
    let Response::SnapshotFrame(w) =
        read_frame::<_, Response>(&mut std::io::Cursor::new(bytes.as_slice().to_vec()))
            .expect("decode frame")
    else {
        panic!("expected SnapshotFrame");
    };
    let row = &w.not_running[0];
    let code = row.detail_error.as_ref().expect("the twin").code();
    assert_eq!(code.id, refusal.checked_error().expect("renders back").id);
    assert_eq!(
        row.detail_words(vike_errors::HubKey::LOCAL),
        Some(refusal.to_string()),
        "the same words from the twin"
    );
}

/// **A mount's account that did not start reads NOT RUNNING with its reason, and its placeholder is no account**
/// (decision 0305's ruling 3): the core publishes the placeholder's block (`bybit#stopped`, `vike_core::not_running_placeholder`)
/// beside the running account's, and the frame every GUI and CLI reads carries the running block alone, the account
/// on the NOT RUNNING list with its block's words, and no block under the account's key, so a reader shows it as an
/// account that does not run (`CoreSnapshotWire::stopped_row`), never as a stopped account with an empty book. The
/// in-process rosters the door refuses by read the same.
#[test]
fn a_placeholder_block_is_never_published_and_its_account_reads_not_running_with_why() {
    use vike_model::ArmingBlock;
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let running = vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance"),
        ..Default::default()
    };
    let placeholder = vike_execution::VenueBlock {
        venue: vike_model::Venue::Bybit,
        route_key: vike_execution::testing::account_key("bybit"),
        stand_in: true,
        ..Default::default()
    };
    snap.portfolio.venues = vec![running, placeholder];
    let not_running = [ArmingNotRunningView {
        account: default_account_of("bybit"),
        tier: Some(vike_model::AccountTier::Demo),
        reason: ArmingBlock::NoCredentials.as_str().into(),
        block: Some(ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let kept: Vec<AccountRef> =
        current_venue_blocks(&snap.portfolio.venues).map(|b| b.route_key).collect();
    assert_eq!(
        kept,
        [vike_execution::testing::account_key("binance")],
        "the placeholder is no account"
    );
    assert_eq!(
        running_route_keys(&snap.portfolio.venues, &not_running),
        [vike_execution::testing::account_key("binance")]
    );

    let facts = NodeReadings::default();
    let bytes = frame_snapshot(&snap, None, &not_running, &[], &facts, BodyCodec::Json);
    let Response::SnapshotFrame(w) =
        read_frame::<_, Response>(&mut std::io::Cursor::new(bytes.as_slice().to_vec()))
            .expect("decode frame")
    else {
        panic!("expected SnapshotFrame");
    };
    let blocks: Vec<AccountNamed> = w.venues.iter().map(block_key).collect();
    assert_eq!(
        blocks,
        [AccountNamed::from_word("binance")],
        "no placeholder block reaches a reader"
    );
    let row = w
        .stopped_row(&AccountNamed::from_word("bybit"))
        .expect("the mount's account is on the NOT RUNNING list");
    assert_eq!(
        row.say(vike_errors::HubKey::LOCAL),
        ArmingBlock::NoCredentials.as_str(),
        "with its block's words"
    );
    assert!(
        !w.venues.iter().any(|b| block_key(b) == AccountNamed::from_word("bybit")),
        "and no block of its key: engineless"
    );
}

/// **A gatewayhub's refusal reaches the NOT RUNNING row with ONE id, its own**: the gatewayhub words a lease it refuses
/// (`AdapterReply::NotRunning`, the lease open's `Error`) as its rendered refusal, `error [gatewayhub.…]: …`, and the
/// node stamps those words onto the row's `detail_error` as they came (its `RequestFailed`, whose words are its one
/// param, unbracketed), never wrapped in an id of its own; the row's reason is the block's badge, with no id. Shortcut: the gatewayhub's rendered words are built here by hand (the id is
/// a stand-in, #3542 is not on main yet); read them off its enum once it lands.
#[test]
fn a_gatewayhub_refusal_reaches_the_not_running_row_with_one_id() {
    use vike_model::ArmingBlock;
    let snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let not_running = [ArmingNotRunningView {
        account: default_account_of("ibkr"),
        tier: None,
        reason: ArmingBlock::AdapterFailed.as_str().into(),
        block: Some(ArmingBlock::AdapterFailed),
        refusal_id: None,
    }];
    let said = vike_utility::errors::render_refusal(
        "gatewayhub.trade.lease_held",
        "the lease is held by key-9",
    );
    let source = Arc::new(Links::default());
    *source.refusal.lock().unwrap() = Some(said.clone().into());
    let facts = NodeReadings::default();
    assert!(facts.readiness.set(source.clone()).is_ok());
    assert!(facts.link_health.set(source).is_ok());
    let bytes = frame_snapshot(&snap, None, &not_running, &[], &facts, BodyCodec::Json);
    let Response::SnapshotFrame(w) =
        read_frame::<_, Response>(&mut std::io::Cursor::new(bytes.as_slice().to_vec()))
            .expect("decode frame")
    else {
        panic!("expected SnapshotFrame");
    };
    let row = &w.not_running[0];
    assert_eq!(
        row.detail_words(vike_errors::HubKey::LOCAL).as_deref(),
        Some(said.as_str()),
        "the gatewayhub's words, as they came"
    );
    let shown = row.say(vike_errors::HubKey::LOCAL);
    assert_eq!(shown.matches("error [").count(), 1, "one id, the gatewayhub's: {shown}");
    assert_eq!(
        row.reason_words(vike_errors::HubKey::LOCAL),
        ArmingBlock::AdapterFailed.as_str(),
        "the badge is the block's word, no id"
    );
}

/// **The node's own NOT RUNNING sentence reaches every reader with ONE id, its own**: the row crosses as its twin
/// (`error`), every surface shows it through `ArmingNotRunningViewWire::say` (the desktop through
/// `observe_decode::map_not_running`), and a block's badge crosses with none. The row is worded as the account watcher
/// words a restart with a position open (`crate::account_follow::restart_reason`): the wrapped words stay bare.
#[test]
fn a_not_running_sentence_of_the_nodes_own_reaches_every_reader_with_one_id() {
    let snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let open = [("BTCUSDT".to_string(), 0.5)];
    let worded = crate::account_follow::restart_reason(vike_model::AccountTier::Live, &open);
    let not_running = [
        ArmingNotRunningView {
            account: default_account_of("bybit"),
            tier: Some(vike_model::AccountTier::Live),
            reason: worded.to_string(),
            block: None,
            refusal_id: worded.error(),
        },
        ArmingNotRunningView {
            account: default_account_of("okx"),
            tier: None,
            reason: "no credentials".into(),
            block: Some(vike_model::ArmingBlock::NoCredentials),
            refusal_id: None,
        },
    ];
    let facts = NodeReadings::default();
    let bytes = frame_snapshot(&snap, None, &not_running, &[], &facts, BodyCodec::Json);
    let Response::SnapshotFrame(w) =
        read_frame::<_, Response>(&mut std::io::Cursor::new(bytes.as_slice().to_vec()))
            .expect("decode frame")
    else {
        panic!("expected SnapshotFrame");
    };
    let row = &w.not_running[0];
    assert_eq!(
        crate::test_support::kept_word(row.error.as_ref()),
        Some("tradehub.not_running.position_open")
    );
    let shown = "error [tradehub.not_running.position_open]: tier changed, restarting at `live`; position \
                 open at venue: BTCUSDT 0.5";
    assert_eq!(row.say(vike_errors::HubKey::LOCAL), shown);
    assert_eq!(
        vike_tradehub_client::observe_decode::map_not_running(vike_errors::HubKey::LOCAL, row)
            .reason,
        shown,
        "the desktop reads the same line"
    );
    let badge = &w.not_running[1];
    assert_eq!(
        (
            crate::test_support::kept_word(badge.error.as_ref()),
            badge.say(vike_errors::HubKey::LOCAL)
        ),
        (None, "no credentials".to_string())
    );
}
