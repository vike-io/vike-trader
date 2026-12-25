use super::*;

fn canned() -> serde_json::Value {
    serde_json::json!([
        {
            "id": "540817",
            "question": "New Rihanna Album before GTA VI?",
            "conditionId": "0x1fad72fae204143ff1c3035e99e7c0f65ea8d5cd9bd1070987bd1a3316f772be",
            "slug": "new-rhianna-album-before-gta-vi-926",
            "endDate": "2026-07-31T12:00:00Z",
            "volumeNum": 854399.71,
            "liquidityNum": 27192.11,
            "active": true,
            "closed": false,
            "orderPriceMinTickSize": 0.01,
            "outcomes": "[\"Yes\", \"No\"]",
            "outcomePrices": "[\"0.505\", \"0.495\"]",
            "clobTokenIds": "[\"111222\", \"333444\"]"
        },
        {
            "id": "999", "question": "grouped neg-risk market", "conditionId": "0xabc",
            "slug": "grp", "endDate": "2026-08-01T00:00:00Z", "volumeNum": 1.0, "liquidityNum": 1.0,
            "active": true, "closed": false, "orderPriceMinTickSize": 0.01,
            "groupItemThreshold": "2", "negRisk": true,
            "outcomes": "[\"A\", \"B\"]", "clobTokenIds": "[\"555\", \"666\"]"
        },
        { "id": "bad", "slug": "no-question-or-condition" },
        {
            "id": "empty-toks", "question": "no tokens", "conditionId": "0xdef", "slug": "e",
            "endDate": "x", "volumeNum": 0.0, "liquidityNum": 0.0, "active": true, "closed": false,
            "orderPriceMinTickSize": 0.01, "outcomes": "[]", "clobTokenIds": ""
        }
    ])
}

#[test]
fn gamma_slug_query_is_an_exact_lookup_not_a_volume_browse() {
    // no order/limit/offset: the by-slug route must not inherit the volume-DESC browse, which
    // is what buries a fresh ~$0-volume window below any crawl ceiling.
    let q = gamma_slug_query("bitcoin-up-or-down-2026-07-18-1205", true);
    assert_eq!(q, "active=true&closed=false&slug=bitcoin-up-or-down-2026-07-18-1205");
    assert!(!q.contains("order=") && !q.contains("limit="));
    assert_eq!(gamma_slug_query("abc", false), "slug=abc");
    // anything outside the unreserved set is percent-encoded rather than injected raw.
    assert_eq!(gamma_slug_query("a b&c=d", false), "slug=a%20b%26c%3Dd");
}

#[test]
fn gamma_keyset_query_filters_active_open_by_volume() {
    // no offset: the keyset cursor names the next page
    assert_eq!(
        gamma_keyset_query(true, 500),
        "active=true&closed=false&limit=500&order=volumeNum&ascending=false"
    );
    // active_only=false drops the active/closed filters (browse everything)
    assert_eq!(gamma_keyset_query(false, 20), "limit=20&order=volumeNum&ascending=false");
}

/// The keyset answers the point lookups read, as MEASURED 2026-11-17: a found market or event in
/// its list, nothing found an EMPTY list (never an error), and a refusal or the deprecated route's
/// bare array an error (never "not listed").
#[test]
fn the_keyset_lookup_answers_read_as_measured() {
    let found = serde_json::json!({ "markets": canned() });
    let (markets, next) = parse_keyset_page(&found).unwrap();
    assert_eq!(markets.len(), 3, "the parser's own skip of an entry with no question");
    assert_eq!(next, None);
    assert_eq!(
        exact_slug_market(markets, "new-rhianna-album-before-gta-vi-926").map(|m| m.id),
        Some("540817".to_string())
    );
    let (none, _) = parse_keyset_page(&serde_json::json!({ "markets": [] })).unwrap();
    assert!(
        none.is_empty(),
        "an unlisted slug or a resolved market's token: `{{\"markets\": []}}`"
    );
    assert!(parse_keyset_page(&canned()).is_err(), "the deprecated list route's bare array");
    let events =
        serde_json::json!({ "events": [{ "id": "7", "slug": "ev", "markets": canned() }] });
    let members = parse_gamma_events(keyset_list(&events, "events").unwrap());
    assert!(members.iter().all(|m| m.event_slug == "ev"), "nested markets know their event");
    assert!(
        keyset_list(&serde_json::json!({ "events": [] }), "events")
            .is_ok_and(|e| e == &serde_json::json!([]))
    );
    assert!(keyset_list(&serde_json::json!({ "type": "not found error" }), "events").is_err());
}

