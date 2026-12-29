//! What a frame says of each account: its block, route key, tier, symbols, currency, totals and NOT RUNNING row.

use super::*;

/// **The published block NAMES its account** — §6.2's snapshot mirror, and the successor to a
/// fence that stood here.
///
/// ⚠ **What this replaced, and why it is a restatement rather than a deletion.** Stage 1 gave
/// `vike_execution::VenueBlock` its `account` and `route_key`
/// (`docs/superpowers/specs/2026-09-13-the-wire-names-an-account-from-the-misroute.md` §7.1)
/// and this projection forwarded NEITHER. A test called
/// `the_published_venue_block_carries_no_account_field_yet` pinned that absence, and its doc
/// said what would license the change: *"it fails the day somebody adds either field to
/// `VenueBlockWire` **without doing §6.2's consumer half**, which is exactly the shape of
/// change that would let a client believe it can address an account it cannot."*
///
/// §6.2's consumer half is done — `crates/vike-client/src/order_gate.rs`'s `mounted_keys` reads
/// `venues[].route_key` and its `judge` refuses an ambiguous venue before a
/// `preview_token` is minted — so the fence has been paid rather than climbed over, and the
/// assertion inverts. The fence FIRED on this change, which is the evidence it was worth
/// having: nothing else in the tree would have asked whether the consumer half existed.
#[test]
fn the_published_venue_block_names_its_account_and_route_key() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        account: vike_model::accounts::account_keys::AccountLabel::parse("ALT").ok(),
        route_key: vike_execution::testing::account_key("binance#ALT"),
        ..Default::default()
    }];
    let json = serde_json::to_string(&project(&snap, None, &[])).expect("the wire serializes");
    assert!(json.contains("\"account\":\"ALT\""), "the LABEL reaches the wire: {json}");
    assert!(json.contains("\"route_key\":\"binance#ALT\""), "…and the ROUTE KEY: {json}");
    assert!(json.contains("\"binance\""), "…and the venue is still published: {json}");
}

/// **The engine's conversion-rate table reaches the wire** (decision 0183, phase 1): one row per quote
/// currency with its rate, age and stale flag, and the currency the rates are in; an account with no symbol
/// quoted in another currency publishes neither key.
#[test]
fn the_published_venue_block_carries_the_conversion_rates() {
    let row = |currency_value: &str, rate: f64, as_of_ms: i64, stale: bool| {
        vike_execution::QuoteRateView {
            currency: vike_execution::Interned::from(currency_value),
            rate,
            as_of_ms,
            stale,
            held: stale,
        }
    };
    let mut snap =
        CoreSnapshot::empty("oanda", "EURUSD", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Oanda,
        route_key: vike_execution::testing::account_key("oanda"),
        quote_rates: vec![
            row("GBP", 1.35, 1_700_000_000_000, false),
            row("JPY", 1.0 / 150.0, 5, true),
        ],
        quote_rates_in: vike_execution::Interned::from("USD"),
        ..Default::default()
    }];
    let wire = project(&snap, None, &[]);
    let block = &wire.venues[0];
    assert_eq!(block.quote_rates_in, vike_model::Asset::from_word("USD"));
    let got: Vec<(&str, f64, i64, bool)> = block
        .quote_rates
        .iter()
        .map(|r| (r.currency.word(), r.rate, r.as_of_ms, r.stale))
        .collect();
    assert_eq!(got, [("GBP", 1.35, 1_700_000_000_000, false), ("JPY", 1.0 / 150.0, 5, true)]);
    // a stale row that values an open position says so on the wire, a fresh one never does
    assert_eq!(block.quote_rates.iter().map(|r| r.held).collect::<Vec<_>>(), [false, true]);

    snap.portfolio.venues[0].quote_rates.clear();
    snap.portfolio.venues[0].quote_rates_in = vike_execution::Interned::default();
    let json = serde_json::to_string(&project(&snap, None, &[])).expect("the wire serializes");
    assert!(!json.contains("quote_rates"), "an empty table writes no key: {json}");
}

/// ⚠ **The DEFAULT account publishes no `account` key and a route key equal to its venue** —
/// which is every node in production today, and the property that makes the two new fields
/// invisible to every existing consumer. Without this, the test above is satisfied by a
/// projection that stamps a label on blocks that have none.
#[test]
fn a_default_account_publishes_no_label_and_a_bare_route_key() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        account: None,
        route_key: vike_execution::testing::account_key("binance"),
        ..Default::default()
    }];
    let json = serde_json::to_string(&project(&snap, None, &[])).expect("the wire serializes");
    assert!(!json.contains("\"account\""), "no label key at all for the default: {json}");
    assert!(json.contains("\"route_key\":\"binance\""), "the key IS the venue: {json}");
}

