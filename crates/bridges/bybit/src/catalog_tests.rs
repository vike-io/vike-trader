use super::*;
use vike_model::AssetClass;

/// The first-page URLs production dials, byte for byte (the constants they replaced). Pinned against the
/// seed's row by `the_urls_request_the_venue_maximum_page`.
const SPOT_URL: &str = "https://api.bybit.com/v5/market/instruments-info?category=spot&limit=1000";
const PERP_URL: &str =
    "https://api.bybit.com/v5/market/instruments-info?category=linear&limit=1000";
const INVERSE_URL: &str =
    "https://api.bybit.com/v5/market/instruments-info?category=inverse&limit=1000";

/// The seed's `live` `data` `rest` base, the one the picker is built on.
fn base() -> String {
    CatalogProviderBybit::from_urls(&VenueUrls::seed(VENUE.word())).expect("seeded").base
}

#[test]
fn spot_maps_to_cryptospot() {
    let payload = serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDT", "baseCoin": "BTC", "quoteCoin": "USDT", "status": "Trading" }
    ]}});
    let out = parse_spot(&payload);
    assert_eq!(out[0].asset_class(), AssetClass::CryptoSpot);
    assert_eq!(out[0].raw_symbol, "BTCUSDT");
}

#[test]
fn perp_linear_category_maps_to_cryptoperp() {
    let payload = serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDT", "baseCoin": "BTC", "quoteCoin": "USDT",
          "status": "Trading", "contractType": "LinearPerpetual", "settleCoin": "USDT" },
        { "symbol": "BTCUSDT-25JUL26", "baseCoin": "BTC", "quoteCoin": "USDT",
          "status": "Trading", "contractType": "LinearFutures" }
    ]}});
    let out = parse_perp(&payload);
    assert_eq!(out.len(), 1, "only the LinearPerpetual row survives");
    assert_eq!(out[0].asset_class(), AssetClass::CryptoPerp);
    assert_eq!(out[0].raw_symbol, "BTCUSDT.P", "perp gets the .P distinct-symbol suffix");
}

/// ⚠ **The venue's own contract words are CARRIED, not discarded.** The payload shape is the
/// live one (MEASURED 2026-09-16 against the keyless `instruments-info` endpoint): the inverse
/// perpetual `BTCUSD` reports `contractType: "InversePerpetual"` and `settleCoin: "BTC"`, and
/// before this the only thing separating it from a linear perp anywhere in the tree was the
/// tail of the symbol string.
///
/// The row is fed through the parser DIRECTLY rather than through the `LinearPerpetual` gate,
/// because that gate is what makes the field constant today — see the comment at the call site.
/// This test is what fails if a later change drops the carry while widening the gate.
#[test]
fn the_venues_own_contract_words_are_carried_verbatim() {
    let payload = serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDT", "baseCoin": "BTC", "quoteCoin": "USDT", "status": "Trading",
          "contractType": "LinearPerpetual", "settleCoin": "USDT" }
    ]}});
    let out = parse_perp(&payload);
    assert_eq!(out[0].contract_type.as_deref(), Some("LinearPerpetual"));
    assert_eq!(out[0].settle_asset(), Some(Asset::USDT));
}

/// A venue that publishes neither field leaves both ABSENT — the ordinary state, and the one
/// that must stay byte-identical to a world without the fields. Spot rows are exactly that case.
#[test]
fn a_row_without_the_fields_leaves_them_absent() {
    let payload = serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDT", "baseCoin": "BTC", "quoteCoin": "USDT", "status": "Trading" }
    ]}});
    let spot = parse_spot(&payload);
    assert_eq!(spot[0].contract_type, None);
    assert_eq!(spot[0].settle_asset(), None);
}

/// The (g) robustness contract, mirroring okx's per-instType accumulate: the spot endpoint
/// failing must not wipe the venue — the linear perps still come back (and vice versa).
#[test]
fn one_failed_endpoint_still_yields_the_other_endpoints_instruments() {
    let perp_payload = serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDT", "baseCoin": "BTC", "quoteCoin": "USDT",
          "status": "Trading", "contractType": "LinearPerpetual", "settleCoin": "USDT" }
    ]}});
    let out = list_tolerant(&base(), |url| {
        if url == SPOT_URL {
            Err(CatalogError("HTTP 500: simulated".into()))
        } else {
            Ok(perp_payload.clone())
        }
    });
    assert_eq!(out.len(), 1, "the linear page must survive the spot failure");
    assert_eq!(out[0].raw_symbol, "BTCUSDT.P");
    // both failing yields an EMPTY catalog (warned), never an error
    assert!(list_tolerant(&base(), |_| Err(CatalogError("down".into()))).is_empty());
}

// ---- cursor paging (the truncation fix) ----------------------------------------------------