#[test]
fn decode_json_string_array_double_decodes() {
    // the load-bearing gotcha: a STRING containing a JSON array
    let v = serde_json::json!("[\"Yes\", \"No\"]");
    assert_eq!(decode_json_string_array(&v), vec!["Yes".to_string(), "No".to_string()]);
    // garbage / non-string → empty, no panic
    assert!(decode_json_string_array(&serde_json::json!("not json")).is_empty());
    assert!(decode_json_string_array(&serde_json::json!(42)).is_empty());
    assert!(decode_json_string_array(&serde_json::json!("")).is_empty());
}

#[test]
fn parse_reads_markets_and_decodes_token_ids() {
    let ms = parse_gamma_markets(&canned());
    // "bad" (no question/conditionId) is skipped → 3 markets
    assert_eq!(ms.len(), 3);
    let m = &ms[0];
    assert_eq!(m.question, "New Rihanna Album before GTA VI?");
    assert_eq!(
        m.condition_id,
        "0x1fad72fae204143ff1c3035e99e7c0f65ea8d5cd9bd1070987bd1a3316f772be"
    );
    assert_eq!(m.slug, "new-rhianna-album-before-gta-vi-926");
    assert_eq!(m.volume.to_bits(), 854399.71f64.to_bits());
    assert_eq!(m.tick_size.to_bits(), 0.01f64.to_bits());
    assert_eq!(m.outcomes, vec!["Yes".to_string(), "No".to_string()]);
    // decoded from clobTokenIds, each read back to the word Gamma sent
    assert_eq!(m.token_ids.iter().map(|t| t.word()).collect::<Vec<_>>(), ["111222", "333444"]);
    assert!(!m.neg_risk);
    // grouped neg-risk market
    assert!(ms[1].neg_risk);
    // empty clobTokenIds → empty token_ids, no panic
    assert!(ms[2].token_ids.is_empty());
}

#[test]
fn neg_risk_declared_keeps_absent_apart_from_false_and_order_min_size_parses() {
    let ms = parse_gamma_markets(&serde_json::json!([
        // no `negRisk` key, no `orderMinSize`: both unknown
        { "question": "a", "conditionId": "0x1" },
        // the venue said no; `orderMinSize` as the live number
        { "question": "b", "conditionId": "0x2", "negRisk": false, "orderMinSize": 5 },
        // the venue said yes; `orderMinSize` defensively as a decimal string
        { "question": "c", "conditionId": "0x3", "negRisk": true, "orderMinSize": "15" },
        // the legacy heuristic raises `neg_risk` but the venue declared nothing; junk min size
        { "question": "d", "conditionId": "0x4", "groupItemThreshold": "2", "orderMinSize": "x" },
        // a negative min size is no minimum
        { "question": "e", "conditionId": "0x5", "orderMinSize": -1 }
    ]));
    let got: Vec<(Option<bool>, Option<f64>)> =
        ms.iter().map(|m| (m.neg_risk_declared, m.order_min_size)).collect();
    assert_eq!(
        got,
        vec![
            (None, None),
            (Some(false), Some(5.0)),
            (Some(true), Some(15.0)),
            (None, None),
            (None, None)
        ]
    );
    assert!(ms[3].neg_risk, "the heuristic bool is unchanged");
}

