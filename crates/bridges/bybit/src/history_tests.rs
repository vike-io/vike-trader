use super::*;
use vike_bridge_core::pacer::remaining_pages;
use vike_data::source::{PageWalkStuck, page_walk_backward};

use crate::instrument::listing::PerpListing;
use crate::refusals::{RefusalBybitHistory, RefusalBybitHistoryId};

/// The walk's error for a page that does not move `end`, in the shared sentence.
fn stuck(at: PageWalkStuck) -> String {
    at.text(VENUE.word(), "BTCUSDT", "1m")
}
use vike_bridge_core::klines::kline_to_bar;
use vike_model::AssetClass;

/// The release seed's kline source: the bases a fresh box's rows hold.
fn seeded() -> KlineSourceBybit {
    KlineSourceBybit::from_urls(&VenueUrls::seed(VENUE.word()))
        .expect("the seed holds bybit's public rows")
}

/// The kline base the seed's `live` `history` row holds.
fn history() -> String {
    seeded().history
}

/// The seed's bases ARE the host the constants this replaced held (`https://api.bybit.com`), so the
/// byte pins below prove the dialled URLs unchanged; the funding source and the listings read it too.
#[test]
fn the_seed_holds_the_one_public_rest_host() {
    let klines = seeded();
    assert_eq!(klines.history, "https://api.bybit.com");
    assert_eq!(klines.listings, "https://api.bybit.com");
    let funding =
        FundingRateSourceBybit::from_urls(&VenueUrls::seed(VENUE.word())).expect("seeded");
    assert_eq!(funding.base, "https://api.bybit.com");
    let refused =
        KlineSourceBybit::from_urls(&VenueUrls::default()).expect_err("no rows, no source");
    assert!(refused.to_string().contains("no address row"), "{refused}");
    assert!(FundingRateSourceBybit::from_urls(&VenueUrls::default()).is_err());
}

/// What the venue's listings said, spelled at the call site so each routing test declares the
/// FACTS it is routing on rather than inheriting a default.
fn listed(bare_is_ambiguous: bool, perp_book: PerpListing) -> PerpListingAnswer {
    PerpListingAnswer { bare_is_ambiguous, perp_book }
}

/// The FETCHER's own routing decision — the gate the URL-shaping tests cannot provide, because
/// they build a URL from `rest_category` directly and that helper was already perp-capable
/// before this fix. Re-pinning `fetch_klines_range` to `CATEGORY` fails HERE.
///
/// ⚠ The `.P` suffix says PERPETUAL. WHICH perpetual book is the venue's answer, injected here
/// as [`PerpListing`] — see [`route_target`]'s ⚠.
#[test]
fn range_target_routes_a_perp_symbol_to_linear_with_the_suffix_stripped() {
    assert_eq!(
        route_target("BTCUSDT.P", None, listed(false, PerpListing::Linear)).unwrap(),
        (Category::Linear, "BTCUSDT")
    );
}

/// **THE PHASE-4 ROUTE, and the one assertion the whole branch exists for.** A symbol the venue
/// lists on `category=inverse` reaches `category=inverse` — through a CLAIM, through the `.P`
/// suffix, and through both together. Nothing here reads the symbol's shape: flip the injected
/// [`PerpListing`] and the same three calls answer `linear`.
///
/// ⚠ This is the test the mutation proof targets. `rest_category` falling back to `"linear"`
/// for [`Category::Inverse`] reddens it, and so does `route_target` dropping arm 5.
#[test]
fn an_inverse_listed_perpetual_routes_to_the_inverse_category() {
    let inverse = listed(true, PerpListing::Inverse);
    assert_eq!(
        route_target("BTCUSD", Some(AssetClass::CryptoPerp), inverse).unwrap(),
        (Category::Inverse, "BTCUSD"),
        "a CryptoPerp claim on a symbol the venue lists inverse must reach the inverse book"
    );
    assert_eq!(
        route_target("BTCUSD.P", None, inverse).unwrap(),
        (Category::Inverse, "BTCUSD"),
        "the suffix says PERPETUAL and the VENUE says which perpetual book"
    );
    assert_eq!(
        route_target("BTCUSD.P", Some(AssetClass::CryptoPerp), inverse).unwrap(),
        (Category::Inverse, "BTCUSD")
    );
    // ...and the category the URL is actually built from.
    assert_eq!(Category::Inverse.wire(), "inverse");

    // The SAME symbol with the SAME claim, routed by a DIFFERENT venue listing. This is what
    // makes the assertion above about the listing rather than about `BTCUSD`.
    assert_eq!(
        route_target("BTCUSD", Some(AssetClass::CryptoPerp), listed(true, PerpListing::Linear))
            .unwrap(),
        (Category::Linear, "BTCUSD")
    );
}