/// `n` linear-perp rows whose symbols encode their GLOBAL index, wrapped in the venue's real
/// `{result:{list,nextPageCursor}}` envelope — so a test can prove WHICH pages were fetched and
/// that ordering and accumulation survive the crawl. `cursor` is the page's terminal spelling:
/// `Some(c)` writes `nextPageCursor: c` (an empty `c` being the venue's own last-page answer on
/// `category=linear`), `None` omits the key entirely — what `category=spot` actually does.
fn perp_page(start: usize, n: usize, cursor: Option<&str>) -> Value {
    let list: Vec<Value> = (start..start + n)
        .map(|i| {
            serde_json::json!({
                "symbol": format!("P{i}USDT"), "baseCoin": format!("P{i}"),
                "quoteCoin": "USDT", "status": "Trading", "contractType": "LinearPerpetual",
                "settleCoin": "USDT"
            })
        })
        .collect();
    match cursor {
        Some(c) => serde_json::json!({ "result": { "list": list, "nextPageCursor": c } }),
        None => serde_json::json!({ "result": { "list": list } }),
    }
}

/// The defect this module's ⚠ block is about: a paged category must be followed to EXHAUSTION,
/// and the parsed count must be the fixture's FULL content rather than its first page. Driven
/// from a scripted response, never the live network.
#[test]
fn a_paged_category_is_followed_to_exhaustion_not_read_once() {
    use std::cell::RefCell;
    let urls: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let out = paged(PERP_URL, parse_perp, &|url: &str| {
        urls.borrow_mut().push(url.to_string());
        Ok(if url == PERP_URL {
            perp_page(0, 3, Some("cur1"))
        } else if url.ends_with("&cursor=cur1") {
            perp_page(3, 3, Some("cur2"))
        } else if url.ends_with("&cursor=cur2") {
            perp_page(6, 2, Some("")) // the venue's real last-page answer
        } else {
            panic!("unexpected url {url}")
        })
    })
    .unwrap();

    assert_eq!(out.len(), 8, "the FULL fixture (3+3+2), not its first page of 3");
    assert_eq!(out[0].raw_symbol, "P0USDT.P", "page 0 leads, in order");
    assert_eq!(out[7].raw_symbol, "P7USDT.P", "the final page's last row is present");
    assert_eq!(
        *urls.borrow(),
        vec![
            PERP_URL.to_string(),
            format!("{PERP_URL}&cursor=cur1"),
            format!("{PERP_URL}&cursor=cur2"),
        ],
        "the first page is the bare const; each later page echoes the cursor it was handed"
    );
}

/// All THREE end-of-listing spellings terminate after exactly one request — the key absent
/// (`category=spot`, MEASURED: it carries no `nextPageCursor` at all), the empty string
/// (`category=linear`'s final page) and a JSON `null`. A venue answering any of them must not
/// be asked for a second page.
#[test]
fn every_end_of_listing_cursor_spelling_terminates_after_one_request() {
    use std::cell::Cell;
    for (label, terminal) in [("absent key", None), ("empty string", Some(""))] {
        let calls = Cell::new(0usize);
        let out = paged(SPOT_URL, parse_perp, &|_: &str| {
            calls.set(calls.get() + 1);
            Ok(perp_page(0, 4, terminal))
        })
        .unwrap();
        assert_eq!(out.len(), 4, "{label}: the one page is parsed");
        assert_eq!(calls.get(), 1, "{label}: must not trigger a second fetch");
    }

    let calls = Cell::new(0usize);
    let out = paged(SPOT_URL, parse_spot, &|_: &str| {
        calls.set(calls.get() + 1);
        Ok(serde_json::json!({ "result": {
            "list": [{ "symbol": "BTCUSDT", "baseCoin": "BTC", "quoteCoin": "USDT",
                       "status": "Trading" }],
            "nextPageCursor": Value::Null
        }}))
    })
    .unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(calls.get(), 1, "a null cursor must not trigger a second fetch");
}

/// ⚠ The failure that would HANG the picker's thread rather than merely truncate it: a venue
/// echoing one cursor forever. The bound asserted here is the REPEAT guard, which must bite
/// strictly before [`MAX_PAGES`] — the ceiling is the backstop, not the mechanism.
#[test]
fn a_repeating_cursor_stops_rather_than_spinning_to_the_page_ceiling() {
    use std::cell::Cell;
    let calls = Cell::new(0usize);
    let out = paged(PERP_URL, parse_perp, &|_: &str| {
        calls.set(calls.get() + 1);
        Ok(perp_page(0, 2, Some("stuck"))) // every page hands back the SAME cursor
    })
    .unwrap();
    assert_eq!(calls.get(), 2, "page 0 spends the cursor; page 1 sees it repeat and stops");
    assert_eq!(out.len(), 4, "only the two pages actually fetched are accumulated");
    assert!(calls.get() < MAX_PAGES, "the repeat guard must bite BEFORE the page ceiling");
}