/// VERBATIM live Gamma shape (2026-07-22, via arbdub) for two members of the 7-way
/// "Next Prime Minister of Ethiopia" neg-risk set — the fixture the group-identity parse pins
/// against. Field values are copied from the wire, not invented.
fn live_neg_risk_pair() -> serde_json::Value {
    serde_json::json!([
        {
            "id": "2063135",
            "question": "Will Gedion Timothewos be the next Prime Minister of Ethiopia?",
            "conditionId": "0xb6d6f15a1b5d08753653f1867ccd6126badfbe182a75159a330dc7b15336b309",
            "questionID": "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6507",
            "slug": "will-gedion-timothewos-be-the-next-prime-minister-of-ethiopia",
            "endDate": "2026-12-31T12:00:00Z",
            "active": true, "closed": false,
            "negRisk": true, "negRiskOther": false,
            "negRiskMarketID": "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6500",
            "negRiskRequestID": "0x1291bf079fc5e94bc2e72e790495aedb8e755c0b2a8fce3b60f01284c3f5ae67",
            "groupItemTitle": "Gedion Timothewos",
            "groupItemThreshold": "7",
            "orderPriceMinTickSize": 0.01,
            "outcomes": "[\"Yes\", \"No\"]",
            "outcomePrices": "[\"0.0185\", \"0.9815\"]",
            "clobTokenIds": "[\"111\", \"222\"]",
            "events": [{
                "id": "411239", "slug": "next-prime-minister-of-ethiopia",
                "title": "Next Prime Minister of Ethiopia", "ticker": "next-pm-ethiopia",
                "negRisk": true,
                "negRiskMarketID": "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6500"
            }]
        },
        {
            "id": "2063136",
            "question": "Will Belete Molla be the next Prime Minister of Ethiopia?",
            "conditionId": "0x7c97f7315a000000000000000000000000000000000000000000000000000000",
            "questionID": "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6501",
            "slug": "will-belete-molla-be-the-next-prime-minister-of-ethiopia",
            "endDate": "2026-12-31T12:00:00Z",
            "active": true, "closed": false,
            "negRisk": true,
            "negRiskMarketID": "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6500",
            "negRiskRequestID": "0x8f41e93fb2ebd2b33e72d54940bee621cf7eac4ce795a2403256e4263cba0bf1",
            "groupItemTitle": "Belete Molla",
            "groupItemThreshold": "1",
            "orderPriceMinTickSize": 0.01,
            "outcomes": "[\"Yes\", \"No\"]",
            "outcomePrices": "[\"0.008\", \"0.992\"]",
            "clobTokenIds": "[\"333\", \"444\"]",
            "events": [{
                "id": "411239", "slug": "next-prime-minister-of-ethiopia",
                "title": "Next Prime Minister of Ethiopia", "negRisk": true,
                "negRiskMarketID": "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6500"
            }]
        }
    ])
}

#[test]
fn parses_neg_risk_group_identity_from_the_live_shape() {
    let ms = parse_gamma_markets(&live_neg_risk_pair());
    assert_eq!(ms.len(), 2);
    let a = &ms[0];
    // THE group key — shared by both members
    assert_eq!(
        a.neg_risk_market_id,
        "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6500"
    );
    assert_eq!(a.neg_risk_market_id, ms[1].neg_risk_market_id, "one group key");
    assert!(a.is_neg_risk_member());
    // ...while negRiskRequestID is PER-MARKET and would NOT group them
    assert_ne!(a.neg_risk_request_id, ms[1].neg_risk_request_id);
    assert!(a.neg_risk_request_id.starts_with("0x1291bf07"));
    // groupItemThreshold is the 0-based INDEX (a decimal STRING on the wire), and it is
    // exactly questionID's last byte
    assert_eq!(a.group_item_index, Some(7));
    assert_eq!(ms[1].group_item_index, Some(1));
    assert_eq!(a.question_id, "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6507");
    assert_eq!(neg_risk_question_id(&a.neg_risk_market_id, 7).unwrap(), a.question_id);
    assert_eq!(neg_risk_question_id(&a.neg_risk_market_id, 1).unwrap(), ms[1].question_id);
    assert_eq!(a.group_item_title, "Gedion Timothewos");
    // parent event lifted off events[0]
    assert_eq!(a.event_id, "411239");
    assert_eq!(a.event_slug, "next-prime-minister-of-ethiopia");
    assert_eq!(a.event_title, "Next Prime Minister of Ethiopia");
    // outcomePrices double-decoded from decimal strings, positionally aligned
    assert_eq!(a.outcome_prices, vec![0.0185, 0.9815]);
    assert_eq!(a.yes_price(), Some(0.0185));
    assert_eq!(a.yes_token_id().map(|t| t.word()).as_deref(), Some("111"));
    assert_eq!(a.no_token_id().map(|t| t.word()).as_deref(), Some("222"));
    // and the pre-existing fields are unchanged
    assert_eq!(a.token_ids.iter().map(|t| t.word()).collect::<Vec<_>>(), ["111", "222"]);
    assert_eq!(a.outcomes, vec!["Yes".to_string(), "No".to_string()]);
    assert!(a.neg_risk);
}