/// ⚠ **26 of the venue's 28 inverse listings have no spot twin at all** (MEASURED 2026-09-16:
/// `spot ∩ inverse` = `{BTCUSD, ETHUSD}`), so for them there is nothing ambiguous and a caller
/// must not be asked to name anything. A bare, unclaimed, UNAMBIGUOUS symbol still routes to
/// spot — bybit lists no bare `XRPUSD` spot pair, so that is a venue-side rejection by name —
/// while the perpetual spellings reach the inverse book with no ceremony.
#[test]
fn an_inverse_only_symbol_needs_no_claim_to_reach_its_book() {
    let inverse_only = listed(false, PerpListing::Inverse);
    assert_eq!(
        route_target("XRPUSD.P", None, inverse_only).unwrap(),
        (Category::Inverse, "XRPUSD")
    );
    assert_eq!(
        route_target("XRPUSD", Some(AssetClass::CryptoPerp), inverse_only).unwrap(),
        (Category::Inverse, "XRPUSD")
    );
    assert_eq!(
        route_target("XRPUSD", None, inverse_only).unwrap(),
        (Category::Spot, "XRPUSD"),
        "a BARE symbol is still a spot claim: the perp book is only consulted for a perp"
    );
}

/// A symbol the venue lists under BOTH derivative categories is REFUSED, not guessed. Empty on
/// the live venue today — which is what makes this a gate on the measurement rather than a
/// restatement of it.
#[test]
fn a_symbol_in_both_derivative_books_is_refused() {
    let err = route_target("BOTHUSD.P", None, listed(false, PerpListing::Both))
        .expect_err("two derivative books, no claim that separates them");
    assert_eq!(err, RefusalBybitHistory::BothDerivativeBooks { wire: "BOTHUSD".into() });
    // A CLAIM does not rescue it either: `CryptoPerp` is what is already ambiguous here.
    assert!(
        route_target("BOTHUSD", Some(AssetClass::CryptoPerp), listed(false, PerpListing::Both))
            .is_err()
    );
}

/// A symbol the venue lists in NEITHER derivative category routes to `linear` — byte-identical
/// to this crate's behaviour before the lookup existed, so a typo keeps failing at the venue by
/// NAME rather than acquiring a new local failure mode. The variant is separate from
/// `PerpListing::Linear` so "never measured" is legible in a stack trace.
#[test]
fn an_unlisted_perpetual_keeps_todays_linear_route() {
    assert_eq!(
        route_target("NOSUCHUSDT.P", None, PerpListingAnswer::unconsulted()).unwrap(),
        (Category::Linear, "NOSUCHUSDT")
    );
}

/// A bare symbol the venue does NOT list under inverse still resolves the spot category and is
/// passed through untouched.
///
/// ⚠ **This is the 290-symbol case and it must never be refused.** MEASURED 2026-09-16: bybit
/// lists 290 symbols under both spot and LINEAR, and bare→spot is correct for every one of them
/// — the linear perp already has its own `.P` spelling. `crates/bridges/bybit/src/instrument/listing.rs`
/// carries the predicate that keeps them out of the refusal.
#[test]
fn range_target_routes_a_bare_symbol_to_spot_unchanged() {
    assert_eq!(
        route_target("BTCUSDT", None, listed(false, PerpListing::Unlisted)).unwrap(),
        (Category::Spot, "BTCUSDT")
    );
}

/// **THE PHASE-0 REFUSAL, asserted with no network I/O at all** — `bare_is_ambiguous` is the
/// injected half, which is exactly what `range_target`'s extraction exists for.
///
/// The MEASURED case: bybit lists `BTCUSD` as a Trading spot pair and a Trading inverse
/// perpetual, the spot tape is vestigial, and before this the guess was silent.
#[test]
fn an_unclaimed_ambiguous_bare_symbol_is_refused_rather_than_guessed() {
    let err = route_target("BTCUSD", None, listed(true, PerpListing::Inverse))
        .expect_err("an ambiguous bare symbol with no claim must not route");
    assert_eq!(err, RefusalBybitHistory::AmbiguousBareSymbol { wire: "BTCUSD".into() });
}

/// ⚠ **The refusal must not recommend the suffix as the way to reach an inverse book.** That
/// spelling works today by the venue's leniency plus `USD` rather than `USDT` being the quote
/// asset — the implicit encoding 0061 exists to remove — so the message says what `.P` actually
/// means and points at the CLASS instead. This test is what stops a later "helpful" edit turning
/// the signpost back into the bug.
#[test]
fn the_refusal_does_not_sell_the_perp_suffix_as_an_inverse_selector() {
    let err =
        route_target("BTCUSD", None, listed(true, PerpListing::Inverse)).expect_err("refused");
    assert_eq!(err.id(), RefusalBybitHistoryId::AmbiguousBareSymbol);
    // The declared sentence corrects the suffix's meaning, and never offers the suffixed spelling: naming it as the
    // answer would recommend relying on quote-asset shape plus venue leniency.
    let template = err.template();
    assert!(
        template.contains("says PERPETUAL, not inverse") && !template.contains("BTCUSD.P"),
        "the message must correct the suffix's meaning rather than recommend it: {template}"
    );
}