/// ...and the backstop itself, for a listing whose cursor never repeats AND never terminates. The
/// cut is said in a warn line (owner ruling C-D2); it used to be silent.
#[test]
fn the_page_ceiling_bounds_a_listing_whose_cursor_never_ends() {
    use std::cell::Cell;
    let calls = Cell::new(0usize);
    let (out, lines) = vike_log::capture::captured(|| {
        paged(PERP_URL, parse_perp, &|_: &str| {
            let n = calls.get();
            calls.set(n + 1);
            Ok(perp_page(n, 1, Some(&format!("c{n}")))) // a FRESH cursor forever
        })
    });
    let out = out.unwrap();
    assert_eq!(calls.get(), MAX_PAGES, "the defensive ceiling stops the crawl");
    assert_eq!(out.len(), MAX_PAGES);
    let warned = format!(
        "{PERP_URL} still offered a page after {MAX_PAGES}; stopping with {MAX_PAGES} instruments"
    );
    assert!(
        lines.iter().any(|l| l.level == tracing::Level::WARN && l.message == warned),
        "the ceiling is said: {lines:?}"
    );
}

/// The paging inherits polymarket's failure shape: a FIRST-page failure is the category being
/// unreachable (`Err`, which is what keeps `list_tolerant`'s per-category tolerance working);
/// a LATER page failing degrades to what was already fetched rather than losing the venue.
#[test]
fn a_first_page_failure_errors_but_a_later_one_keeps_what_it_has() {
    assert!(paged(PERP_URL, parse_perp, &|_: &str| Err(CatalogError("down".into()))).is_err());
    let out = paged(PERP_URL, parse_perp, &|url: &str| {
        if url == PERP_URL {
            Ok(perp_page(0, 5, Some("c1")))
        } else {
            Err(CatalogError("mid-crawl hiccup".into()))
        }
    })
    .unwrap();
    assert_eq!(out.len(), 5, "page 0 survives the page-1 failure");
}

/// Both URLs ask for the venue's MAXIMUM page, so the cursor loop is the durable half rather
/// than the only half — and the two spellings of that number cannot drift. Also pins the
/// first-page/later-page URL shapes the crawl depends on.
#[test]
fn the_urls_request_the_venue_maximum_page() {
    // Production's builder over the seed's row dials exactly the pinned URLs.
    assert_eq!(listing_url(&base(), "spot"), SPOT_URL);
    assert_eq!(listing_url(&base(), "linear"), PERP_URL);
    assert_eq!(listing_url(&base(), "inverse"), INVERSE_URL);
    assert_eq!(
        info_url(&VenueUrls::seed(VENUE.word())).expect("seeded"),
        "https://api.bybit.com/v5/market/instruments-info"
    );
    assert!(info_url(&VenueUrls::default()).is_err(), "no row, no read");
    assert!(CatalogProviderBybit::from_urls(&VenueUrls::default()).is_err(), "no row, no picker");
    let want = format!("limit={PAGE_LIMIT}");
    assert!(SPOT_URL.ends_with(&want), "{SPOT_URL} must end with {want}");
    assert!(PERP_URL.ends_with(&want), "{PERP_URL} must end with {want}");
    assert_eq!(page_url(SPOT_URL, ""), SPOT_URL, "the first page is the bare const");
    assert_eq!(
        page_url(SPOT_URL, "first%3DA%26last%3DB"),
        format!("{SPOT_URL}&cursor=first%3DA%26last%3DB"),
        "a cursor Bybit already percent-encoded is echoed verbatim, never re-encoded"
    );
}

/// The live `category=inverse` row shape, MEASURED 2026-09-16 against the keyless endpoint
/// (trimmed to the keys these parsers read).
fn live_inverse_row() -> Value {
    serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSD", "baseCoin": "BTC", "quoteCoin": "USD", "status": "Trading",
          "contractType": "InversePerpetual", "settleCoin": "BTC" }
    ]}})
}