/// The projection publishes the engine's symbols (primary first) and its tier, as its word.
#[test]
fn the_published_venue_block_names_its_symbols_and_tier() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance"),
        symbol: "BTCUSDT".into(),
        extra_symbols: vec!["ETHUSDT".to_string()].into(),
        tier: Some(vike_model::AccountTier::Demo),
        ..Default::default()
    }];
    let wire = project(&snap, None, &[]);
    assert_eq!(wire.venues[0].symbols, vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()]);
    assert_eq!(wire.venues[0].tier, Some(vike_model::Named::Known(vike_model::AccountTier::Demo)));
}

/// ⚠ **Each of the three tiers reaches the wire as ITSELF**, in its one spelling
/// (`AccountTier::as_str`). The test above names one, so a swapped pair (a LIVE engine published as
/// demo) would pass it. A GUI states this word to a person who is about to send an order.
#[test]
fn every_engine_tier_is_published_as_itself() {
    for tier in vike_model::AccountTier::ALL {
        let mut snap =
            CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
        snap.portfolio.venues = vec![vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            route_key: vike_execution::testing::account_key("binance"),
            symbol: "BTCUSDT".into(),
            tier: Some(tier),
            ..Default::default()
        }];
        let wire = project(&snap, None, &[]);
        assert_eq!(wire.venues[0].tier, Some(vike_model::Named::Known(tier)), "{tier:?}");
    }
}

/// Decision 0156: the accounts the node does NOT run ride every frame, each with its route key,
/// its row's tier WORD, the reason and the block's KEY, so a GUI says why one is not running instead of
/// drawing it as anything. The list is the publisher's (`vike_tradehub_core::RuntimeAssembly::not_running`), not the
/// core's: the core publishes none. An empty list writes no key, so a node with every account
/// running publishes the bytes it always did.
#[test]
fn the_accounts_the_node_does_not_run_ride_the_frame_with_their_reason() {
    let snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let json = serde_json::to_string(&project(&snap, None, &[])).expect("serializes");
    assert!(!json.contains("\"not_running\""), "CONTROL: none, no key: {json}");
    let sub = vike_model::accounts::account_keys::AccountLabel::parse("SUB").expect("a label");
    let not_running = [
        vike_execution::ArmingNotRunningView {
            account: default_account_of("okx"),
            tier: Some(vike_model::AccountTier::Live),
            reason: "no credentials".into(),
            block: Some(vike_model::ArmingBlock::NoCredentials),
            refusal_id: None,
        },
        vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of("binance", sub),
            tier: None,
            reason: "no account row".into(),
            block: Some(vike_model::ArmingBlock::NoAccountRow),
            refusal_id: None,
        },
    ];
    let wire = project(&snap, None, &not_running);
    let seen: Vec<_> = wire
        .not_running
        .iter()
        .map(|n| {
            (
                n.venue,
                n.account,
                n.route_key.clone(),
                n.tier,
                n.say(vike_errors::HubKey::LOCAL),
                n.block_word.map(vike_model::ArmingBlock::word),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                vike_model::Named::Known(Venue::Okx),
                None,
                AccountNamed::from_word("okx"),
                Some(vike_model::Named::Known(vike_model::AccountTier::Live)),
                "no credentials".to_string(),
                Some("no_credentials"),
            ),
            (
                vike_model::Named::Known(Venue::Binance),
                vike_model::accounts::account_keys::AccountLabel::parse("SUB").ok(),
                AccountNamed::from_word("binance#SUB"),
                None,
                "no account row".to_string(),
                Some("no_account_row"),
            ),
        ]
    );
    let json = serde_json::to_string(&wire).expect("serializes");
    assert!(json.contains(r#""block_word":"no_credentials""#), "the block's key: {json}");
    // A row no block stopped (a restart at another tier) writes no key, as an older node's row.
    let restarting = [vike_execution::ArmingNotRunningView {
        reason: "tier changed, restarting at `live`".into(),
        block: None,
        ..not_running[0].clone()
    }];
    let json = serde_json::to_string(&project(&snap, None, &restarting)).expect("serializes");
    assert!(!json.contains("block_word"), "no block, no key: {json}");
}

/// ⚠ **"Not said" stays "not said" on the wire.** A block that names no symbol and no tier (an
/// engine the snapshot could not describe) publishes an EMPTY list and no tier: never "trades
/// nothing", never a default of `Live`. Neither key reaches the frame either, so an older client
/// reads exactly the bytes it always read. `VenueBlock::trades` answers `false` for such a block,
/// which is the reader's trap: it has to test for the empty list first.
///
/// The second block pins the one case the wire cannot express: extras with NO primary. They go
/// with the missing primary, because a list whose first entry is not the primary would be read as
/// one.
#[test]
fn a_block_that_names_no_symbol_or_tier_publishes_neither() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            route_key: vike_execution::testing::account_key("binance"),
            ..Default::default()
        },
        vike_execution::VenueBlock {
            venue: vike_model::Venue::Okx,
            route_key: vike_execution::testing::account_key("okx"),
            extra_symbols: vec!["ETH-USDT".to_string()].into(),
            ..Default::default()
        },
    ];
    let wire = project(&snap, None, &[]);
    // Both blocks are published, or the loop below would pass over nothing.
    assert_eq!(wire.venues.len(), 2);
    for block in &wire.venues {
        assert!(block.symbols.is_empty(), "{}: {:?}", block.venue, block.symbols);
        assert_eq!(block.tier, None, "{}", block.venue);
    }
    let json = serde_json::to_string(&wire).expect("serializes");
    assert!(!json.contains("\"symbols\""), "{json}");
    assert!(!json.contains("\"tier\""), "{json}");
}

