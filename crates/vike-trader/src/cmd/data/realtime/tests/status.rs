//! `data realtime status`: the advertisement, in every shape it reports and in the server's order.

use super::*;

// ── `status` ─────────────────────────────────────────────────────────────────────────────

/// **The advertisement is never rendered as a probe**, under either form, in any of the three
/// server shapes — and each shape gets its OWN note, because "no plane" and "a plane serving no
/// venue" are different things to fix.
#[test]
fn status_says_it_is_an_advertisement_in_every_shape_it_can_report() {
    let serving = ServerFeeds::of(&[
        FEATURE_MARKET_DATA.to_string(),
        "market_data_venue=binance".to_string(),
        "market_data_venue=polymarket".to_string(),
    ]);
    assert!(serving.plane);
    assert_eq!(serving.venues, vec!["binance".to_string(), "polymarket".to_string()]);

    let mounted_but_empty = ServerFeeds::of(&[FEATURE_MARKET_DATA.to_string()]);
    let no_plane = ServerFeeds::of(&["backfill".to_string()]);
    assert!(!no_plane.plane);
    assert!(no_plane.venues.is_empty());

    for view in [&serving, &mounted_but_empty, &no_plane] {
        let table = status_lines("127.0.0.1:17878", view).join("\n");
        let doc: serde_json::Value =
            serde_json::from_str(&status_json("127.0.0.1:17878", view)).expect("one document");
        assert!(table.contains("ADVERTISES"), "the table must say so: {table}");
        assert!(table.contains("not a liveness check"), "{table}");
        assert_eq!(doc["liveness_probed"], false, "and the document must say so too: {doc}");
        assert_eq!(doc["market_data_advertised"], view.plane);
        assert_eq!(doc["count"], view.venues.len());
        // The notes are the SAME notes, so a table reader and a document reader cannot be told
        // different things.
        let notes: Vec<String> = doc["notes"]
            .as_array()
            .expect("notes")
            .iter()
            .map(|n| n.as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(notes, status_notes(view));
    }

    // Each shape's own note, and the anti-vacuity control: they are DIFFERENT sentences.
    assert!(status_notes(&no_plane)[0].contains(FEATURE_MARKET_DATA));
    assert!(status_notes(&mounted_but_empty)[0].contains("NO venue"));
    assert!(status_notes(&serving)[0].contains("VenueNotServed"));
    assert_ne!(status_notes(&no_plane)[0], status_notes(&mounted_but_empty)[0]);

    // A served venue is a ROW, and an empty set says so rather than printing a headed table
    // with nothing under it.
    assert!(status_lines("a", &serving).iter().any(|l| l.starts_with("binance")));
    assert!(status_lines("a", &no_plane).iter().any(|l| l.contains("no venue advertises")));
}

/// The advertisement ORDER is the server's own statement about itself and is preserved, and a
/// blank `market_data_venue=` entry advertises nothing — both are `advertised_market_data_venues`' contract, read
/// through it rather than re-implemented.
#[test]
fn the_advertised_order_is_the_servers_own_and_a_blank_entry_is_not_a_venue() {
    let view = ServerFeeds::of(&[
        FEATURE_MARKET_DATA.to_string(),
        "market_data_venue=polymarket".to_string(),
        "market_data_venue=".to_string(),
        "market_data_venue=binance".to_string(),
    ]);
    assert_eq!(view.venues, vec!["polymarket".to_string(), "binance".to_string()]);
}