/// ⚠ **THE ORDER-OF-WORK GATE, re-pointed rather than deleted.**
///
/// Its predecessor (`inverse_is_deliberately_unfetched_and_the_parse_gate_makes_that_structural`)
/// asserted two pieces of NEGATIVE SPACE — no URL says `inverse`, and `parse_perp` drops an
/// `InversePerpetual` row — so that widening the fetch could not leak un-routable symbols into
/// the picker by accident. Both became false by construction the moment the fetch landed, which
/// is exactly what that test was built to force somebody to think about. **A test that has done
/// its job is re-pointed at the invariant it was protecting, never removed**: an inverse row may
/// reach the picker only if it carries what the wire needs to ROUTE it.
///
/// The load-bearing half is the last assertion. Checking that a FIELD is populated is something
/// a compile-time constant would pass; this feeds the minted symbol to the REAL routing decision
/// and to the REAL host chooser, so it reddens if somebody widens the fetch while `history.rs` or
/// `feed/mod.rs` still answers "linear" for this symbol — the state the old test existed to
/// prevent, and the one the WS measurements make worse than its author knew.
#[test]
fn an_inverse_row_reaches_the_picker_only_if_it_routes() {
    let out = parse_inverse(&live_inverse_row());
    assert_eq!(out.len(), 1, "the live InversePerpetual row must now be minted");
    let instrument = &out[0];
    assert_eq!(instrument.raw_symbol, "BTCUSD.P");
    assert_eq!(instrument.asset_class(), AssetClass::CryptoPerp);

    // (1) It carries the venue's own words — the machine-readable half of the class.
    assert_eq!(instrument.contract_type.as_deref(), Some("InversePerpetual"));
    assert_eq!(
        instrument.settle_asset(),
        Asset::from_word("BTC"),
        "coin-settled: the settle asset IS the base asset — 0061's cross-venue-comparable half"
    );
    assert_eq!(instrument.settle_asset(), Asset::from_word(&instrument.base));

    // (2) It carries a label a HUMAN can tell from the spot row's — the owner's ruling.
    assert_eq!(instrument.description, "Inverse perp · settles BTC");

    // (3) ...and THE ROUTE. Fed to the real decisions, not to a re-implementation of them.
    let (wire, book) = crate::history::route_for_test(
        &instrument.raw_symbol,
        crate::instrument::listing::PerpListing::Inverse,
    )
    .expect("a minted inverse row must route");
    assert_eq!(wire, "BTCUSD", "the .P must not reach the wire");
    assert_eq!(
        book,
        crate::history::Category::Inverse,
        "a fetched inverse row that routes to `linear` is the state the predecessor test \
             existed to prevent"
    );
    assert_eq!(book.wire(), "inverse");
    assert_eq!(
        crate::feed::websocket_host(
            VenueUrls::seed(VENUE.word())
                .url(UrlType::Live, UrlChannel::Data, UrlProtocol::Websocket, "")
                .expect("seeded"),
            book
        ),
        "wss://stream.bybit.com/v5/public/inverse",
        "the linear socket answers `error:handler not found` for this symbol (MEASURED \
             2026-09-16) — silently, on the depth lane"
    );
}

/// ⚠ **The negative pin, narrowed again.** 6 of the 28 Trading inverse rows are DATED futures
/// (`BTCUSDZ26`, `ETHUSDH27`, …): `AssetClass::CryptoFuture` rather than perpetuals, so minting them
/// under `.P` would say PERPETUAL of a contract that expires, and the perpetual parsers still refuse
/// them. Since 2026-11-13 the listing keeps them (the kept list must hold every book the exec plane
/// signs in), under the venue's OWN name and in their own book; the picker still offers none
/// (`vike_catalog::kind_of` gives `CryptoFuture` no picker kind).
///
/// The linear half is asserted beside it: `category=linear` serves dated `LinearFutures` too.
#[test]
fn a_dated_future_never_wears_the_perpetual_suffix() {
    let payload = serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDZ26", "baseCoin": "BTC", "quoteCoin": "USD", "status": "Trading",
          "contractType": "InverseFutures", "settleCoin": "BTC", "deliveryTime": "1798185600000" },
        { "symbol": "BTCUSD", "baseCoin": "BTC", "quoteCoin": "USD", "status": "Trading",
          "contractType": "InversePerpetual", "settleCoin": "BTC" }
    ]}});
    let out = parse_inverse(&payload);
    assert_eq!(out.len(), 1, "only the perpetual survives");
    assert_eq!(out[0].raw_symbol, "BTCUSD.P");
    assert!(
        !out.iter().any(|i| i.raw_symbol.starts_with("BTCUSDZ26")),
        "a dated future must not reach the picker wearing the PERPETUAL suffix"
    );
    // The listing's page keeps it, by its own name, in the inverse book.
    let kept = parse_inverse_page(&payload);
    let ids: Vec<&str> = kept.iter().map(|i| i.raw_symbol.as_str()).collect();
    assert_eq!(ids, ["BTCUSD.P", "BTCUSDZ26"]);
    assert_eq!(kept[1].asset_class(), AssetClass::CryptoFuture);
    assert_eq!(kept[1].wire.group.as_deref(), Some("inverse"));
    assert_eq!(vike_catalog::kind_of(kept[1].asset_class()), None, "the picker offers none");
    // ...and the linear twin of the same rule.
    let linear = serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDT-25JUL26", "baseCoin": "BTC", "quoteCoin": "USDT",
          "status": "Trading", "contractType": "LinearFutures", "settleCoin": "USDT",
          "deliveryTime": "1785052800000" }
    ]}});
    assert!(parse_perp(&linear).is_empty());
    let kept = parse_linear_page(&linear);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].raw_symbol, "BTCUSDT-25JUL26");
    assert_eq!(kept[0].wire.group.as_deref(), Some("linear"));
}