/// **A CLAIM ends the ambiguity — there is nothing left to refuse.** The same symbol, the same
/// venue answer, routed both ways by what the caller named.
///
/// ⚠ The perp half now lands on `inverse` rather than `linear`, and that is the WHOLE phase-4
/// change in one line: before, a `CryptoPerp` claim on this symbol was served the right tape
/// only because bybit resolves a `category=linear` request for it leniently.
#[test]
fn a_claim_resolves_the_ambiguous_symbol_both_ways() {
    assert_eq!(
        route_target("BTCUSD", Some(AssetClass::CryptoPerp), listed(true, PerpListing::Inverse))
            .unwrap(),
        (Category::Inverse, "BTCUSD")
    );
    assert_eq!(
        route_target("BTCUSD", Some(AssetClass::CryptoSpot), listed(true, PerpListing::Inverse))
            .unwrap(),
        (Category::Spot, "BTCUSD")
    );
}

/// A class this venue's kline path cannot address is REFUSED rather than coerced onto a
/// category. `vike_catalog::addressing_for` is the authority, so this fails if that row shrinks.
#[test]
fn a_class_this_venue_cannot_address_is_refused() {
    for class in [AssetClass::Equity, AssetClass::Fx, AssetClass::Option] {
        let err = route_target("BTCUSDT", Some(class), PerpListingAnswer::unconsulted())
            .expect_err("a class this venue cannot address must be refused, not coerced");
        assert_eq!(err.id(), RefusalBybitHistoryId::ClassNotAddressed, "{err}");
    }
    // ...and the two it CAN address are not refused.
    for class in [AssetClass::CryptoSpot, AssetClass::CryptoPerp] {
        assert!(
            route_target("BTCUSDT", Some(class), PerpListingAnswer::unconsulted()).is_ok(),
            "{class:?}"
        );
    }
}

/// Two claims that disagree — a `.P` symbol claimed as spot — is refused rather than one of them
/// silently winning.
#[test]
fn a_claim_contradicting_the_suffix_is_refused() {
    let err =
        route_target("BTCUSDT.P", Some(AssetClass::CryptoSpot), PerpListingAnswer::unconsulted())
            .expect_err("a suffix and a spot claim disagree");
    assert_eq!(
        err,
        RefusalBybitHistory::SuffixContradictsClaim {
            symbol: "BTCUSDT.P".into(),
            suffix: vike_venues::PERP_SUFFIX,
            class: AssetClass::CryptoSpot,
        }
    );
    // ...and the agreeing combination routes.
    assert_eq!(
        route_target("BTCUSDT.P", Some(AssetClass::CryptoPerp), listed(false, PerpListing::Linear))
            .unwrap(),
        (Category::Linear, "BTCUSDT")
    );
}

/// The venue id this module looks its addressing row up by must be the one the catalog provider
/// answers with — two literals, pinned equal, because the row this routes on is keyed on it and
/// a typo would silently reach `VenueAddressing::UNCLASSIFIED`.
#[test]
fn the_venue_id_is_the_one_the_catalog_answers_with() {
    use vike_catalog::CatalogProvider;
    let catalog = crate::catalog::CatalogProviderBybit::from_urls(&VenueUrls::seed(VENUE.word()))
        .expect("seeded");
    assert_eq!(VENUE.word(), catalog.venue());
    assert_ne!(
        vike_catalog::addressing_for(VENUE.word()),
        vike_catalog::VenueAddressing::UNCLASSIFIED,
        "this venue must have a NAMED addressing row, or `must_claim` answers from the \
             refusing fallback rather than from a measurement"
    );
    assert!(
        vike_catalog::addressing_for(VENUE.word()).must_claim(),
        "bybit's row is the measured ambiguity — if this flips, the instrument-list read below \
             stops happening and the refusal is dead code"
    );
}