#[test]
fn a_non_neg_risk_market_parses_exactly_as_before() {
    // the FIRST canned entry has no negRiskMarketID / questionID / groupItem* / events —
    // every new field must come back empty, and nothing pre-existing may change.
    let m = &parse_gamma_markets(&canned())[0];
    assert!(m.neg_risk_market_id.is_empty());
    assert!(m.neg_risk_request_id.is_empty());
    assert!(m.question_id.is_empty());
    assert!(m.group_item_title.is_empty());
    assert_eq!(m.group_item_index, None);
    assert!(m.event_id.is_empty() && m.event_slug.is_empty() && m.event_title.is_empty());
    assert!(!m.is_neg_risk_member(), "no group key => not a set member");
    // outcomePrices IS present on that entry and is now decoded
    assert_eq!(m.outcome_prices, vec![0.505, 0.495]);
    // the legacy groupItemThreshold-presence heuristic still raises `neg_risk` (entry 2),
    // even though that entry has no group key to group on — which is exactly why
    // `is_neg_risk_member` exists as the stricter test.
    let g = &parse_gamma_markets(&canned())[1];
    assert!(g.neg_risk);
    assert!(!g.is_neg_risk_member());
    assert_eq!(g.group_item_index, Some(2), "\"2\" parsed as the index");
}

#[test]
fn parse_gamma_events_flattens_nested_markets_and_injects_event_identity() {
    // the /events shape: the event wraps markets[], and those nested markets carry NO `events`
    // key (live-verified) — so the parent's identity must be injected.
    let event = serde_json::json!([{
        "id": "30829",
        "slug": "democratic-presidential-nominee-2028",
        "title": "Democratic Presidential Nominee 2028",
        "negRisk": true,
        "negRiskMarketID": "0x2c3d7e0eee6f058be3006baabf0d54a07da254ba47fe6e3e095e7990c7814700",
        "markets": [
            { "id": "1", "question": "Oprah Winfrey?", "conditionId": "0xe06a7e94cf",
              "questionID": "0x2c3d7e0eee6f058be3006baabf0d54a07da254ba47fe6e3e095e7990c7814700",
              "negRiskMarketID": "0x2c3d7e0eee6f058be3006baabf0d54a07da254ba47fe6e3e095e7990c7814700",
              "groupItemTitle": "Oprah Winfrey", "groupItemThreshold": "0", "active": true,
              "outcomes": "[\"Yes\",\"No\"]", "outcomePrices": "[\"0.0045\",\"0.9955\"]",
              "clobTokenIds": "[\"1\",\"2\"]" },
            // a nested market that omitted its own group key: the event's fills in
            { "id": "2", "question": "Bernie Sanders?", "conditionId": "0x30cfb88755",
              "groupItemTitle": "Bernie Sanders", "groupItemThreshold": "1", "active": true,
              "outcomes": "[\"Yes\",\"No\"]", "outcomePrices": "[\"0.0065\",\"0.9935\"]",
              "clobTokenIds": "[\"3\",\"4\"]" }
        ]
    }]);
    let ms = parse_gamma_events(&event);
    assert_eq!(ms.len(), 2, "flattened out of the event");
    for m in &ms {
        assert_eq!(m.event_id, "30829");
        assert_eq!(m.event_slug, "democratic-presidential-nominee-2028");
        assert_eq!(m.event_title, "Democratic Presidential Nominee 2028");
        assert_eq!(
            m.neg_risk_market_id,
            "0x2c3d7e0eee6f058be3006baabf0d54a07da254ba47fe6e3e095e7990c7814700",
            "own key kept, missing key filled from the event"
        );
    }
    assert_eq!(ms[0].group_item_index, Some(0));
    assert_eq!(ms[1].group_item_index, Some(1));
    // an event with no markets contributes nothing; a non-array is empty, no panic
    assert!(parse_gamma_events(&serde_json::json!([{ "id": "x", "slug": "y" }])).is_empty());
    assert!(parse_gamma_events(&serde_json::json!({})).is_empty());
}

#[test]
fn neg_risk_question_id_replaces_the_last_byte_only() {
    const MID: &str = "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6500";
    assert_eq!(
        neg_risk_question_id(MID, 0).unwrap(),
        "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f6500"
    );
    assert_eq!(
        neg_risk_question_id(MID, 127).unwrap(),
        "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f657f"
    );
    assert_eq!(
        neg_risk_question_id(MID, 255).unwrap(),
        "0x55ab76d092f682bf5cbb7e14f13ee12f8410ce7cc1b7906f23b8fb56c11f65ff"
    );
    // works without the 0x prefix, and always emits one
    assert_eq!(neg_risk_question_id(&MID[2..], 1).unwrap(), neg_risk_question_id(MID, 1).unwrap());
    // refusals: an index that does not fit one byte, and a malformed key
    assert_eq!(neg_risk_question_id(MID, 256), None);
    assert_eq!(neg_risk_question_id("0xdead", 1), None);
    assert_eq!(neg_risk_question_id("", 1), None);
    assert_eq!(neg_risk_question_id(&"z".repeat(64), 1), None);
}