/// **The kept list over the venue's RECORDED pages** (`tests/fixtures/instruments_info/` of 2026-10-11 and the
/// dated `LinearFutures` row of `tests/fixtures/classes/`): every book the exec plane signs in has its rows,
/// each row says its book in the venue's own word and its class and quote currency, and no two rows share a
/// key — so the spot pair `BTCUSDT` and the perpetual `BTCUSDT.P` stay two rows, as they always were.
#[test]
fn the_listing_holds_every_book_and_no_two_rows_share_a_key() {
    let mut linear = fixture("linear");
    let dated: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/classes/instruments_linear_future_ethusdt_06nov26.json"
    ))
    .expect("fixture parses");
    let dated_row = dated["result"]["list"][0].clone();
    linear["result"]["list"].as_array_mut().expect("list").push(dated_row);
    // named as the datahub's write stores them (`vike_catalog::spelled`)
    let out = vike_catalog::spelled(list_tolerant(&base(), |url| match url {
        SPOT_URL => Ok(fixture("spot")),
        PERP_URL => Ok(linear.clone()),
        INVERSE_URL => Ok(fixture("inverse")),
        other => panic!("unexpected url {other}"),
    }));
    let rows: Vec<(&str, AssetClass, Option<&str>, &str)> = out
        .iter()
        .map(|i| {
            (i.raw_symbol.as_str(), i.asset_class(), i.wire.group.as_deref(), i.quote.as_str())
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("BTCUSDT", AssetClass::CryptoSpot, Some("spot"), "USDT"),
            ("BTCUSDT.P", AssetClass::CryptoPerp, Some("linear"), "USDT"),
            ("ETHUSDT-06NOV26", AssetClass::CryptoFuture, Some("linear"), "USDT"),
            ("BTCUSD.P", AssetClass::CryptoPerp, Some("inverse"), "USD"),
            ("HYPEUSD.P", AssetClass::CryptoPerp, Some("inverse"), "USD"),
            ("BTCUSDZ26", AssetClass::CryptoFuture, Some("inverse"), "USD"),
        ]
    );
    let mut keys: Vec<&str> = out.iter().map(|i| i.raw_symbol.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), out.len(), "two rows of one key");

    // ⚠ THE PIN of decision 0290 over the venue's own RECORDED pages: each USER name finds its row through the one
    // translator (`vike_catalog::kept_row_of_user_name`), and that row's venue name and book are what the exec plane
    // signs (`crate::instrument::class::venue_symbol`): the books the deleted engine-name rule said for the same
    // instruments (decision C4 of 2026-11-13), so a cancel, a status query and a replay sign where they signed before.
    // An old exec spelling and a name no row spells are no user name.
    use crate::history::Category::{self, Inverse, Linear, Spot};
    let named = |rows: &[Instrument], user: &str| {
        vike_catalog::kept_row_of_user_name(rows, "bybit", user)
            .ok()
            .map(|row| (vike_catalog::wire_name_of_row(row), Category::of_row(row)))
    };
    let signed = [
        ("BTCUSDT", "BTCUSDT", Spot),
        ("BTCUSDT.P", "BTCUSDT", Linear),
        ("ETHUSDT_261106", "ETHUSDT-06NOV26", Linear),
        ("BTCUSD.P", "BTCUSD", Inverse),
        ("HYPEUSD.P", "HYPEUSD", Inverse),
        ("BTCUSD_261225", "BTCUSDZ26", Inverse),
    ];
    for (user, wire, book) in signed {
        assert_eq!(named(&out, user), Some((wire.to_string(), Some(book))), "{user}");
    }
    for refused in
        ["BTCUSDT.S", "BTCUSDZ26", "ETHUSDT-06NOV26", "BTC-31OCT26-75500-C-USDT", "BTCUSDX"]
    {
        assert_eq!(named(&out, refused), None, "{refused}");
    }
    // ...and a row kept before the stamp (the CI box's list of 2026-11-12 carries no `wire.group`) says the same book by
    // its typed contract.
    let unstamped: Vec<Instrument> = out
        .iter()
        .cloned()
        .map(|mut row| {
            row.wire.group = None;
            row
        })
        .collect();
    for (user, _, _) in signed {
        assert_eq!(named(&unstamped, user), named(&out, user), "{user}");
    }
}