/// A `.P` symbol and a claimed symbol are never refused for AMBIGUITY, which is how
/// `range_target` skips the spot-collision lookup entirely for them.
///
/// ⚠ **This test's scope shrank, and that is worth saying rather than quietly editing.** It used
/// to prove a `.P` symbol needed NO listing read at all. Phase 4 made a perpetual claim consult
/// the venue for its BOOK, so what survives is the narrower and still load-bearing claim: the
/// `bare_is_ambiguous` half changes nothing for a suffix or a claim. The cost of the other half
/// is argued at `crates/bridges/bybit/src/instrument/listing.rs`'s "What it costs".
#[test]
fn a_suffix_or_a_claim_needs_no_ambiguity_answer() {
    // ⚠ **THE NO-REGRESSION ASSERTION for the one spelling that already worked.** `BTCUSD.P`
    // reached the perpetual's tape before any of this landed and must keep doing so — the
    // refusal above is scoped to the caller who named NOTHING, and a suffix is a name.
    //
    // What CHANGED under it is the reason: this used to resolve `category=linear` and be rescued
    // by the venue's leniency, and now it resolves `category=inverse` because the venue lists
    // the symbol there. The spelling is still not RECOMMENDED anywhere an operator reads — `.P`
    // says PERPETUAL, and the class (or the picker's perp row) is the way to mean one.
    let inverse = listed(true, PerpListing::Inverse);
    assert_eq!(route_target("BTCUSD.P", None, inverse).unwrap(), (Category::Inverse, "BTCUSD"));
    assert!(route_target("BTCUSD", Some(AssetClass::CryptoSpot), inverse).is_ok());
    // ...and the ambiguity flag genuinely changes nothing for either.
    assert_eq!(
        route_target("BTCUSD.P", None, listed(true, PerpListing::Inverse)).unwrap(),
        route_target("BTCUSD.P", None, listed(false, PerpListing::Inverse)).unwrap()
    );
    assert_eq!(
        route_target("BTCUSD", Some(AssetClass::CryptoSpot), listed(true, PerpListing::Inverse))
            .unwrap(),
        route_target("BTCUSD", Some(AssetClass::CryptoSpot), listed(false, PerpListing::Inverse))
            .unwrap()
    );
}

/// A previous run's record, shaped like the MEASURED sibling page (the CI box, 2026-08-04, okx:
/// ~480 ms). `budget_per_min: None` because this venue publishes none — which is also what
/// confines the record to another fallback pacer.
fn bybit_record(request_ms: u64) -> PaceSample {
    PaceSample { request_ms, per_request_weight: 1.0, budget_per_min: None, samples: 20 }
}

/// ⚠ THE load-bearing test of this change: the pager MEASURES and the delay does not move.
/// [`PAGE_DELAY`] is what the walk slept before the pacer existed, and it is bit-for-bit what
/// `next_delay()` answers after — unseeded, seeded, and after observations at every scale.
///
/// Asserted against the CONST rather than a literal `200`, so retuning the constant (a separate
/// change, with its own measurement) moves this test with it instead of leaving it stale.
#[test]
fn the_pager_measures_but_never_changes_the_page_delay() {
    vike_bridge_core::policy_pins::assert_the_pager_never_changes_its_fixed_delay(
        |seed| kline_page_pacer(VENUE.word(), PAGE_DELAY, seed),
        PAGE_DELAY,
        &bybit_record(480),
        "bybit",
    );
}

/// What the measurement BUYS: 30 days of 1m klines is 43 of Bybit's 1000-row pages, whose real
/// cost is ~20s of request time on top of 8.6s of sleep — a number the 200ms constant alone
/// could never have produced, and the one the pager's ETA line now prints after page one.
#[test]
fn a_measured_page_yields_the_eta_the_fixed_delay_could_not() {
    let mut p = kline_page_pacer(VENUE.word(), PAGE_DELAY, None);
    p.observe_request(None, Duration::from_millis(480));
    let month = 30 * 86_400_000i64;
    let pages = remaining_pages(month, "1m", MAX_LIMIT).expect("1m parses");
    assert_eq!(pages, 43, "30 days of 1m klines at 1000 rows/page");
    let eta = p.eta(pages).expect("a timed page yields an ETA");
    // 43 x (480ms + 200ms) = 29.24s. The sleep-only view would have claimed 8.6s.
    assert!(
        eta > Duration::from_millis(29_000) && eta < Duration::from_millis(29_500),
        "expected ~29s for the measured shape, got {eta:?}"
    );
    // A SEEDED pacer answers the same before page one has even been fetched.
    assert_eq!(
        kline_page_pacer(VENUE.word(), PAGE_DELAY, Some(&bybit_record(480))).eta(pages),
        Some(eta)
    );
    // ...and this run, having measured, hands its own observation back out to be persisted.
    let m = p.measured().expect("a fixed pager still times its pages");
    assert_eq!(m.request_ms, 480);
    assert_eq!(m.budget_per_min, None, "nothing discovered ⇒ nothing claimed");
    assert!(m.is_usable());
}

/// A minimal newest-first V5 envelope with two klines (so the reversal is exercised).
const TWO_ROWS: &str = r#"{"retCode":0,"retMsg":"OK","result":{"category":"spot","symbol":"BTCUSDT","list":[
        ["1700000060000","27010.25","27100.00","27000.00","27080.10","8.10000000","219000.00"],
        ["1700000000000","27000.10","27050.50","26980.00","27010.25","12.34567800","333012.50"]
    ]},"retExtInfo":{},"time":1700000200000}"#;