/// **The frame says how a client mints an id for each account** (decision 0270): a block's account code and its
/// client shape cross as `VenueBlockWire::{account_code, order_client_id_shape}`, field for field; a block that says neither
/// writes neither key.
#[test]
fn the_frame_carries_each_accounts_code_and_id_shape() {
    use vike_model::orders::client_id::{OrderClientIdAccountCode, OrderClientIdShape};
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let told = vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance"),
        account_code: Some(OrderClientIdAccountCode::of_id(41)),
        order_client_id_shape: Some(OrderClientIdShape {
            account: false,
            u_width: 12,
            max_gen: 9,
            tag: false,
        }),
        ..Default::default()
    };
    let untold = vike_execution::VenueBlock {
        venue: vike_model::Venue::Bybit,
        route_key: vike_execution::testing::account_key("bybit"),
        ..Default::default()
    };
    snap.portfolio.venues = vec![told, untold];
    let wire = project(&snap, None, &[]);
    assert_eq!(wire.venues[0].account_code.as_ref().map(|c| c.as_str()), Some("15"));
    assert_eq!(
        wire.venues[0].order_client_id_shape,
        Some(vike_model::orders::client_id::OrderClientIdShape {
            account: false,
            u_width: 12,
            max_gen: 9,
            tag: false
        })
    );
    assert_eq!(
        (
            wire.venues[1].account_code.as_ref().map(|c| c.as_str()),
            wire.venues[1].order_client_id_shape
        ),
        (None, None)
    );
    let text = serde_json::to_string(&wire.venues[1]).expect("serialises");
    assert!(!text.contains("account_code") && !text.contains("order_client_id_shape"), "{text}");
}

/// An account that stopped and started again has two blocks under one route key in the core's list (the list only
/// grows): the frame carries the newest, in its place, so a consumer that takes the first block of a key reads the
/// running engine and not the stopped one. A stopped account that did not start again keeps its block.
#[test]
fn a_restarted_accounts_stale_block_is_not_published_beside_its_new_one() {
    let block = |venue: &str, key: &str, equity: f64| vike_execution::VenueBlock {
        venue: vike_model::Venue::from_word(venue).expect("a test venue"),
        route_key: vike_execution::testing::account_key(key),
        equity,
        ..Default::default()
    };
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        block("binance", "binance", 1.0),
        block("binance", "binance#ALT", 2.0), // stopped, then started again below
        block("okx", "okx", 3.0),             // stopped for good: still shown
        block("binance", "binance#ALT", 4.0),
    ];
    let wire = project(&snap, None, &[]);
    let seen: Vec<(String, f64)> = wire
        .venues
        .iter()
        .map(|v| (v.route_key.as_ref().map_or_else(String::new, AccountNamed::word), v.equity))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("binance".to_string(), 1.0),
            ("okx".to_string(), 3.0),
            ("binance#ALT".to_string(), 4.0),
        ]
    );
}