/// **The two rows a person actually sees when they search `BTCUSD`** — the owner's ruling,
/// asserted end to end over the SHARED widget's three columns (`raw_symbol | description |
/// VENUE`, `crates/vike-app-core/src/ui/symbol_picker/row.rs`'s `search_result_row`).
///
/// ⚠ The distinguishing evidence is deliberately NOT the id. `BTCUSD` vs `BTCUSD.P` differ, but
/// `.P` says PERPETUAL and nothing else — a reader who does not know this codebase cannot tell
/// which of two perpetual books they are looking at from a suffix. The DESCRIPTION column is
/// what carries it, in English, and it is unique between the rows.
#[test]
fn a_spot_row_and_an_inverse_row_are_distinguishable_to_a_person() {
    let spot = parse_spot(&serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSD", "baseCoin": "BTC", "quoteCoin": "USD", "status": "Trading" }
    ]}}));
    let inverse = parse_inverse(&live_inverse_row());
    let linear = parse_perp(&serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDT", "baseCoin": "BTC", "quoteCoin": "USDT", "status": "Trading",
          "contractType": "LinearPerpetual", "settleCoin": "USDT" }
    ]}}));

    assert_eq!(spot[0].raw_symbol, "BTCUSD");
    assert_eq!(inverse[0].raw_symbol, "BTCUSD.P");
    assert_ne!(spot[0].id(), inverse[0].id(), "two rows, two ids");

    // The column a person reads. Empty for spot (unchanged for every venue), and a sentence for
    // each perpetual kind.
    assert_eq!(spot[0].description, "");
    assert_eq!(inverse[0].description, "Inverse perp · settles BTC");
    assert_eq!(
        linear[0].description, "Perp · settles USDT",
        "⚠ the LINEAR row is labelled too: an unlabelled `.P` meaning `linear` by ABSENCE is \
             the implicit encoding 0061 exists to remove, wearing a description column"
    );
    assert_ne!(inverse[0].description, linear[0].description);
    assert!(
        inverse[0].description.to_lowercase().contains("inverse"),
        "the owner's ruling is literally that the inverse one is LABELLED inverse"
    );
}

/// The label is derived from the venue's words, and degrades rather than invents. An unknown
/// `contractType` prints the venue's own string (never a guess), and an absent one prints
/// NOTHING — byte-identical to every row minted before this column was filled.
#[test]
fn the_label_degrades_instead_of_inventing() {
    assert_eq!(contract_label(None, Some("BTC")), "");
    assert_eq!(contract_label(Some("InversePerpetual"), None), "Inverse perp");
    assert_eq!(contract_label(Some("InversePerpetual"), Some("")), "Inverse perp");
    assert_eq!(
        contract_label(Some("SomethingNew"), Some("XYZ")),
        "SomethingNew · settles XYZ",
        "a contract type nobody has seen prints the venue's own word rather than prose we made \
             up for it"
    );
}

/// All THREE categories are fetched, and one failing does not wipe the others — the per-category
/// tolerance contract, now with a third row to be tolerant about.
#[test]
fn every_category_is_fetched_and_the_crawl_stays_per_category_tolerant() {
    use std::cell::RefCell;
    let seen: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let out = list_tolerant(&base(), |url| {
        seen.borrow_mut().push(url.to_string());
        if url == INVERSE_URL {
            Ok(live_inverse_row())
        } else if url == PERP_URL {
            Err(CatalogError("HTTP 500: simulated".into()))
        } else {
            Ok(serde_json::json!({ "result": { "list": [
                { "symbol": "BTCUSD", "baseCoin": "BTC", "quoteCoin": "USD",
                  "status": "Trading" }
            ]}}))
        }
    });
    let urls = seen.borrow().clone();
    for want in [SPOT_URL, PERP_URL, INVERSE_URL] {
        assert!(urls.iter().any(|u| u == want), "{want} never fetched: {urls:?}");
    }
    assert_eq!(out.len(), 2, "the linear failure must not take spot or inverse with it");
    assert!(out.iter().any(|i| i.raw_symbol == "BTCUSD"));
    assert!(out.iter().any(|i| i.raw_symbol == "BTCUSD.P"));
}

/// The third URL obeys the same page contract as its siblings — the crawl's whole correctness
/// rests on `limit=1000` plus the cursor, and a new category joining without both is how the
/// picker gets silently truncated again.
#[test]
fn the_inverse_url_obeys_the_same_page_contract() {
    assert!(INVERSE_URL.ends_with(&format!("limit={PAGE_LIMIT}")));
    assert!(INVERSE_URL.contains("category=inverse"));
    assert_eq!(page_url(INVERSE_URL, ""), INVERSE_URL, "the first page is the bare const");
}

// ---- the typed contract and the grid, over REAL pages (fetched 2026-10-11, committed under
// `tests/fixtures/instruments_info/`) ---------------------------------------------------------

fn fixture(name: &str) -> Value {
    let text = match name {
        "spot" => include_str!("../tests/fixtures/instruments_info/spot_btcusdt.json"),
        "linear" => include_str!("../tests/fixtures/instruments_info/linear_btcusdt.json"),
        "inverse" => include_str!("../tests/fixtures/instruments_info/inverse.json"),
        other => panic!("no fixture {other}"),
    };
    serde_json::from_str(text).unwrap()
}