#[test]
fn parse_reverses_to_ascending_and_maps_exactly() {
    let bars = parse_bybit_klines(TWO_ROWS).unwrap();
    assert_eq!(bars.len(), 2);
    // newest-first list → ascending bars: the LAST list row is bars[0].
    assert_eq!(bars[0].timestamp, 1_700_000_000_000);
    assert_eq!(bars[1].timestamp, 1_700_000_060_000);
    assert!(bars[0].timestamp < bars[1].timestamp, "ascending by startTime after reversal");
    assert_eq!(bars[0].open.to_bits(), 27000.10_f64.to_bits());
    assert_eq!(bars[0].high.to_bits(), 27050.50_f64.to_bits());
    assert_eq!(bars[0].low.to_bits(), 26980.00_f64.to_bits());
    assert_eq!(bars[0].close.to_bits(), 27010.25_f64.to_bits());
    assert_eq!(bars[0].volume.to_bits(), 12.345678_f64.to_bits());
    assert!(bars[0].symbol.is_none());
}

#[test]
fn parse_empty_list_is_empty() {
    let body = r#"{"retCode":0,"retMsg":"OK","result":{"category":"spot","symbol":"BTCUSDT","list":[]},"retExtInfo":{},"time":1}"#;
    assert!(parse_bybit_klines(body).unwrap().is_empty());
}

#[test]
fn parse_nonzero_retcode_errors() {
    let body = r#"{"retCode":10001,"retMsg":"params error","result":{},"retExtInfo":{},"time":1}"#;
    let refusal =
        RefusalBybitHistory::KlinesRetCode { code: Some(10001), msg: "params error".into() };
    assert_eq!(parse_bybit_klines(body), Err(refusal.to_string()));
}

#[test]
fn parse_rejects_short_row() {
    let body =
        r#"{"retCode":0,"retMsg":"OK","result":{"list":[["1700000000000","1","2","3"]]},"time":1}"#;
    assert!(parse_bybit_klines(body).is_err());
}

/// Every arm, verbatim, and the refusal's words.
#[test]
fn interval_code_maps_or_errors() {
    for (interval, code) in [
        ("1m", "1"),
        ("3m", "3"),
        ("5m", "5"),
        ("15m", "15"),
        ("30m", "30"),
        ("1h", "60"),
        ("2h", "120"),
        ("4h", "240"),
        ("6h", "360"),
        ("12h", "720"),
        ("1d", "D"),
        ("1w", "W"),
        ("1M", "M"),
    ] {
        assert_eq!(interval_code(interval), Ok(code), "{interval}");
    }
    for refused in ["7s", "1s", "3d", "8h", "1H", "1D", ""] {
        let want = RefusalBybitHistory::UnsupportedInterval { interval: refused.to_string() };
        assert_eq!(interval_code(refused), Err(want), "{refused:?}");
    }
}

#[test]
fn klines_url_has_category_and_bounds() {
    let url = klines_url(&history(), CATEGORY, "BTCUSDT", "1", 10, 20, 1000);
    assert_eq!(
        url,
        "https://api.bybit.com/v5/market/kline?category=spot&symbol=BTCUSDT&interval=1&start=10&end=20&limit=1000"
    );
}

/// The perp suffix selects a derivative category AND is stripped from the wire symbol. The
/// BOOK comes from the venue's listings (`route_target` arm 5), so both are asserted here.
#[test]
fn perp_suffix_selects_a_derivative_category_and_strips_the_wire_symbol() {
    let (wire, perp) = vike_venues::split_perp("BTCUSDT.P");
    assert_eq!(wire, "BTCUSDT");
    assert!(perp);
    let url = klines_url(&history(), Category::Linear.wire(), wire, "1", 10, 20, 1000);
    assert!(url.contains("category=linear"), "a linear-listed perp must use linear: {url}");
    assert!(url.contains("symbol=BTCUSDT&"), "the .P must not reach the wire: {url}");
    assert!(!url.contains(".P"), "the .P must not reach the wire: {url}");
}

/// ⚠ **The third category, spelled all the way to the URL.** This is the assertion that fails if
/// [`rest_category`]'s `Inverse` arm is re-pinned to `"linear"` — the URL builder and the
/// routing decision share one enum, so neither can drift from the other.
#[test]
fn an_inverse_route_builds_an_inverse_url() {
    let (wire, perp) = vike_venues::split_perp("BTCUSD.P");
    assert!(perp);
    let url = klines_url(&history(), Category::Inverse.wire(), wire, "1", 10, 20, 1000);
    assert_eq!(
        url,
        "https://api.bybit.com/v5/market/kline?category=inverse&symbol=BTCUSD&interval=1&start=10&end=20&limit=1000"
    );
    assert_eq!(Category::Inverse.wire(), "inverse");
    assert_ne!(
        Category::Inverse.wire(),
        Category::Linear.wire(),
        "the two derivative books must not collapse to one category string"
    );
}

