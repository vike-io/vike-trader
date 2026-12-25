//! The conversions: unknown words never arm, the unavailable table is the paper table re-worded by
//! exactly one block, and the `data_only` overlay answers what a credential-stripped in-process
//! backend answered.

use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_tradehub_core::AdapterPolicy;

use super::*;
use crate::arming_fixtures_tests::keyed_account;
use vike_gatewayhub::testkit::arming_fixtures::armed_fields;

/// One row as the daemon writes it: the venue, the label and the block as their words, so a row this build
/// cannot name is written too (the table's decode reads what this build can).
fn wire_row(venue: &str, label: Option<&str>, tier: AccountTier, word: &str) -> serde_json::Value {
    serde_json::json!({
        "venue": venue, "label": label, "tier": tier, "effective": tier, "block_word": word,
        "account_ids": [7], "book": "spot",
    })
}

/// The table a daemon sends with `rows`, read as the tradehub reads it.
fn wire_table(rows: Vec<serde_json::Value>) -> proto::ArmingTableWire {
    let table = proto::ArmingTableWire {
        properties: vec![(vike_model::Venue::Bybit, wire_facts())],
        rows: Vec::new(),
        key_changed: vec![AccountRef {
            venue: vike_model::Venue::Bybit,
            label: AccountLabel::Default,
        }],
        start_inputs: Default::default(),
    };
    let mut json = serde_json::to_value(&table).expect("a table writes");
    json["rows"] = serde_json::Value::Array(rows);
    serde_json::from_value(json).expect("the table reads")
}

fn wire_facts() -> VenueAdapterDeclarationView {
    VenueAdapterDeclarationView {
        adapter_present: true,
        addresses_accounts: true,
        takes_reconcile_trigger: true,
        grid_source: vike_model::GridSource::PerSymbolFetch,
        process_exclusive: Some("jforex-sidecar".to_string()),
        clock_declaration_word: vike_model::ClockDeclarationKind::Wired,
    }
}

/// A word this build does not know is `adapter failed`, and a refusal that names a block which
/// RUNS is `adapter failed` too: neither can be the way an account gets armed.
#[test]
fn an_unknown_word_and_a_running_refusal_both_read_as_adapter_failed() {
    let word = ArmingBlockWire::from_word;
    assert_eq!(block_of(&word("a_cause_from_the_future"), "test"), ArmingBlock::AdapterFailed);
    assert_eq!(block_of(&word("no_credentials"), "test"), ArmingBlock::NoCredentials);
    assert_eq!(refusal_block(&word("a_cause_from_the_future"), "test"), ArmingBlock::AdapterFailed);
    for running in [ArmingBlock::None, ArmingBlock::PaperTier, ArmingBlock::OrdersHeld] {
        assert_eq!(
            refusal_block(&running.into(), "test"),
            ArmingBlock::AdapterFailed,
            "{running:?}"
        );
    }
    assert_eq!(
        refusal_block(&word("sidecar_held_elsewhere"), "test"),
        ArmingBlock::SidecarHeldElsewhere
    );
}