/// A spot row is `CryptoSpot` and carries the SPOT grid: `basePrecision` is its quantity step and
/// `minOrderAmt` its minimum order value (a spot row has neither `qtyStep` nor
/// `minNotionalValue`). No venue word: spot rows carry no `contractType`.
#[test]
fn a_real_spot_row_is_crypto_spot_with_its_grid() {
    let out = parse_spot(&fixture("spot"));
    assert_eq!(out.len(), 1);
    let instrument = &out[0];
    assert_eq!(instrument.raw_symbol, "BTCUSDT");
    assert_eq!((instrument.base.as_str(), instrument.quote.as_str()), ("BTC", "USDT"));
    assert_eq!(instrument.contract, Contract::CryptoSpot);
    assert_eq!(instrument.contract_type, None);
    let p = instrument.properties;
    assert_eq!(p.tick_size, 0.1);
    assert_eq!(p.step_size, 0.000001);
    assert_eq!(p.min_qty, 0.000001);
    assert_eq!(p.max_qty, 230.0);
    assert_eq!(p.min_notional, 5.0);
    assert_eq!(p.contract_size, 0.0, "the payload carries no multiplier");
    assert_eq!(p.asset_class, Some(AssetClass::CryptoSpot));
}

/// The real linear row: a LINEAR perp settling USDT, valued in the base coin, funding every
/// 480 minutes, with no settlement scheduled (`deliveryTime: "0"`) — and its linear grid.
#[test]
fn a_real_linear_row_is_a_linear_perp_with_its_grid() {
    let out = parse_perp(&fixture("linear"));
    assert_eq!(out.len(), 1);
    let instrument = &out[0];
    assert_eq!(instrument.raw_symbol, "BTCUSDT.P", "the .P suffix is unchanged");
    assert_eq!(
        instrument.contract,
        Contract::Perp(ContractPerp {
            margining: Margining::Linear,
            settle: Asset::USDT,
            value_currency: Asset::from_word("BTC"),
            funding_interval_ms: Some(480 * 60_000),
            settling_ms: None,
        })
    );
    assert_eq!(instrument.contract_type.as_deref(), Some("LinearPerpetual"));
    assert_eq!(instrument.description, "Perp · settles USDT");
    let p = instrument.properties;
    assert_eq!(p.tick_size, 0.1);
    assert_eq!(p.step_size, 0.001);
    assert_eq!(p.min_qty, 0.001);
    assert_eq!(p.max_qty, 1500.0);
    assert_eq!(p.min_notional, 5.0);
    assert_eq!(p.asset_class, Some(AssetClass::CryptoPerp));
}

/// The real inverse page: two INVERSE perps (coin-settled, valued in USD contracts — `qtyStep`
/// `1`) with their own funding intervals (`HYPEUSD` funds every 240 minutes, not 480), and one
/// dated `InverseFutures` row the picker still drops. `contract_size` stays unset: the payload
/// carries no multiplier, and one USD per contract is not something `contract_size` can say.
#[test]
fn a_real_inverse_page_is_two_inverse_perps_and_no_future() {
    let out = parse_inverse(&fixture("inverse"));
    let symbols: Vec<&str> = out.iter().map(|i| i.raw_symbol.as_str()).collect();
    assert_eq!(symbols, ["BTCUSD.P", "HYPEUSD.P"], "the dated BTCUSDZ26 stays out");
    assert_eq!(
        out[0].contract,
        Contract::Perp(ContractPerp {
            margining: Margining::Inverse,
            settle: Asset::from_word("BTC").expect("an asset code"),
            value_currency: Some(Asset::USD),
            funding_interval_ms: Some(480 * 60_000),
            settling_ms: None,
        })
    );
    assert_eq!(
        out[1].contract,
        Contract::Perp(ContractPerp {
            margining: Margining::Inverse,
            settle: Asset::from_word("HYPE").expect("an asset code"),
            value_currency: Some(Asset::USD),
            funding_interval_ms: Some(240 * 60_000),
            settling_ms: None,
        })
    );
    let p = out[0].properties;
    assert_eq!((p.tick_size, p.step_size, p.min_qty), (0.1, 1.0, 1.0));
    assert_eq!(p.max_qty, 25_000_000.0);
    assert_eq!(p.min_notional, 5.0);
    assert_eq!(p.contract_size, 0.0, "the payload carries no multiplier");
    assert_eq!(p.asset_class, Some(AssetClass::CryptoPerp));
}

/// A perpetual whose settlement the venue has scheduled (`deliveryTime` non-zero) stays a PERP
/// and says when it settles; a perp has no expiry to put it in.
#[test]
fn a_perp_with_a_scheduled_delivery_carries_it_as_settling() {
    let payload = serde_json::json!({ "result": { "list": [
        { "symbol": "OLDUSDT", "baseCoin": "OLD", "quoteCoin": "USDT", "status": "Trading",
          "contractType": "LinearPerpetual", "settleCoin": "USDT",
          "deliveryTime": "1798185600000", "fundingInterval": 480 }
    ]}});
    let Contract::Perp(spec) = &parse_perp(&payload)[0].contract else { panic!("not a perp") };
    assert_eq!(spec.settling_ms, Some(1_798_185_600_000));
}