/// **The published `equity_total` is the sum of the rows beside it** (drill `n078-B1`, the CI box, 2026-10-19): the
/// core sums every engine it ever held, so one deactivate and activate of binance's demo account added the
/// stopped spot engine's wallet (4984.80) to the new engine's, and the REPL's total no longer matched its rows.
/// The frame sums the newest block of each route key, as its rows are; a stopped account that did not start
/// again keeps its block, and a node with nothing superseded publishes the core's own figure bit for bit.
#[test]
fn a_restarted_accounts_stopped_engine_is_not_added_to_the_published_total() {
    let block = |venue: &str, key: &str, equity: f64| vike_execution::VenueBlock {
        venue: vike_model::Venue::from_word(venue).expect("a test venue"),
        route_key: vike_execution::testing::account_key(key),
        equity,
        ..Default::default()
    };
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        block("binance", "binance", 4984.80324635), // stopped by the deactivate, then started again below
        block("okx", "okx", 4999.625219769523),
        block("binance", "binance", 4984.80324635),
        block("binance", "binance#PERP", 4996.00829587), // the lane twin, then stopped for good: still shown
    ];
    snap.portfolio.equity_total =
        vike_math::summation::compensated_sum(snap.portfolio.venues.iter().map(|v| v.equity));
    let wire = project(&snap, None, &[]);
    assert_eq!(wire.venues.len(), 3, "the stale block is not a row");
    let rows = vike_math::summation::compensated_sum(wire.venues.iter().map(|v| v.equity));
    assert_eq!(wire.equity_total.to_bits(), rows.to_bits(), "the total is the rows' sum");
    assert!(
        wire.equity_total < snap.portfolio.equity_total - 4984.0,
        "the stopped spot engine's wallet is not counted again"
    );

    // CONTROL: nothing superseded, so the core's figure goes out untouched (here deliberately not the rows' sum).
    snap.portfolio.venues.remove(0);
    snap.portfolio.equity_total = 1234.5;
    assert_eq!(project(&snap, None, &[]).equity_total.to_bits(), 1234.5_f64.to_bits());
}

/// ⚠ **The published `equity_total` is one currency, the primary's, also when a block was superseded**
/// (decision 0183, item 13): the frame's total re-sums the newest block of each key, and a block in another
/// currency is not in it. The block's group rides the wire as `ledger_currency`, EMPTY (and so absent from the
/// frame) for the dollar group.
#[test]
fn the_published_total_is_the_primary_currency_alone_and_each_block_names_its_group() {
    let block = |venue: &str, key: &str, currency: &str, equity: f64| vike_execution::VenueBlock {
        venue: vike_model::Venue::from_word(venue).expect("a test venue"),
        route_key: vike_execution::testing::account_key(key),
        ledger_currency: currency.into(),
        equity,
        ..Default::default()
    };
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        block("binance", "binance", "", 100.0), // stopped, started again below: a superseded block
        block("oanda", "oanda", "EUR", 7_000.0),
        block("binance", "binance", "", 110.0),
    ];
    snap.portfolio.equity_total = 100.0 + 110.0; // as `build` folds it: the primary group, every engine
    let wire = project(&snap, None, &[]);
    assert_eq!(wire.venues.len(), 2);
    assert_eq!(
        wire.equity_total.to_bits(),
        110.0_f64.to_bits(),
        "the dollar block alone, not +7000"
    );
    assert_eq!(wire.venues[0].ledger_currency, vike_model::Asset::from_word("EUR"));
    assert_eq!(wire.venues[1].ledger_currency, None, "the dollar group is the absent key");
    let json = serde_json::to_string(&wire.venues[1]).expect("serializes");
    assert!(!json.contains("ledger_currency"), "{json}");

    // CONTROL: nothing superseded, so the core's own figure goes out untouched.
    snap.portfolio.venues.remove(0);
    snap.portfolio.equity_total = 110.0;
    assert_eq!(project(&snap, None, &[]).equity_total.to_bits(), 110.0_f64.to_bits());
}