/// **The wire table becomes the fold's table**, row for row in the daemon's order, facts by venue.
/// A row for a venue this build's roster lacks is skipped; a row whose word is unknown does NOT RUN
/// whatever tier the daemon claimed for it.
#[test]
fn a_wire_table_becomes_the_folds_table() {
    let table = wire_table(vec![
        wire_row("bybit", None, AccountTier::Demo, "none"),
        wire_row("a-venue-from-the-future", None, AccountTier::Demo, "none"),
        wire_row("okx", None, AccountTier::Demo, "a_cause_from_the_future"),
        wire_row("binance", None, AccountTier::Paper, "paper_tier"),
    ]);
    let folded = table_of_wire(&table);
    let rows = folded.rows();
    assert_eq!(rows.len(), 3, "the unknown venue's row is skipped: {rows:?}");
    assert_eq!(rows[0].arming.venue, vike_model::Venue::Bybit);
    assert_eq!(rows[0].arming.effective, Some(AccountTier::Demo));
    assert_eq!(rows[0].arming.account_ids, vec![7]);
    assert_eq!(rows[0].book.as_ref().map(vike_model::BookId::book), Some("spot"));
    // The unknown word does not arm, and does not keep the tier it was sent with.
    assert_eq!(rows[1].arming.block, ArmingBlock::AdapterFailed);
    assert_eq!(rows[1].arming.effective, None);
    assert!(!rows[1].arming.runs());
    assert_eq!(rows[2].arming.block, ArmingBlock::PaperTier);

    let facts = folded.facts_of("bybit").expect("the facts cross");
    assert!(facts.adapter_present && facts.addresses_accounts && facts.takes_reconcile_trigger);
    assert_eq!(facts.grid_source, vike_model::GridSource::PerSymbolFetch);
    assert_eq!(facts.process_exclusive.as_deref(), Some("jforex-sidecar"));
    assert_eq!(facts.clock_declaration_word, vike_model::ClockDeclarationKind::Wired);
    assert!(folded.facts_of("okx").is_none(), "no facts were sent for okx");
}

/// A labelled account's text becomes its label, and a label this build cannot parse skips the row.
#[test]
fn a_labelled_row_keeps_its_label() {
    let folded = table_of_wire(&wire_table(vec![
        wire_row("binance", Some("ALT"), AccountTier::Demo, "none"),
        wire_row("binance", Some("not a legal label!"), AccountTier::Demo, "none"),
    ]));
    assert_eq!(folded.rows().len(), 1);
    assert_eq!(folded.rows()[0].arming.label.text(), Some("ALT"));
}

fn accounts_of(policy: &AdapterPolicy) -> AccountDirectory {
    policy.accounts.clone()
}

/// **The unavailable table is the paper table with ONE block re-worded.** A `paper` account keeps its
/// row (it needs no venue); an account at `demo`/`live` is NOT RUNNING with `gatewayhub
/// unavailable` — never a paper stand-in; an account the table itself does not run keeps its cause;
/// and every roster venue's facts are present so the paper accounts still get their engines.
#[test]
fn the_unavailable_table_is_the_paper_table_with_one_block_reworded() {
    let policy = AdapterPolicy::default()
        .with_account("bybit", &AccountLabel::Default, AccountTier::Demo)
        .with_account("binance", &AccountLabel::Default, AccountTier::Paper)
        .with_account("okx", &AccountLabel::Default, AccountTier::Live);
    let accounts = accounts_of(&policy);
    let table = unavailable_table(&accounts);
    let paper = vike_tradehub_core::VenueBackendPaper::new(&accounts).arming_table().unwrap();

    assert_eq!(table.rows().len(), paper.rows().len(), "the same accounts");
    for (got, was) in table.rows().iter().zip(paper.rows()) {
        let want = if was.arming.block == ArmingBlock::LiveSwitchOff {
            ArmingBlock::GatewayUnavailable
        } else {
            was.arming.block
        };
        assert_eq!(got.arming.block, want, "{}", got.arming.route_key());
        assert_eq!(
            (got.arming.tier, got.arming.effective),
            (was.arming.tier, was.arming.effective)
        );
    }
    let row_of = |venue: &str| {
        table
            .row_of_account(venue, &AccountLabel::Default)
            .expect("the account has a row")
            .arming
            .clone()
    };
    assert_eq!(row_of("binance").block, ArmingBlock::PaperTier);
    assert_eq!(row_of("binance").effective, Some(AccountTier::Paper), "paper runs");
    for venue in ["bybit", "okx"] {
        let r = row_of(venue);
        assert_eq!(r.block, ArmingBlock::GatewayUnavailable, "{venue}");
        assert_eq!(r.effective, None, "{venue}: NOT RUNNING, no paper stand-in");
        assert!(!r.runs());
    }
    for venue in vike_model::VENUES {
        assert!(table.facts_of(venue).is_some_and(|f| f.adapter_present), "{venue}");
    }
}

