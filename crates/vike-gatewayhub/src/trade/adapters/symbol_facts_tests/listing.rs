//! The public-list answer (binance, aster, bybit) and its keep rules: the refusal words, the kept listing, the failure memory, the single fetch.

use super::*;

#[test]
fn binance_and_aster_split_spot_from_the_perp_lane_by_the_p_suffix() {
    for venue in ["binance", "aster"] {
        let (list, _) = counting(binance_rows());
        let facts = SymbolPropertiesCache::new(list);
        let spot = facts.facts(venue, "SOLUSDT").expect("spot");
        assert_eq!((spot.properties.tick_size, spot.properties.step_size), (0.01, 0.001));
        assert_eq!(
            (spot.margin_mode, spot.margin_rate),
            (Some(vike_model::MarginMode::Cash), Some(1.0)),
            "{venue}: a spot pair is fully funded"
        );
        let perp = facts.facts(venue, "SOLUSDT.P").expect("perp");
        assert_eq!((perp.properties.tick_size, perp.properties.step_size), (0.001, 1.0));
        assert_eq!(perp.properties.min_notional, 5.0, "the row's own minimums travel");
        assert_eq!(perp.contract_value, None);
        assert_eq!(
            (perp.margin_mode, perp.margin_rate),
            (None, None),
            "{venue}: cross states nothing"
        );
        assert_eq!(facts.facts(venue, "solusdt.p").expect("case-insensitive"), perp);
    }
}

/// **A perpetual is its USER name `X.P`** (decision 0290): the linear `SOLUSDT.P` and the inverse `BTCUSD.P` are
/// answered from their own rows; the bare `SOLUSDT` is the spot pair, which this list does not carry.
#[test]
fn bybit_reads_a_perpetual_by_its_user_name() {
    let rows = vec![
        perp("bybit", "SOLUSDT", Margining::Linear, grid(0.001, 0.1)),
        Instrument::new(Venue::Bybit, "BTCUSD.P", "BTC", "USD", perp_inverse())
            .with_venue_word("InversePerpetual")
            .with_properties(grid(0.5, 1.0)),
    ];
    let (list, _) = counting(rows);
    let facts = SymbolPropertiesCache::new(list);
    let sol = facts.facts("bybit", "SOLUSDT.P").expect("linear perp");
    assert_eq!((sol.properties.tick_size, sol.properties.step_size), (0.001, 0.1));
    assert_eq!(sol.contract_value, None, "a linear perpetual is the default contract value");
    assert!(facts.facts("bybit", "SOLUSDT").is_err(), "the bare name is the spot pair");
    // Decision 0231: a coin-margined perpetual is admitted, as an INVERSE contract (one unit of quantity is one
    // USD of notional), where it used to be refused by name.
    let inverse = facts.facts("bybit", "BTCUSD.P").expect("a coin-margined perpetual is admitted");
    assert_eq!((inverse.properties.tick_size, inverse.properties.step_size), (0.5, 1.0));
    assert_eq!(
        inverse.contract_value.map(|v| (v.kind, v.per_unit)),
        Some((NotionalKind::Inverse, 1.0))
    );
    assert_eq!(inverse.margin_mode, None);
}

/// **A dated future is admitted under its USER name** (decision 0290: `ETHUSDT_371127`, the kept row of the venue's
/// `ETHUSDT-27NOV37`, whose key the venue's row carries), the contract is linear or inverse by its margining, and a
/// contract already delivered (the day its user name states) is refused in words (the venue closes every position at
/// delivery and this adapter does not fold that). Inside its last day it is admitted close-only: the bridge refuses
/// each opening order at send. The venue's own dated name is no user name.
#[test]
fn bybit_admits_a_dated_future_by_its_user_name_and_refuses_one_delivered() {
    crate::testkit::fixtures::hold_bybit_kept_rows();
    let rows = vec![
        dated("ETHUSDT-27NOV37", Margining::Linear, 2_142_921_600_000, grid(0.01, 0.01)),
        dated("ETHUSDT-01NOV26", Margining::Linear, 1_793_520_000_000, grid(0.01, 0.01)),
        dated("ETHUSDT-01JAN20", Margining::Linear, 1_577_865_600_000, grid(0.01, 0.01)),
        dated("BTCUSDZ37", Margining::Inverse, 2_145_340_800_000, grid(0.5, 1.0)),
    ];
    let (list, _) = counting(rows);
    let facts = SymbolPropertiesCache::new(list);
    let far = facts.facts("bybit", "ETHUSDT_371127").expect("a far dated linear future");
    assert_eq!((far.properties.tick_size, far.properties.step_size), (0.01, 0.01));
    assert_eq!(far.contract_value, None);
    assert_eq!(facts.facts("bybit", "ethusdt_371127").expect("case-insensitive"), far);

    let inverse = facts.facts("bybit", "BTCUSD_371225").expect("a far dated coin-margined future");
    assert_eq!(inverse.contract_value.map(|v| v.kind), Some(NotionalKind::Inverse));

    for symbol in ["ETHUSDT_261101", "ETHUSDT_200101"] {
        let err = facts.facts("bybit", symbol).expect_err("delivered");
        assert!(
            err.reason.contains("delivers in 0 h") && err.reason.contains("next one"),
            "{symbol}: {err}"
        );
    }
}