/// A bare symbol is unchanged — spot URLs stay byte-identical to the pre-change form.
#[test]
fn a_bare_symbol_still_builds_the_spot_url() {
    let (wire, perp) = vike_venues::split_perp("BTCUSDT");
    assert!(!perp);
    assert_eq!(
        klines_url(&history(), Category::Spot.wire(), wire, "1", 10, 20, 1000),
        "https://api.bybit.com/v5/market/kline?category=spot&symbol=BTCUSDT&interval=1&start=10&end=20&limit=1000"
    );
}

// ---- the end-anchored truncation trap (module doc, point 4) --------------------------------

const MIN: i64 = 60_000;
const T0: i64 = 1_700_000_000_000;
/// 2.5 pages at the 1000-row cap — enough that a single-page test would pass while the window
/// came back 60% empty.
const BARS: i64 = 2_500;

fn synthetic_bar(ts: i64) -> Bar {
    kline_to_bar(ts, 100.0, 101.0, 99.0, 100.5, 1.0)
}

/// One page from a fake venue that behaves EXACTLY like Bybit's `/v5/market/kline`: it **ignores
/// `start` entirely** and answers the newest [`MAX_LIMIT`] klines at or below `page_end`, out of
/// a synthetic series of [`BARS`] one-minute klines beginning at [`T0`].
///
/// Returned ASCENDING — i.e. already reversed, exactly what [`bars_from_envelope`] hands the
/// walk — so these tests cannot accidentally paper over a double-reverse. The newest-first RAW
/// order is covered separately by `the_walk_is_independent_of_wire_order_within_a_page`.
fn end_anchored_page(page_end: i64) -> Vec<Bar> {
    if page_end < T0 {
        return Vec::new(); // older than the series' first kline
    }
    let newest_i = ((page_end - T0) / MIN).min(BARS - 1);
    let oldest_i = (newest_i - MAX_LIMIT as i64 + 1).max(0);
    (oldest_i..=newest_i).map(|i| synthetic_bar(T0 + i * MIN)).collect()
}

/// THE load-bearing test: a multi-page window over a venue that reproduces the live failure.
///
/// The pre-fix forward pager walked `start` upward, so its FIRST request came back at the far
/// END of the window, the cursor jumped past `end_ms`, and the loop exited after one page —
/// MEASURED on the CI box 2026-08-04 as 1,001 rows for a 43,200-minute request. A single-page test
/// cannot see any of that; this one fails outright against the old pager.
#[test]
fn the_walk_goes_backward_and_returns_a_multi_page_window_whole() {
    let start = T0;
    let end = T0 + (BARS - 1) * MIN;

    // First prove the FAKE really is faithful: one end-anchored request for the whole window
    // answers only the newest cap-many rows, and its oldest row is nowhere near `start`.
    let naive = end_anchored_page(end);
    assert_eq!(naive.len(), MAX_LIMIT, "the venue truncates to its cap");
    assert_eq!(
        naive[0].timestamp,
        T0 + (BARS - MAX_LIMIT as i64) * MIN,
        "the newest page only — this is the truncation signature"
    );
    assert!(
        naive[0].timestamp > start,
        "the requested start is ignored; the older tail is dropped"
    );

    let mut pages = 0usize;
    let bars = page_walk_backward::<Bar, String>(start, end, stuck, |page_end| {
        pages += 1;
        assert!(pages < 100, "runaway walk");
        Ok(end_anchored_page(page_end))
    })
    .expect("walk");

    assert_eq!(pages, 3, "2500 klines at a 1000-row cap is three pages");
    assert!(bars.len() > MAX_LIMIT, "strictly more than one end-anchored page");
    assert_eq!(bars.len(), BARS as usize, "the window must come back WHOLE");
    assert_eq!(bars.first().expect("non-empty").timestamp, start, "reaches the requested start");
    assert_eq!(bars.last().expect("non-empty").timestamp, end, "reaches the requested end");
    assert!(
        bars.windows(2).all(|w| w[0].timestamp < w[1].timestamp),
        "ascending and de-duplicated"
    );
    for (i, b) in bars.iter().enumerate() {
        assert_eq!(
            b.timestamp,
            T0 + i as i64 * MIN,
            "contiguous — no gap at the page seams (i={i})"
        );
    }
}

