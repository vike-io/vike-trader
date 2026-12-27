//! What `data realtime` says out loud: a clamped depth, and what every refusal says it refused.

use super::*;

// ── the disclosures ──────────────────────────────────────────────────────────────────────

/// **A CLAMP IS AN ACCEPTANCE**, and the note carries the number the SERVER served rather than
/// the one the operator typed. The pairing is the point: an unclamped subscription must NOT
/// produce the warning, or the warning stops being read.
#[test]
fn a_clamped_depth_is_disclosed_with_the_number_that_was_served() {
    let asked = spec(StreamLabel::Depth, Some(200));
    let served = spec(StreamLabel::Depth, Some(50));
    let note = depth_note(&asked, &served).expect("the book lanes have levels");
    assert!(note.contains("CLAMPED"), "{note}");
    assert!(
        note.contains("200") && note.contains("50"),
        "both numbers, so it can be acted on: {note}"
    );
    assert!(
        note.contains("ACCEPTANCE"),
        "a clamp is not a refusal and must not read as one: {note}"
    );

    // The control: served AS ASKED says so and warns about nothing.
    let same = depth_note(&spec(StreamLabel::Depth, Some(20)), &spec(StreamLabel::Depth, Some(20)))
        .expect("still a book lane");
    assert!(!same.contains("CLAMPED"), "{same}");
    assert!(same.contains("as asked"), "{same}");

    // ...and a request ABOVE the wire's own ceiling reports what the server served, never the
    // client's own clamp of the request: `resolved_depth()` on the REQUEST would say 200.
    let over =
        depth_note(&spec(StreamLabel::Depth, Some(5_000)), &spec(StreamLabel::Depth, Some(50)))
            .expect("a book lane");
    assert!(over.contains("asked for 5000"), "the number they TYPED: {over}");
    // ⚠ The SERVED SLOT, not a bare `contains("50")` — which is what this line was and which
    // could not fail: "50" is a substring of "5000", already asserted present one line up, so a
    // note that rendered the ASKED-FOR number in the served slot would have passed it.
    assert!(over.contains("serves 50."), "...and the number they GOT, where it belongs: {over}");

    // A lane with no levels gets no depth line at all.
    assert_eq!(
        depth_note(&spec(StreamLabel::Trades, None), &spec(StreamLabel::Trades, None)),
        None
    );

    // The DEFAULT case names the wire's default and how to ask for more.
    let default = depth_note(&spec(StreamLabel::Book, None), &spec(StreamLabel::Book, None))
        .expect("a book lane");
    assert!(default.contains(&MARKET_DATA_DEPTH_LEVELS_DEFAULT.to_string()), "{default}");
}

/// Every refusal is a sentence that names the key, the reason and whether retrying could ever
/// help — and the far side's own words are forwarded rather than re-written.
#[test]
fn every_refusal_says_what_was_refused_and_whether_it_can_ever_work() {
    let asked = spec(StreamLabel::Book, None);
    let permanent = refusal_sentence(&asked, &MarketDataRefusal::UnknownVenue);
    assert!(permanent.contains("binance:BTCUSDT"), "{permanent}");
    assert!(permanent.contains("book"), "the LANE is part of what was refused: {permanent}");
    assert!(permanent.contains("Retrying cannot"), "{permanent}");

    // A CAP is the other class, and it must not read as a permanent no.
    let cap = refusal_sentence(&asked, &MarketDataRefusal::KeyCapTotal { held: 64, cap: 64 });
    assert!(cap.contains("can free up"), "{cap}");
    assert!(!cap.contains("Retrying cannot"), "{cap}");

    // The far side's own text rides verbatim — this side re-words neither validator.
    let wire = "the venue's declared VenueCapabilities.live_data serves no such lane";
    let forwarded = refusal_sentence(&asked, &MarketDataRefusal::LaneUnsupported(wire.to_string()));
    assert!(forwarded.contains(wire), "{forwarded}");

    // ...and the served set is named on the one refusal that carries it, because that is the
    // answer to "then what CAN I watch".
    let unserved =
        refusal_sentence(&asked, &MarketDataRefusal::VenueNotServed("okx, polymarket".into()));
    assert!(unserved.contains("okx, polymarket"), "{unserved}");
    assert!(unserved.contains("data realtime status"), "{unserved}");
}