/// **A spot pair is the bare USER name** (decision 0290), answered `Cash` at a margin rate of 1 (fully funded, never
/// liquidated) on the SPOT row's grid; the perpetual of the same venue name is `DOGEUSDT.P`, its own row. A list that
/// carries only the perpetual has no pair to answer, and the old spot spelling `DOGEUSDT.S` is no name at all.
#[test]
fn bybit_reads_a_spot_pair_by_its_user_name_as_cash_and_keeps_the_perpetual_apart() {
    let rows = vec![
        spot("bybit", "DOGEUSDT", grid(0.00001, 0.1)),
        perp("bybit", "DOGEUSDT", Margining::Linear, grid(0.00001, 1.0)),
    ];
    let (list, _) = counting(rows);
    let facts = SymbolPropertiesCache::new(list);
    let pair = facts.facts("bybit", "DOGEUSDT").expect("the spot pair");
    assert_eq!((pair.properties.tick_size, pair.properties.step_size), (0.00001, 0.1));
    assert_eq!(pair.margin_mode, Some(vike_model::MarginMode::Cash));
    assert_eq!(pair.margin_rate, Some(1.0));
    assert_eq!(pair.contract_value, None);
    let perpetual = facts.facts("bybit", "DOGEUSDT.P").expect("the perpetual of the same name");
    assert_eq!(perpetual.properties.step_size, 1.0, "the perpetual's own grid, not the pair's");
    assert_eq!(perpetual.margin_mode, None);

    let err = facts.facts("bybit", "NOPEUSDT").expect_err("an unlisted pair");
    assert_eq!(err.code, SymbolPropertiesRefusalCode::NoInstrument, "{err}");
    assert!(
        err.reason.starts_with("bybit: no instrument NOPEUSDT in the venue's instrument list"),
        "{err}"
    );
    assert!(facts.facts("bybit", "DOGEUSDT.S").is_err(), "the old spot spelling");
    // Only the perpetual listed: the pair's name keys no row.
    let (list, _) = counting(vec![perp("bybit", "DOGEUSDT", Margining::Linear, grid(0.1, 1.0))]);
    assert!(SymbolPropertiesCache::new(list).facts("bybit", "DOGEUSDT").is_err());
}

#[test]
fn an_unknown_symbol_names_the_venue_the_symbol_and_the_lane() {
    let (list, _) = counting(binance_rows());
    let facts = SymbolPropertiesCache::new(list);
    let err = facts.facts("binance", "NOPEUSDT.P").expect_err("unknown");
    assert!(
        err.reason.starts_with(
            "binance: no instrument NOPEUSDT.P in the venue's instrument list (spot, USDS-M \
             perpetuals (TradFi included) and dated USDS-M futures that are TRADING"
        ),
        "{err}"
    );
    assert_eq!(
        err.code,
        SymbolPropertiesRefusalCode::NoInstrument,
        "an unknown symbol is gone, not a retry"
    );
    // Aster's list is its perpetuals: the old words.
    let err = facts.facts("aster", "NOPEUSDT.P").expect_err("unknown");
    assert_eq!(
        err.reason,
        "aster: no instrument NOPEUSDT.P in the venue's instrument list (spot and USDS-M \
         perpetuals)"
    );
    // The perp lane is not the spot lane: a bare symbol that only exists as a perp is unknown.
    let rows = vec![perp("bybit", "SOLUSDT", Margining::Linear, grid(0.1, 1.0))];
    let (list, _) = counting(rows);
    let err = SymbolPropertiesCache::new(list).facts("bybit", "ETHUSDT").expect_err("unknown");
    assert!(
        err.reason.starts_with("bybit: no instrument ETHUSDT in the venue's instrument list"),
        "{err}"
    );
}

#[test]
fn a_perp_that_is_not_linear_is_refused_with_the_venues_word() {
    let (list, _) = counting(binance_rows());
    let err = SymbolPropertiesCache::new(list).facts("binance", "COINUSD.P").expect_err("inverse");
    assert_eq!(err.code, SymbolPropertiesRefusalCode::Verdict, "{err}");
    assert!(err.reason.contains("not a linear perpetual"), "{err}");
}