/// The double-reverse guard: `vike_data::source::page_walk_backward` keys off the page MINIMUM, not its first or last
/// element, so the same window comes back identically whether pages arrive ascending (what
/// [`bars_from_envelope`] produces) or newest-first (Bybit's raw `result.list` order). An
/// implementation that read `page[0].ts` or `page.last()` would walk the wrong direction on one
/// of the two and fail here.
#[test]
fn the_walk_is_independent_of_wire_order_within_a_page() {
    let start = T0;
    let end = T0 + (BARS - 1) * MIN;
    let ascending =
        page_walk_backward::<Bar, String>(start, end, stuck, |pe| Ok(end_anchored_page(pe)))
            .expect("asc walk");
    let newest_first = page_walk_backward::<Bar, String>(start, end, stuck, |pe| {
        let mut p = end_anchored_page(pe);
        p.reverse(); // Bybit's RAW result.list order, before `bars_from_envelope` reverses it
        Ok(p)
    })
    .expect("desc walk");

    assert_eq!(ascending.len(), BARS as usize);
    assert_eq!(ascending.len(), newest_first.len(), "same window either way");
    assert!(
        ascending.iter().zip(&newest_first).all(|(a, b)| a.timestamp == b.timestamp),
        "identical ts sequence regardless of intra-page wire order"
    );
    assert_eq!(newest_first.first().expect("non-empty").timestamp, start);
}

/// A venue that keeps answering the SAME newest block regardless of `end` must stop, not spin, and
/// (owner ruling H-D6) the stop is an ERROR naming the point, never the two klines as a short success.
#[test]
fn a_non_advancing_cursor_stops_with_an_error_instead_of_looping_forever() {
    let mut pages = 0usize;
    let err = page_walk_backward::<Bar, String>(T0, T0 + 10 * MIN, stuck, |_page_end| {
        pages += 1;
        assert!(pages < 50, "the walk must not loop forever on a stuck cursor");
        // Always the same block, ignoring `page_end` entirely.
        Ok(vec![synthetic_bar(T0 + 9 * MIN), synthetic_bar(T0 + 10 * MIN)])
    })
    .expect_err("a page that does not move `end` fails the walk");
    assert_eq!(pages, 2, "one page, then one whose oldest failed to move — then stop");
    assert_eq!(err, stuck(PageWalkStuck::Backward { end_ms: T0 + 9 * MIN - 1 }));
}

/// Cross-page overlap is deduped, out-of-window klines are clipped, and the result is sorted.
#[test]
fn pages_are_deduped_sorted_and_clipped_to_the_window() {
    let start = T0 + 2 * MIN;
    let end = T0 + 4 * MIN;
    let mut call = 0usize;
    let bars = page_walk_backward::<Bar, String>(start, end, stuck, |_page_end| {
        call += 1;
        Ok(match call {
            // newest page: carries one kline ABOVE the window end
            1 => vec![
                synthetic_bar(T0 + 3 * MIN),
                synthetic_bar(T0 + 4 * MIN),
                synthetic_bar(T0 + 5 * MIN),
            ],
            // older page: overlaps T0+3MIN and reaches BELOW the window start
            2 => vec![
                synthetic_bar(T0 + MIN),
                synthetic_bar(T0 + 2 * MIN),
                synthetic_bar(T0 + 3 * MIN),
            ],
            _ => Vec::new(),
        })
    })
    .expect("walk");
    let ts: Vec<i64> = bars.iter().map(|b| b.timestamp).collect();
    assert_eq!(ts, vec![T0 + 2 * MIN, T0 + 3 * MIN, T0 + 4 * MIN]);
    assert_eq!(call, 2, "the second page reached the start and ended the walk");
}

#[test]
fn an_empty_page_terminates_the_walk_and_an_empty_window_never_asks() {
    let mut pages = 0usize;
    let bars = page_walk_backward::<Bar, String>(T0, T0 + 10 * MIN, stuck, |_| {
        pages += 1;
        Ok(Vec::new())
    })
    .expect("walk");
    assert_eq!(pages, 1, "an empty page stops the walk immediately");
    assert!(bars.is_empty());

    let mut asked = false;
    let bars = page_walk_backward::<Bar, String>(T0 + MIN, T0, stuck, |_| {
        asked = true;
        Ok(vec![synthetic_bar(T0)])
    })
    .expect("walk");
    assert!(!asked, "end < start must never touch the venue");
    assert!(bars.is_empty());
}

#[test]
fn a_page_error_aborts_the_walk() {
    let err = page_walk_backward::<Bar, String>(T0, T0 + 10 * MIN, stuck, |_| {
        Err("bybit klines HTTP 500".to_string())
    })
    .expect_err("the error must propagate, not silently truncate");
    assert!(err.contains("HTTP 500"), "{err}");
}