/// A perpetual row with no `settleCoin` is SKIPPED (and warned), never minted with a settle asset
/// guessed from its quote coin.
#[test]
fn a_perpetual_without_a_settle_coin_is_skipped_not_guessed() {
    let payload = serde_json::json!({ "result": { "list": [
        { "symbol": "BTCUSDT", "baseCoin": "BTC", "quoteCoin": "USDT", "status": "Trading",
          "contractType": "LinearPerpetual" },
        { "symbol": "ETHUSDT", "baseCoin": "ETH", "quoteCoin": "USDT", "status": "Trading",
          "contractType": "LinearPerpetual", "settleCoin": "USDT" }
    ]}});
    let out = parse_perp(&payload);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].raw_symbol, "ETHUSDT.P");
}

/// `vike_catalog::is_inverse_contract` reads the NAME, for a process that holds no row; this holds it
/// to every real row by the row's USER name (decision 0290: `BTCUSD.P`, `BTCUSD_261225`, the pair `BTCUSD`), the
/// name a backtest, a paper book and the door are handed. A name that parted from its row would be a backtest
/// refused or booked wrong.
#[test]
fn the_name_rule_agrees_with_every_row() {
    let dated: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/classes/instruments_linear_future_ethusdt_06nov26.json"
    ))
    .unwrap();
    // named as the datahub's write stores them (`vike_catalog::spelled`)
    let rows = vike_catalog::spelled(
        [
            parse_spot(&fixture("spot")),
            parse_perp(&fixture("linear")),
            parse_inverse(&fixture("inverse")),
            parse_dated(&fixture("inverse")),
            parse_dated(&dated),
        ]
        .concat(),
    );
    let (mut inverse, mut dated_rows) = (0, 0);
    for row in &rows {
        // The value the live path books: `ContractValue::of(row, 1.0)` in the facts lane
        // (`crates/bridges/bybit/src/symbol_properties.rs`'s `bybit_answer`), and linear 1.0
        // from a mount, which states none.
        let value = vike_model::ContractValue::of(&row.contract, 1.0);
        let by_row = value.map(|v| v.kind) == Some(vike_model::NotionalKind::Inverse);
        let user = vike_catalog::user_name_of_row(row).expect("every recorded row has a user name");
        let by_name = vike_catalog::is_inverse_contract("bybit", &user);
        assert_eq!(by_name, by_row, "{user} ({})", row.raw_symbol);
        // ...and the catalog's whole value of the name (what a paper book and a backtest read) is it.
        assert_eq!(vike_catalog::contract_value("bybit", &user), value, "{user}");
        // The settle coin the door's one-coin fence reads off the name is the row's `settleCoin`.
        let coin_by_row =
            by_row.then(|| row.contract.settle_asset().map(|a| a.word().to_string())).flatten();
        let coin_by_name = vike_catalog::inverse_settle_coin("bybit", &user);
        assert_eq!(coin_by_name, coin_by_row, "{user}");
        // The delivery guard's expiry is the NAME's day at the venue's hour (B3.02): it is the row's `deliveryTime`.
        let expiry =
            vike_venues::venue_delivery_guard::delivery_guard_for("bybit").expiry_of(&user);
        assert_eq!(expiry, row.contract.expiry_ms(), "{user} ({})", row.raw_symbol);
        dated_rows += usize::from(expiry.is_some());
        inverse += usize::from(by_row);
    }
    assert!(inverse >= 3, "BTCUSD, HYPEUSD and BTCUSDZ26 are in the fixture: {rows:?}");
    assert!(dated_rows >= 2, "ETHUSDT-06NOV26 and BTCUSDZ26 are dated: {rows:?}");
}

/// A filter field is read bare or quoted, and anything else is absent (`0.0`): a word, a bool, padding,
/// an absent key, an absent filter and a filter that is not an object. Pinned on the edge inputs before
/// the read moved onto `vike_bridge_core::json`.
#[test]
fn a_filter_field_is_bare_or_quoted_and_anything_else_is_absent() {
    let grid = derivative_properties(
        &serde_json::json!({
            "priceFilter": { "tickSize": 0.5 },
            "lotSizeFilter": {
                "qtyStep": "0.001", "minOrderQty": "x", "maxOrderQty": true, "minNotionalValue": " 5"
            }
        }),
        None,
    );
    assert_eq!(
        (grid.tick_size, grid.step_size, grid.min_qty, grid.max_qty, grid.min_notional),
        (0.5, 0.001, 0.0, 0.0, 0.0)
    );
    for row in [
        serde_json::json!({}),
        serde_json::json!({ "priceFilter": "0.01", "lotSizeFilter": null }),
        serde_json::json!({ "priceFilter": 0.01, "lotSizeFilter": ["1"] }),
    ] {
        let spot = spot_properties(&row);
        assert_eq!(
            (spot.tick_size, spot.step_size, spot.min_qty, spot.max_qty, spot.min_notional),
            (0.0, 0.0, 0.0, 0.0, 0.0),
            "{row}"
        );
    }
}