/// **The block says when its ledger currency is only an assumed USD** (decision 0189, A52): the engine's
/// `VenueBlock::currency_assumed` rides the frame as `currency_assumed`, absent while false, per block (a stated account
/// beside an assumed one stays stated).
#[test]
fn a_block_whose_currency_is_only_assumed_says_so_on_the_wire_and_others_write_no_key() {
    let block = |venue: &str, assumed: bool| vike_execution::VenueBlock {
        venue: vike_model::Venue::from_word(venue).expect("a test venue"),
        route_key: vike_execution::testing::account_key(venue),
        currency_assumed: assumed,
        ..Default::default()
    };
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![block("oanda", true), block("binance", false)];
    let wire = project(&snap, None, &[]);
    assert!(wire.venues[0].currency_assumed && !wire.venues[1].currency_assumed);
    let on = serde_json::to_string(&wire.venues[0]).expect("serializes");
    let off = serde_json::to_string(&wire.venues[1]).expect("serializes");
    assert!(on.contains(r#""currency_assumed":true"#), "{on}");
    assert!(!off.contains("currency_assumed"), "{off}");
}

/// A block whose `balance` is the engine's own book says so on the wire, and one holding the venue's figure writes no key.
#[test]
fn a_block_that_keeps_its_own_book_says_so_on_the_wire_and_others_write_no_key() {
    let block = |venue: &str, mode| vike_execution::VenueBlock {
        venue: vike_model::Venue::from_word(venue).expect("a test venue"),
        route_key: vike_execution::testing::account_key(venue),
        balance_mode: mode,
        ..Default::default()
    };
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        block("deribit", vike_execution::BalanceMode::Delta),
        block("binance", vike_execution::BalanceMode::Authoritative),
    ];
    let wire = project(&snap, None, &[]);
    assert!(wire.venues[0].balance_is_own_book && !wire.venues[1].balance_is_own_book);
    let off = serde_json::to_string(&wire.venues[1]).expect("serializes");
    assert!(!off.contains("balance_is_own_book"), "{off}");
}

/// ⚠ **The frame STATES the primary group; a reader never derives it from the first block.** The node's
/// primary is the core's first engine, the stopped primary's tombstone included, but the frame carries only
/// the newest block of each account: `[binance USDT (primary), oanda EUR, bybit USDT]` after binance stopped
/// and started again publishes `[oanda, bybit, binance']`, whose first block is in EUR while `equity_total`
/// is the dollar group's. The dollar group is the absent key; a EUR primary is stated.
#[test]
fn the_frame_states_the_primary_group_after_a_primary_restart() {
    let block = |venue: &str, key: &str, currency: &str, equity: f64| vike_execution::VenueBlock {
        venue: vike_model::Venue::from_word(venue).expect("a test venue"),
        route_key: vike_execution::testing::account_key(key),
        ledger_currency: currency.into(),
        equity,
        ..Default::default()
    };
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        block("binance", "binance", "", 100.0), // the PRIMARY, stopped; its successor is last
        block("oanda", "oanda", "EUR", 7_000.0),
        block("bybit", "bybit", "", 50.0),
        block("binance", "binance", "", 110.0),
    ];
    snap.portfolio.equity_total = 100.0 + 50.0 + 110.0;
    let wire = project(&snap, None, &[]);
    assert_eq!(
        wire.venues
            .iter()
            .map(|v| v.route_key.as_ref().map_or_else(String::new, AccountNamed::word))
            .collect::<Vec<_>>(),
        ["oanda", "bybit", "binance"],
        "PREMISE: the first block of the frame is the EUR one"
    );
    assert_eq!(wire.venues[0].ledger_currency, vike_model::Asset::from_word("EUR"));
    assert_eq!(wire.primary_currency, None, "the node's primary is the dollar group");
    assert!(!serde_json::to_string(&wire).expect("serializes").contains("primary_currency"));
    assert_eq!(wire.equity_total.to_bits(), (50.0_f64 + 110.0).to_bits(), "the dollar blocks");

    // A EUR primary is stated, whichever block leads the frame.
    snap.portfolio.venues = vec![
        block("oanda", "oanda", "EUR", 7_000.0), // the PRIMARY, stopped
        block("binance", "binance", "", 100.0),
        block("oanda", "oanda", "EUR", 7_100.0),
    ];
    snap.portfolio.equity_total = 7_000.0 + 7_100.0;
    let wire = project(&snap, None, &[]);
    assert_eq!(
        wire.venues[0].ledger_currency, None,
        "PREMISE: the first block of the frame is the dollar one"
    );
    assert_eq!(wire.primary_currency, vike_model::Asset::from_word("EUR"));
    assert!(
        serde_json::to_string(&wire).expect("serializes").contains(r#""primary_currency":"EUR""#)
    );
    assert_eq!(wire.equity_total.to_bits(), 7_100.0_f64.to_bits(), "the EUR block alone");
}
