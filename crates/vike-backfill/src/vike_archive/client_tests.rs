//! The discovery request builders and the offline fallback of `ArchiveClient::resolve_family_url`.

use super::*;
use crate::vike_archive::DEFAULT_BASE;

#[test]
fn datasets_query_is_empty_when_every_filter_is_none() {
    assert_eq!(datasets_query(&DatasetFilter::default()), "");
}

#[test]
fn datasets_query_builds_only_the_set_filters_in_order() {
    let f = DatasetFilter {
        asset: Some("btc".to_string()),
        tenor: Some("5m".to_string()),
        stream: Some(DatasetStream::Book),
        from: Some("2026-07-26".to_string()),
        to: Some("2026-07-27".to_string()),
        limit: Some(50),
        offset: Some(10),
    };
    assert_eq!(
        datasets_query(&f),
        "?asset=btc&tenor=5m&stream=book_events&from=2026-07-26&to=2026-07-27&limit=50&offset=10"
    );
    // A partial filter only emits the fields that are actually set.
    let partial = DatasetFilter { asset: Some("eth".to_string()), ..Default::default() };
    assert_eq!(datasets_query(&partial), "?asset=eth");
}

#[test]
fn resolve_query_appends_asset_tenor_only_when_both_present() {
    assert_eq!(
        resolve_query("2026-07-27", DatasetStream::Book, None, None),
        "?date=2026-07-27&stream=book_events"
    );
    assert_eq!(
        resolve_query("2026-07-27", DatasetStream::Book, Some("btc"), Some("5m")),
        "?date=2026-07-27&stream=book_events&asset=btc&tenor=5m"
    );
}

/// The selection precedence [`ArchiveClient::resolve_family_url`] implements: when discovery is
/// unreachable, it MUST fall back to the exact string [`family_stream_url`] builds — never
/// panic, never silently ingest nothing. `127.0.0.1:1` is an unassigned port with nothing
/// listening, so the connect fails immediately and deterministically without touching the
/// internet — an offline-safe way to unit-test the real fallback wiring (not just the pure
/// builder function in isolation).
#[test]
fn resolve_family_url_falls_back_to_the_constructed_path_when_discovery_is_unreachable() {
    let client = ArchiveClient::new(DEFAULT_BASE, None);
    let target = FamilyTarget { discovery_base: "http://127.0.0.1:1", asset: "btc", tenor: "5m" };
    let url = client.resolve_family_url(&target, "2026-07-27", DatasetStream::Book);
    assert_eq!(
        url,
        family_stream_url(DEFAULT_BASE, "btc", "5m", "2026-07-27", DatasetStream::Book),
        "an unreachable discovery endpoint must fall back to the directly-constructed URL"
    );
}

/// The door reads the flat archive or one family, one token or every one, one stream or all three, and refuses any
/// other word typed, before anything is fetched: a family's words ride a URL, so only `[a-z0-9]` passes.
#[test]
fn the_archive_door_reads_its_words_and_refuses_every_other() {
    use vike_utility::errors::Declared;
    let flat = archive_ask("polymarket", "123", "book").expect("the flat archive");
    assert_eq!((flat.family, flat.streams), (None, vec![DatasetStream::Book]));
    assert_eq!(flat.tokens, Some(HashSet::from(["123".to_string()])));
    let family = archive_ask("btc-5m", "all", "all").expect("one family, every token");
    assert_eq!(family.family, Some(("btc".to_string(), "5m".to_string())));
    assert_eq!((family.tokens, family.streams), (None, DatasetStream::all().to_vec()));
    let id = |e: CollectError| e.carried().declared_id().map(str::to_string);
    for market in ["kalshi", "btc-", "-5m", "BTC-5m", "btc-5m&x=1", "btc/5m"] {
        let refused = archive_ask(market, "123", "book").expect_err(market);
        assert_eq!(id(refused).as_deref(), Some("backfill.vendor.market.unknown"), "{market}");
    }
    for symbol in ["", "0x12", "12 3", "ALL"] {
        let refused = archive_ask("polymarket", symbol, "book").expect_err(symbol);
        assert_eq!(id(refused).as_deref(), Some("backfill.vendor.symbol.invalid"), "{symbol}");
    }
    for interval in ["trades", "1m", "bar", ""] {
        let refused = archive_ask("polymarket", "123", interval).expect_err(interval);
        assert_eq!(id(refused).as_deref(), Some("backfill.vendor.interval.unknown"), "{interval}");
    }
}

/// The run reads only the days that have ENDED, asks the stop before each stream, and a day that fails lets the
/// others run and is named in the answer. `127.0.0.1:1` refuses every connection, so nothing leaves the box.
#[test]
fn the_archive_run_skips_open_days_stops_at_a_boundary_and_names_what_failed() {
    use vike_utility::errors::Declared;
    let (_dir, store) = crate::test_support::store();
    let ask = archive_ask("polymarket", "123", "all").unwrap();
    let base = ("http://127.0.0.1:1/archive", "key");
    let two_days = (0, MS_PER_DAY); // 1970-01-01 and 1970-01-02
    let failed = backfill_archive(&store, base, &ask, two_days, 2 * MS_PER_DAY, &|| false)
        .expect_err("nothing answers");
    let text = failed.to_string();
    assert_eq!(failed.carried().declared_id(), Some("backfill.vendor.days.failed"), "{text}");
    assert!(
        text.contains("6 fetch(es)") && text.contains("1970-01-01 book"),
        "two days, three streams: {text}"
    );
    let open = backfill_archive(&store, base, &ask, two_days, 2 * MS_PER_DAY - 1, &|| false)
        .expect_err("only the first day has ended");
    assert!(open.to_string().contains("3 fetch(es)"), "{open}");
    let none_ended = backfill_archive(&store, base, &ask, two_days, MS_PER_DAY - 1, &|| false);
    assert_eq!(none_ended.ok(), Some(0), "no day has ended: nothing is asked");
    let stopped = backfill_archive(&store, base, &ask, two_days, 2 * MS_PER_DAY, &|| true)
        .expect_err("stopped before the first stream");
    assert!(
        matches!(stopped, CollectError::Stopped(ref s) if s.contains("1970-01-01")),
        "{stopped}"
    );
}
