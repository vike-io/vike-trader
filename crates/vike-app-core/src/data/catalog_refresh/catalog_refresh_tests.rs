use super::*;
use crate::test_support::catalog_row;
use std::assert_matches;
use vike_model::Contract;

/// A BTC/USDT spot row: a spot contract carries no settle asset, and no venue word is set
/// (`contract_type` stays `None`, the ORDINARY state — see `vike_model::Instrument::contract_type`).
fn instrument(venue: &str, symbol: &str) -> Instrument {
    let venue = vike_model::Venue::from_word(venue).expect("a venue word");
    Instrument::new(venue, symbol, "BTC", "USDT", Contract::CryptoSpot)
}

fn seeded() -> CatalogCache {
    let mut cache = CatalogCache::default();
    merge_refresh(&mut cache, "binance", Ok(vec![instrument("binance", "BTCUSDT")]), 1_000, false);
    merge_refresh(&mut cache, "okx", Ok(vec![instrument("okx", "BTC-USDT")]), 1_000, false);
    cache
}

#[test]
fn a_successful_merge_replaces_only_its_own_venue_and_stamps_it() {
    let mut cache = seeded();
    let out = merge_refresh(
        &mut cache,
        "binance",
        Ok(vec![instrument("binance", "ETHUSDT"), instrument("binance", "SOLUSDT")]),
        9_000,
        false,
    );
    assert_eq!(
        out,
        DatahubCatalogRefreshOutcome::Refreshed { count: 2, previous: 1, truncated: false }
    );
    let binance: Vec<&str> = cache
        .instruments
        .iter()
        .filter(|i| i.venue == vike_model::Venue::Binance)
        .map(|i| i.raw_symbol.as_str())
        .collect();
    assert_eq!(binance, ["ETHUSDT", "SOLUSDT"], "the old row is gone, the new ones are in");
    assert_eq!(
        cache.instruments.iter().filter(|i| i.venue == vike_model::Venue::Okx).count(),
        1,
        "another venue's rows are untouched"
    );
    let stamp = cache.fetched.iter().find(|s| s.venue == "binance").unwrap();
    assert_eq!((stamp.count, stamp.last_refreshed_ms), (2, 9_000));
    assert_eq!(
        cache.fetched.iter().find(|s| s.venue == "okx").unwrap().last_refreshed_ms,
        1_000,
        "another venue's stamp is untouched"
    );
}

/// The rule the module exists for, at the pure layer: neither failure path writes.
#[test]
fn a_failed_or_empty_merge_writes_nothing_at_all() {
    for fetched in [Err("connection reset".to_string()), Ok(Vec::new())] {
        let mut cache = seeded();
        let before = cache.clone();
        let out = merge_refresh(&mut cache, "binance", fetched, 9_000, false);
        assert!(!out.adopted(), "{out:?} must not be adopted");
        assert_eq!(cache.instruments, before.instruments, "instruments untouched");
        assert_eq!(
            cache.fetched.iter().find(|s| s.venue == "binance").unwrap().last_refreshed_ms,
            1_000,
            "the stamp must not move — a moved stamp claims a refresh that did not happen"
        );
    }
}

#[test]
fn a_first_fetch_that_fails_leaves_the_venue_unstamped() {
    let mut cache = CatalogCache::default();
    let out = merge_refresh(&mut cache, "binance", Err("timeout".into()), 9_000, false);
    assert_eq!(out, DatahubCatalogRefreshOutcome::Failed { error: "timeout".into(), kept: 0 });
    assert!(cache.fetched.is_empty(), "no stamp for a venue that never answered");
}

/// A TRUNCATED listing is adopted — it is real data — and the outcome SAYS it is short.
#[test]
fn a_truncated_listing_is_adopted_and_says_so() {
    let mut cache = CatalogCache::default();
    let out =
        merge_refresh(&mut cache, "polymarket", Ok(vec![instrument("polymarket", "X")]), 1, true);
    assert_eq!(
        out,
        DatahubCatalogRefreshOutcome::Refreshed { count: 1, previous: 0, truncated: true }
    );
    assert!(out.adopted(), "a short list is still a list");
    assert!(out.line().contains("TRUNCATED"), "{}", out.line());
    assert!(
        !DatahubCatalogRefreshOutcome::Refreshed { count: 1, previous: 0, truncated: false }
            .line()
            .contains("TRUNCATED"),
        "an untruncated listing says nothing about a cap"
    );
}