#[test]
fn decode_json_string_f64_array_double_decodes_decimal_strings() {
    let v = serde_json::json!("[\"0.0185\", \"0.9815\"]");
    assert_eq!(decode_json_string_f64_array(&v), vec![0.0185, 0.9815]);
    // an unparseable element becomes 0.0 rather than dropping the array (alignment matters)
    assert_eq!(decode_json_string_f64_array(&serde_json::json!("[\"x\",\"1\"]")), vec![0.0, 1.0]);
    assert!(decode_json_string_f64_array(&serde_json::json!("")).is_empty());
    assert!(decode_json_string_f64_array(&serde_json::json!(7)).is_empty());
}

/// `/events/keyset?slug=` sends the same string as `/markets/keyset?slug=` (the expected values are
/// the bytes the former `gamma_event_slug_query` copy built).
#[test]
fn the_event_lookup_sends_the_exact_slug_query() {
    assert_eq!(
        gamma_slug_query("next-prime-minister-of-ethiopia", true),
        "active=true&closed=false&slug=next-prime-minister-of-ethiopia"
    );
    assert_eq!(gamma_slug_query("abc", false), "slug=abc");
    assert!(!gamma_slug_query("abc", true).contains("order="));
}

/// `GammaClient::by_slug` and `::closed_by_slug` share ONE exact-slug re-check (both pre-merge
/// copies compared lower-cased slugs with `==`): any case matches, a prefix never does.
#[test]
fn exact_slug_market_matches_any_case_and_never_a_prefix() {
    let markets = parse_gamma_markets(&canned());
    let found =
        exact_slug_market(markets.clone(), "NEW-RHIANNA-ALBUM-BEFORE-GTA-VI-926").map(|m| m.slug);
    assert_eq!(found.as_deref(), Some("new-rhianna-album-before-gta-vi-926"));
    assert!(exact_slug_market(markets, "new-rhianna-album").is_none());
}

/// MEASURED live 2026-10-26 (list route) and 2026-11-17 (keyset route): `slug=<resolved market>`
/// answers no market and only `closed=true&slug=…` finds it, so the resolved-market lookup is its own,
/// exact, encoded query.
#[test]
fn gamma_closed_slug_query_asks_for_resolved_markets_by_exact_slug() {
    assert_eq!(
        gamma_closed_slug_query("will-donald-trump-win-the-2024-us-presidential-election"),
        "closed=true&slug=will-donald-trump-win-the-2024-us-presidential-election"
    );
    assert_eq!(gamma_closed_slug_query("a b&c=d"), "closed=true&slug=a%20b%26c%3Dd");
    assert!(
        !gamma_closed_slug_query("abc").contains("order=")
            && !gamma_slug_query("abc", false).contains("closed")
    );
}

#[test]
fn gamma_token_query_is_an_exact_outcome_token_lookup() {
    let token = vike_model::PolymarketTokenId::from_word("12345678901234567890").unwrap();
    assert_eq!(gamma_token_query(token), "clob_token_ids=12345678901234567890");
}

/// `clobTokenIds` is read at the door ALL OR NONE: positional with `outcomes`, so one entry that is no token id
/// word lists the market with no tokens, never a shifted list.
#[test]
fn clob_token_ids_are_read_all_or_none() {
    let market = |ids: &str| {
        serde_json::json!([{ "question": "q", "conditionId": "0xc", "outcomes": "[\"Yes\", \"No\"]",
            "clobTokenIds": ids }])
    };
    let read = parse_gamma_markets(&market("[\"111\", \"222\"]"));
    assert_eq!(read[0].token_ids.iter().map(|t| t.word()).collect::<Vec<_>>(), ["111", "222"]);
    for bad in
        ["[\"111\", \"0x22\"]", "[\"111\", \"0222\"]", "[\"111\", \"\"]", "[\"111\", \"tok\"]"]
    {
        assert!(parse_gamma_markets(&market(bad))[0].token_ids.is_empty(), "{bad}");
    }
}