#[test]
fn a_missing_tick_or_step_is_refused_naming_which() {
    let (list, _) = counting(binance_rows());
    let facts = SymbolPropertiesCache::new(list);
    let tick = facts.facts("binance", "NOTICKUSDT.P").expect_err("no tick");
    assert!(tick.reason.contains("no tick size"), "{tick}");
    let step = facts.facts("binance", "NOSTEPUSDT.P").expect_err("no step");
    assert!(step.reason.contains("no step size"), "{step}");
}

#[test]
fn another_venue_keeps_the_default_answer_and_asks_nothing() {
    let (list, calls) = counting(binance_rows());
    let facts = SymbolPropertiesCache::new(list);
    // oanda included: its fences (the account's currency, what the adapter writes) are its spec's,
    // so a PUBLIC source of oanda rows answers nothing.
    for venue in ["ctrader", "oanda"] {
        let err = facts.facts(venue, "EUR_USD").expect_err("not served");
        assert_eq!(err, verdict(NOT_ANSWERED), "{venue}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_fresh_listing_is_not_fetched_again_and_a_stale_one_is() {
    let (list, calls) = counting(binance_rows());
    let facts = SymbolPropertiesCache::with_ttl(list, Duration::from_secs(3600));
    for _ in 0..3 {
        facts.facts("binance", "SOLUSDT").expect("spot");
        facts.facts("binance", "SOLUSDT.P").expect("perp");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one listing served six asks");
    facts.facts("aster", "SOLUSDT").expect("another venue lists for itself");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let (list, calls) = counting(binance_rows());
    let stale = SymbolPropertiesCache::with_ttl(list, Duration::ZERO);
    stale.facts("binance", "SOLUSDT").expect("first");
    stale.facts("binance", "SOLUSDT").expect("second");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "a listing past its keep time is fetched again");
}

#[test]
fn a_failed_listing_is_remembered_briefly_and_is_not_a_kept_listing() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let list: InstrumentList = Arc::new(move |_venue| {
        if seen.fetch_add(1, Ordering::SeqCst) == 0 {
            Err("HTTP 503".to_string())
        } else {
            Ok(Vec::new())
        }
    });
    // A zero failure memory: every ask fetches, and neither answer is kept as a listing.
    let facts = SymbolPropertiesCache::with_ttls(list, Duration::from_secs(3600), Duration::ZERO);
    let failed = facts.facts("binance", "SOLUSDT").expect_err("failed");
    assert_eq!(
        failed.reason,
        "binance: the venue's instrument list could not be fetched: HTTP 503"
    );
    assert_eq!(
        failed.code,
        SymbolPropertiesRefusalCode::ListUnavailable,
        "a failed fetch is not a verdict on the symbol"
    );
    let empty = facts.facts("binance", "SOLUSDT").expect_err("empty");
    assert!(empty.reason.contains("came back empty"), "{empty}");
    assert_eq!(empty.code, SymbolPropertiesRefusalCode::ListEmpty, "{empty}");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "neither answer was kept");
}

/// The negative cache: a venue that just failed is not asked again within [`FAILED_TTL`], however many
/// orders and previews arrive, and the next ask after it fetches afresh.
#[test]
fn a_flood_against_a_failing_venue_costs_one_fetch() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let list: InstrumentList = Arc::new(move |_venue| {
        seen.fetch_add(1, Ordering::SeqCst);
        Err("HTTP 429".to_string())
    });
    let facts = SymbolPropertiesCache::new(list);
    for _ in 0..50 {
        assert_eq!(
            facts.facts("binance", "SOLUSDT").expect_err("rate limited").reason,
            "binance: the venue's instrument list could not be fetched: HTTP 429"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1, "fifty asks, one fetch");
    facts.facts("aster", "SOLUSDT").expect_err("another venue is asked for itself");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let patient = SymbolPropertiesCache::with_ttls(
        Arc::new(|_: &str| Err("down".to_string())),
        Duration::from_secs(60),
        Duration::ZERO,
    );
    patient.facts("binance", "SOLUSDT").expect_err("down");
    patient.facts("binance", "SOLUSDT").expect_err("down again");
}

#[test]
fn concurrent_askers_share_one_fetch() {
    let (list, calls) = counting(binance_rows());
    let slow: InstrumentList = {
        let inner = list;
        Arc::new(move |venue| {
            std::thread::sleep(Duration::from_millis(100));
            inner(venue)
        })
    };
    let facts = Arc::new(SymbolPropertiesCache::new(slow));
    let askers: Vec<_> = (0..4)
        .map(|_| {
            let facts = Arc::clone(&facts);
            std::thread::spawn(move || facts.facts("binance", "SOLUSDT").is_ok())
        })
        .collect();
    assert!(askers.into_iter().all(|a| a.join().expect("asker")));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