/// **The routing decision, over the REAL table** — the six classes the screen must tell apart.
#[test]
fn availability_follows_the_route_and_not_the_local_provider_alone() {
    // deribit: linked here ⇒ Direct.
    assert_eq!(
        catalog_row("deribit", Some(CatalogRoute::Direct), Some(CatalogMode::Enumerable))
            .availability(),
        DatahubCatalogRefreshAvailability::Direct
    );
    // binance: publicly enumerable, unlinked ⇒ the datahub answers.
    assert_eq!(
        catalog_row("binance", Some(CatalogRoute::ServerBacked), None).availability(),
        DatahubCatalogRefreshAvailability::ServerBacked
    );
    // A linked QueryBacked provider keeps its own answer.
    assert_eq!(
        catalog_row("x", Some(CatalogRoute::Direct), Some(CatalogMode::QueryBacked)).availability(),
        DatahubCatalogRefreshAvailability::QueryBacked
    );
    // ...and the two that route NOWHERE read the TABLE, not the build (ig routes to the server since 2026-11-16).
    assert_eq!(
        catalog_row("alpaca", None, None).availability(),
        DatahubCatalogRefreshAvailability::Credentialed { own_keys: false }
    );
    assert_matches!(
        catalog_row("ibkr", None, None).availability(),
        DatahubCatalogRefreshAvailability::NoBulkList { .. }
    );
    // A venue off the roster is fail-closed rather than reported as a venue property.
    assert_eq!(
        catalog_row("kraken", None, None).availability(),
        DatahubCatalogRefreshAvailability::NotInThisBuild
    );
}

/// **A credentialed venue names WHAT WOULD ARM IT, and says whether it is armed here.**
/// `docs/decisions/0066` decision 9.
///
/// ⚠ Mutation proof: make `DatahubCatalogRefreshAvailability::Credentialed`'s note return the shared sentence
/// alone (drop the `credential_note` append) and the last four assertions go red — the row
/// reads "this server will not" and stops, which is the *"this cannot be refreshed"* sentence
/// the record replaced. Invert `credential_note`'s branch and the middle two swap.
#[test]
fn a_credentialed_venue_names_the_act_and_whether_this_box_can_perform_it() {
    let without =
        DatahubCatalogRefreshAvailability::Credentialed { own_keys: false }.note("alpaca").unwrap();
    let with =
        DatahubCatalogRefreshAvailability::Credentialed { own_keys: true }.note("alpaca").unwrap();

    // The TRUNK is the server's own sentence, which names the ACT and no screen — it is
    // printed by a daemon too.
    for n in [&without, &with] {
        assert!(n.contains("vike-backend catalog refresh alpaca"), "{n}");
        assert!(n.contains("will not spend those on a client's request"), "{n}");
        // …and never a server switch, in either direction: nothing arms this at a server.
        assert!(!n.contains("VIKE_DATAHUB_VENUE_CATALOG"), "{n}");
        assert!(!n.contains("venue_catalog_off"), "{n}");
        assert!(!n.contains("0 instruments"), "never a count: {n}");
    }
    // …and the LOCAL half, which is a fact about this box and may name a local screen.
    assert!(without.contains("No `ALPACA` credentials are saved on this box"), "{without}");
    assert!(without.contains("Connections"), "it names what would arm it: {without}");
    assert!(with.contains("ARE saved on this box"), "{with}");
    assert!(!with.contains("Connections"), "an armed venue needs no setup step: {with}");
}

/// Exactly two arms may render a control, and every other arm carries a sentence naming the
/// venue — a disabled button with no explanation is the thing this screen exists to avoid.
#[test]
fn only_the_two_routed_arms_are_refreshable_and_the_rest_explain_themselves() {
    assert!(DatahubCatalogRefreshAvailability::Direct.refreshable());
    assert!(DatahubCatalogRefreshAvailability::ServerBacked.refreshable());
    assert!(DatahubCatalogRefreshAvailability::Direct.note("deribit").is_none());
    for a in [
        DatahubCatalogRefreshAvailability::QueryBacked,
        DatahubCatalogRefreshAvailability::Credentialed { own_keys: false },
        DatahubCatalogRefreshAvailability::Credentialed { own_keys: true },
        DatahubCatalogRefreshAvailability::NoBulkList { why: "no bulk market list" },
        DatahubCatalogRefreshAvailability::NotInThisBuild,
    ] {
        assert!(!a.refreshable(), "{a:?} must render no control");
        let note = a.note("alpaca").expect("a reason");
        assert!(note.len() > 20, "{a:?}: too thin to render: {note}");
        assert!(!note.contains("0 instruments"), "{a:?} must never read as a count: {note}");
    }
    // The two refusal arms render the SERVER-side sentence, so they name the venue.
    assert!(
        DatahubCatalogRefreshAvailability::Credentialed { own_keys: false }
            .note("oanda")
            .unwrap()
            .contains("oanda")
    );
    assert!(
        DatahubCatalogRefreshAvailability::NoBulkList { why: "no bulk market list" }
            .note("ibkr")
            .unwrap()
            .contains("ibkr")
    );
}