/// `acceptingOrders` keeps "Gamma did not say" apart from "Gamma said no" (the live read of a
/// resolved market: `active: true`, `closed: true`, `acceptingOrders: false`).
#[test]
fn accepting_orders_is_kept_as_sent() {
    let base = |extra: serde_json::Value| {
        let mut row = serde_json::json!({
            "question": "q", "conditionId": "0xc", "slug": "s", "active": true, "closed": false,
        });
        row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        parse_gamma_markets(&serde_json::json!([row])).remove(0)
    };
    assert_eq!(base(serde_json::json!({})).accepting_orders, None);
    assert_eq!(base(serde_json::json!({ "acceptingOrders": true })).accepting_orders, Some(true));
    assert_eq!(base(serde_json::json!({ "acceptingOrders": false })).accepting_orders, Some(false));
    assert_eq!(base(serde_json::json!({ "acceptingOrders": "false" })).accepting_orders, None);
}

#[test]
fn resolution_ts_ms_parses_rfc3339_utc() {
    let mk = |end: &str| GammaMarket {
        id: "1".into(),
        question: "q".into(),
        condition_id: "0x1".into(),
        slug: "s".into(),
        end_date: end.into(),
        volume: 0.0,
        liquidity: 0.0,
        active: true,
        closed: false,
        neg_risk: false,
        tick_size: 0.01,
        outcomes: vec![],
        token_ids: vec![],
        ..Default::default()
    };
    // epoch anchors (cross-checked against `date -u -d ... +%s`)
    assert_eq!(mk("1970-01-01T00:00:00Z").resolution_ts_ms(), Some(0));
    assert_eq!(mk("2000-01-01T00:00:00Z").resolution_ts_ms(), Some(946_684_800_000));
    // the canned catalog value in this file
    assert_eq!(mk("2026-07-31T12:00:00Z").resolution_ts_ms(), Some(1_785_499_200_000));
    // a fraction floored to the millisecond, and a space separator
    assert_eq!(mk("2026-07-31T12:00:00.500Z").resolution_ts_ms(), Some(1_785_499_200_500));
    assert_eq!(mk("2026-07-31 12:00:00Z").resolution_ts_ms(), Some(1_785_499_200_000));
    // an offset is APPLIED (E8), and a stamp with no zone is read as UTC
    assert_eq!(mk("2026-07-31T08:00:00-04:00").resolution_ts_ms(), Some(1_785_499_200_000));
    assert_eq!(mk("2026-07-31T12:00:00").resolution_ts_ms(), Some(1_785_499_200_000));
    // absent / malformed → None (never panics)
    assert_eq!(mk("").resolution_ts_ms(), None);
    assert_eq!(mk("x").resolution_ts_ms(), None);
    assert_eq!(mk("2026-13-01T00:00:00Z").resolution_ts_ms(), None); // month 13
}

#[test]
fn gamma_markets_without_reward_fields_have_default_rewards() {
    // the canned catalog markets carry no reward fields → the additive field is inert/default,
    // so nothing that parsed before this field existed changes.
    for m in parse_gamma_markets(&canned()) {
        assert_eq!(m.rewards, crate::instrument::rewards::RewardsConfig::default());
        assert!(!m.rewards.earns_rewards());
    }
}

#[test]
fn gamma_market_with_reward_fields_parses_min_size_and_max_spread() {
    let json = serde_json::json!([{
        "id": "1", "question": "rewarded?", "conditionId": "0xr", "slug": "r",
        "endDate": "2026-08-01T00:00:00Z", "active": true, "closed": false,
        "orderPriceMinTickSize": 0.01,
        "outcomes": "[\"Yes\",\"No\"]", "clobTokenIds": "[\"1\",\"2\"]",
        "rewardsMinSize": 50.0, "rewardsMaxSpread": 3.5
    }]);
    let m = &parse_gamma_markets(&json)[0];
    assert_eq!(m.rewards.min_size, 50.0);
    assert_eq!(m.rewards.max_spread, 3.5); // cents, verbatim
    assert!(m.rewards.earns_rewards());
    // Gamma carries neither of these — they stay at the zero default until enriched off the CLOB.
    assert_eq!(m.rewards.daily_rate, 0.0);
    assert_eq!(m.rewards.min_order_age_secs, 0);
}