/// An unreadable or empty account table makes no non-paper row, so nothing is re-worded and the
/// table is exactly the paper-only one.
#[test]
fn a_box_with_no_non_paper_account_has_no_gateway_unavailable_row() {
    let accounts = accounts_of(&AdapterPolicy::default());
    let table = unavailable_table(&accounts);
    assert!(table.rows().iter().all(|r| r.arming.block != ArmingBlock::GatewayUnavailable));
}

fn row_in<'a>(table: &'a ArmingTable, venue: &str) -> &'a ArmingRow {
    table.row_of_account(venue, &AccountLabel::Default).expect("a row")
}

/// **The `data_only` overlay answers what the credential-stripped in-process backend answered**:
/// the row of a declared venue, at `demo` and at `live`, compared with a `LocalBackend` table over
/// the same account whose credentials were withheld the way the mount withholds them.
#[test]
fn the_data_only_overlay_matches_a_backend_over_withheld_credentials() {
    use std::collections::HashMap;
    for tier in [AccountTier::Demo, AccountTier::Live] {
        let armed = keyed_account(
            AdapterPolicy::default(),
            "alpaca",
            &AccountLabel::Default,
            tier,
            armed_fields("alpaca"),
        );
        let full = crate::scripted_arming_tests::plan_table(&HashMap::new(), &armed);
        let was = row_in(&full, "alpaca").arming.clone();
        if !(was.runs() && was.effective == Some(tier)) {
            // Only the live tier may be one this venue's arm does not reach with these fields; the
            // demo tier is the premise of the whole test.
            assert_eq!(tier, AccountTier::Live, "the fixture must arm alpaca at demo: {was:?}");
            continue;
        }

        let (kept, withheld) = armed.accounts.without_venue_credentials("alpaca");
        assert!(withheld > 0, "the fixture must have credentials to withhold");
        let stripped = AdapterPolicy { accounts: kept, ..armed.clone() };
        let want = crate::scripted_arming_tests::plan_table(&HashMap::new(), &stripped);

        let got = with_data_only(&full, &["alpaca".to_string()].into_iter().collect());
        let (g, w) = (&row_in(&got, "alpaca").arming, &row_in(&want, "alpaca").arming);
        assert_eq!(
            (g.tier, g.effective, g.block),
            (w.tier, w.effective, w.block),
            "tier {tier}: the overlay must say what a credential-less backend says"
        );
        // …and a venue that is not declared keeps its row exactly.
        assert_eq!(row_in(&with_data_only(&full, &HashSet::new()), "alpaca").arming, was);
    }
}

/// The overlay touches only the rows it should: a `paper` account of a declared venue, an account
/// that does not run for its own reason, and every other venue are left as they are.
#[test]
fn the_data_only_overlay_leaves_paper_and_other_venues_alone() {
    let mut ctrader = wire_row("ctrader", None, AccountTier::Demo, "account_inactive");
    ctrader["effective"] = serde_json::Value::Null;
    let table = table_of_wire(&wire_table(vec![
        wire_row("alpaca", None, AccountTier::Paper, "paper_tier"),
        wire_row("oanda", None, AccountTier::Demo, "none"),
        wire_row("ig", None, AccountTier::Demo, "none"),
        ctrader,
    ]));
    let declared: HashSet<String> =
        ["alpaca", "oanda", "ctrader"].into_iter().map(String::from).collect();
    let got = with_data_only(&table, &declared);
    assert_eq!(row_in(&got, "alpaca").arming.block, ArmingBlock::PaperTier);
    assert_eq!(row_in(&got, "ctrader").arming.block, ArmingBlock::AccountInactive);
    assert_eq!(row_in(&got, "ig").arming.block, ArmingBlock::None, "ig is not declared");
    let oanda = &row_in(&got, "oanda").arming;
    assert_eq!((oanda.effective, oanda.block), (None, ArmingBlock::NoCredentials));
}