#[test]
fn the_budget_refuses_an_in_flight_and_a_just_refreshed_venue() {
    let mut r = catalog_row("deribit", Some(CatalogRoute::Direct), Some(CatalogMode::Enumerable));
    assert_eq!(refresh_block(&r, 100_000), None, "idle and routed ⇒ go");

    r.state = CatalogRefreshVenueState::InFlight { since_ms: 100_000 };
    assert_eq!(refresh_block(&r, 100_001), Some(CatalogRefreshBlock::InFlight));

    r.state = CatalogRefreshVenueState::Done {
        at_ms: 100_000,
        outcome: DatahubCatalogRefreshOutcome::Empty { kept: 0 },
    };
    assert_eq!(
        refresh_block(&r, 100_000 + REFRESH_COOLDOWN_MS - 1),
        Some(CatalogRefreshBlock::Cooldown { remaining_ms: 1 })
    );
    assert_eq!(
        refresh_block(&r, 100_000 + REFRESH_COOLDOWN_MS),
        None,
        "the cooldown ends, it does not latch"
    );

    let ibkr = catalog_row("ibkr", None, None);
    assert_matches!(
        refresh_block(&ibkr, 0),
        Some(CatalogRefreshBlock::Unavailable(
            DatahubCatalogRefreshAvailability::NoBulkList { .. }
        )),
        "a venue with no bulk list is refused before any budget question is asked"
    );
}

/// **A REFUSED attempt starts the same cooldown as any other**, so a routed venue whose server
/// said no cannot be re-asked faster than the server's own refill rate.
#[test]
fn a_refusal_spends_the_cooldown_like_any_other_completed_attempt() {
    let mut r = catalog_row("binance", Some(CatalogRoute::ServerBacked), None);
    r.state = CatalogRefreshVenueState::Done {
        at_ms: 100_000,
        outcome: DatahubCatalogRefreshOutcome::Refused { why: "not armed".into(), kept: 0 },
    };
    assert_eq!(
        refresh_block(&r, 100_000 + 1_000),
        Some(CatalogRefreshBlock::Cooldown { remaining_ms: REFRESH_COOLDOWN_MS - 1_000 })
    );
    // ...and the hover does not claim a refresh happened.
    let line = CatalogRefreshBlock::Cooldown { remaining_ms: 30_000 }.line("binance");
    assert!(!line.contains("just refreshed"), "{line}");
    assert!(line.contains("asked again in 31s"), "{line}");
}

/// A `ServerBacked` venue with no datahub resolved keeps its control, disabled, with the
/// sentence that names the fix — it CAN be refreshed, just not from a desktop with nothing to
/// ask. A `Direct` venue is unaffected by the dial.
#[test]
fn a_routed_venue_with_no_backend_is_blocked_by_name() {
    let mut r = catalog_row("binance", Some(CatalogRoute::ServerBacked), None);
    assert_eq!(refresh_block(&r, 0), None, "with a dial it is pressable");
    r.server = None;
    assert_eq!(refresh_block(&r, 0), Some(CatalogRefreshBlock::NoBackend));
    let line = CatalogRefreshBlock::NoBackend.line("binance");
    assert!(line.contains("config.datahub_addr"), "{line}");

    let mut direct =
        catalog_row("deribit", Some(CatalogRoute::Direct), Some(CatalogMode::Enumerable));
    direct.server = None;
    assert_eq!(refresh_block(&direct, 0), None, "a local fetch needs no datahub");
}

#[test]
fn the_stamp_label_reads_as_elapsed_time() {
    let stamp = CatalogCacheVenueStamp { venue: "v".into(), last_refreshed_ms: 0, count: 3 };
    assert_eq!(refreshed_label(None, 0), "never");
    assert_eq!(refreshed_label(Some(&stamp), 5_000), "just now");
    assert_eq!(refreshed_label(Some(&stamp), 30_000), "30s ago");
    assert_eq!(refreshed_label(Some(&stamp), 600_000), "10 min ago");
    assert_eq!(refreshed_label(Some(&stamp), 7_200_000), "2 h ago");
    assert_eq!(refreshed_label(Some(&stamp), 172_800_000), "2 d ago");
}