#[test]
fn latest_url_spells_every_category_the_live_feed_can_seed_from() {
    let perp = latest_url(&history(), Category::Linear.wire(), "BTCUSDT", "1", 1000);
    assert_eq!(
        perp,
        "https://api.bybit.com/v5/market/kline?category=linear&symbol=BTCUSDT&interval=1&limit=1000"
    );
    let spot = latest_url(&history(), Category::Spot.wire(), "BTCUSDT", "1", 1000);
    assert_eq!(
        spot,
        "https://api.bybit.com/v5/market/kline?category=spot&symbol=BTCUSDT&interval=1&limit=1000"
    );
    // ⚠ The seed the INVERSE live chart warms up from. It matters that this is the same
    // `Category` value `feed::websocket_host` picks the socket with: a seed and a stream that
    // resolved the book independently could disagree, which is what the `bool` this parameter
    // used to be actually did.
    let inverse = latest_url(&history(), Category::Inverse.wire(), "BTCUSD", "1", 1000);
    assert_eq!(
        inverse,
        "https://api.bybit.com/v5/market/kline?category=inverse&symbol=BTCUSD&interval=1&limit=1000"
    );
}

// --- funding-rate history -----------------------------------------------------------------------

/// The committed venue answer (`category=linear&symbol=BTCUSDT`, 2025-10-01 to 10-06, 16 rows):
/// newest first with the timestamp a STRING. Reversed to ascending, 8h apart, each rate bit for bit.
#[test]
fn the_linear_funding_fixture_maps_ascending_and_bit_exact() {
    let body = include_str!("../tests/fixtures/bybit_funding_btcusdt.json");
    let got = parse_bybit_funding(body).unwrap();
    assert_eq!(got.len(), 16);
    assert_eq!(got[0].timestamp_ms, 1_759_276_800_000, "the oldest row first");
    assert_eq!(got[15].timestamp_ms, 1_759_708_800_000);
    assert!(
        got.windows(2).all(|w| w[1].timestamp_ms - w[0].timestamp_ms == 8 * 3_600_000),
        "8h apart"
    );
    assert_eq!(got[15].rate.to_bits(), 0.000_096_18_f64.to_bits());
    assert_eq!(got[9].rate.to_bits(), 0.000_008_84_f64.to_bits());
    assert!(got.iter().all(|p| p.premium.is_none() && p.mark.is_none()), "bybit publishes neither");
}

/// The inverse book answers the same shape (`category=inverse&symbol=BTCUSD`), negative rates kept.
#[test]
fn the_inverse_funding_fixture_keeps_its_sign() {
    let body = include_str!("../tests/fixtures/bybit_funding_btcusd_inverse.json");
    let got = parse_bybit_funding(body).unwrap();
    let rates: Vec<f64> = got.iter().map(|p| p.rate).collect();
    assert_eq!(rates, vec![0.000_066_41, 0.000_072_26, -0.000_105_71, -0.000_024_65]);
}

/// A business error is an `Err` naming the code (a dead symbol answers `10001`), never an empty list.
#[test]
fn a_funding_retcode_is_an_error() {
    let err = parse_bybit_funding(
        r#"{"retCode":10001,"retMsg":"params error: Symbol Invalid","result":{"category":"","list":[]}}"#,
    )
    .unwrap_err();
    let refusal = RefusalBybitHistory::FundingRetCode {
        code: Some(10001),
        msg: "params error: Symbol Invalid".into(),
    };
    assert_eq!(err, refusal.to_string());
    let empty = r#"{"retCode":0,"retMsg":"OK","result":{"category":"linear","list":[]}}"#;
    assert!(parse_bybit_funding(empty).unwrap().is_empty(), "before the listing: no rows");
}

/// A bare name is the SPOT pair on this data plane and has no funding: refused BEFORE any request
/// (no listing read, no socket), and the refusal names the `.P` spelling to ask for.
#[test]
fn a_bare_symbol_is_refused_before_the_venue_is_asked() {
    use vike_data::source::{FundingRateSource, SourceError};
    for symbol in ["BTCUSDT", "BTCUSD", "ETHUSDT-27NOV26"] {
        let source =
            FundingRateSourceBybit::from_urls(&VenueUrls::seed(VENUE.word())).expect("seeded");
        let err = source.fetch(symbol, 0, 1).unwrap_err();
        let refusal = RefusalBybitHistory::FundingNoPerpetual {
            symbol: symbol.to_string(),
            suffix: vike_venues::PERP_SUFFIX,
        };
        assert_eq!(err, SourceError::Refused(refusal.carried()), "{symbol}");
    }
}

/// An interval bybit has no code for is `Refused` (the venue was not asked), never a `Fetch`, with
/// the table's own words — said before the route's listings are read.
#[test]
fn an_unsupported_interval_is_refused_before_the_venue_is_asked() {
    use vike_data::source::{KlineSource, SourceError};
    let err = seeded().fetch("BTCUSDT", "7m", 0, 1).unwrap_err();
    let refusal = RefusalBybitHistory::UnsupportedInterval { interval: "7m".into() };
    assert_eq!(err, SourceError::Refused(refusal.carried()));
}
