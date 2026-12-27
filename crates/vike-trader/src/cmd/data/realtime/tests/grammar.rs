//! `data realtime`'s grammar: the lane words, the spec, `--for`, `--depth`, the output axis, the verb roster and the help.

use super::*;

// ── the grammar ──────────────────────────────────────────────────────────────────────────

/// EVERY lane is reachable by the word this group advertises. The roster is `StreamLabel::ALL`,
/// complete by construction (the macro that declares the enum builds it), so a new lane needs no
/// edit here to be typeable.
#[test]
fn every_lane_is_reachable_by_the_word_it_advertises() {
    for lane in StreamLabel::ALL.iter().copied() {
        let word = lane.word();
        assert_eq!(parse_lane(word), Ok(lane), "`--lane {word}` must resolve to {lane:?}");
        assert!(lane_roster().contains(word), "the roster must name {word}: {}", lane_roster());
    }
}

/// The CLI word IS the wire's own lane label, pinned in both directions.
///
/// ⚠ The lane's word is `vike_model::StreamLabel::word`, the feeds' own, so a rename in THAT vocabulary
/// would silently rename an operator's flag value. This is what makes that visible: if it
/// reddens, the decision is whether the word an operator types moves with the feed's label — not
/// whether to re-spell it here.
#[test]
fn the_lane_words_are_the_wires_own_labels() {
    assert_eq!(StreamLabel::Depth.word(), "depth");
    assert_eq!(StreamLabel::Book.word(), "book");
    assert_eq!(StreamLabel::Trades.word(), "trades");
    // ...and the parse round-trips through the wire's own reader, so this verb cannot accept a
    // word the wire would not.
    for lane in StreamLabel::ALL {
        assert_eq!(StreamLabel::from_word(lane.word()), Some(lane));
    }
}

/// §8.3: a bar lane is refused BY NAME with where a closed bar is, and an unknown word gets a DIFFERENT
/// answer, so this cannot be passing because every value is refused alike.
#[test]
fn the_bar_lane_is_refused_by_name_with_its_reason() {
    let bars = parse_lane("bars").expect_err("there is no bar lane");
    assert!(bars.contains("data history fetch"), "a bar is history, and it says where: {bars}");

    let unknown = parse_lane("frobnicate").expect_err("not a lane");
    assert!(unknown.contains("unknown"), "an unknown word is not a designed one: {unknown}");
    assert!(!unknown.contains("data history fetch"), "{unknown}");
}

/// **A quote renders with its age and its delay word in both forms**, and neither form invents a
/// label for a stream that never said one.
#[test]
fn a_quote_row_carries_its_age_and_its_delay_word() {
    use vike_datahub_client::market::MarketDataFrameQuote;
    let quote = |delay| {
        MarketDataFrame::Quote(MarketDataFrameQuote {
            venue: "ibkr".into(),
            symbol: "AAPL".into(),
            bid: 190.1,
            ask: 190.2,
            bid_size: 1.0,
            ask_size: 2.0,
            venue_timestamp: 7,
            age_ms: 1_500,
            delay,
            sequence: 3,
        })
    };
    let delayed = quote(Some(vike_model::StreamDelay::DELAYED));
    assert_eq!(row(&delayed)["delay"], "delayed");
    assert_eq!(row(&delayed)["bid"], 190.1);
    assert_eq!(row(&delayed)["age_ms"], 1_500);
    assert!(table_line(&delayed).contains("1500 ms old, delayed"), "{}", table_line(&delayed));
    assert!(row(&quote(None))["delay"].is_null());
    assert!(!table_line(&quote(None)).contains("delayed"));

    let mut tally = Tally::default();
    count_frame(&mut tally, &delayed);
    assert_eq!(tally.events, 1, "a quote is an event: `--events` counts it");
}

/// The refusal says a window opens nothing at the venue, and that it is worth asking again.
#[test]
fn a_not_held_refusal_says_it_opens_nothing_and_can_change() {
    let asked = MarketDataSpec {
        venue: "oanda".into(),
        symbol: "EUR_USD".into(),
        lane: StreamLabel::Quotes,
        depth_levels: None,
    };
    let why = refusal_sentence(&asked, &MarketDataRefusal::NotHeld);
    assert!(why.contains("only joins"), "{why}");
    assert!(
        why.ends_with("This is a CAP and can free up — the same line may work later."),
        "it is not permanent: {why}"
    );
}

/// §8.3's headline: a `watch` with no bound is a USAGE error naming all three ways to give one.
#[test]
fn an_unbounded_stream_must_be_asked_for() {
    let err = parse(&watch(&["--lane", "trades"]), None).expect_err("no bound");
    assert!(err.contains("BOUNDED by default"), "{err}");
    for way in ["--for", "--events", "--unbounded"] {
        assert!(err.contains(way), "the refusal must name {way}: {err}");
    }
    // ...and each of the three IS accepted, which is what stops this passing because `watch`
    // refuses everything.
    for bound in [vec!["--for", "30s"], vec!["--events", "5"], vec!["--unbounded"]] {
        let mut argv = watch(&["--lane", "trades"]);
        argv.extend(bound.iter().map(|s| (*s).to_string()));
        assert!(parse(&argv, None).is_ok(), "{bound:?} is a bound: {argv:?}");
    }
    // BOTH together is one bound, not a contradiction — whichever lands first.
    let both = parse(&watch(&["--lane", "trades", "--for", "30s", "--events", "5"]), None)
        .expect("both is one bound");
    assert_eq!(
        both.bound,
        Bound::First { events: Some(5), duration: Some(Duration::from_secs(30)) }
    );
    // ...while --unbounded WITH one is the contradiction.
    let clash = parse(&watch(&["--lane", "trades", "--for", "30s", "--unbounded"]), None)
        .expect_err("a stop and a never");
    assert!(clash.contains("contradicts"), "{clash}");
}

/// `--for` admits SECONDS — which `vike_model::time::parse_span` deliberately does not — and
/// refuses the spans that mean something else here, each by name.
#[test]
fn the_for_grammar_is_seconds_minutes_hours_and_says_why_it_stops_there() {
    assert_eq!(parse_for("30s"), Ok(Duration::from_secs(30)));
    assert_eq!(parse_for("5m"), Ok(Duration::from_secs(300)));
    assert_eq!(parse_for("2h"), Ok(Duration::from_secs(7_200)));
    // The workspace grammar's own refusals, kept: a bare number and a zero count.
    assert!(parse_for("90").expect_err("no unit").contains("no unit"));
    assert!(parse_for("0s").expect_err("zero").contains("zero-length"));
    // The units that are refused BY NAME, with what they mean here.
    for long in ["1d", "2w", "3mo", "1y"] {
        let why = parse_for(long).expect_err("longer than a watch");
        assert!(why.contains("record"), "{long}: it must name the verb that is for it: {why}");
        assert!(why.contains("--unbounded"), "{long}: ...and what exists today: {why}");
    }
    let bars = parse_for("500bars").expect_err("no bar lane");
    assert!(bars.contains("no bar lane"), "{bars}");
    // The `M`/`m` trap this workspace's own duration grammar refuses for the same reason.
    let upper = parse_for("1M").expect_err("M is not a unit here");
    assert!(upper.contains("minutes"), "{upper}");
}

/// The SPEC grammar: two parts, the venue unvalidated, the symbol validated by the WIRE's own
/// rule — and a three-part series spelling refused with where an interval belongs.
#[test]
fn the_spec_is_a_live_key_and_a_series_spelling_is_refused_by_name() {
    assert_eq!(
        parse_key("binance:BTCUSDT"),
        Ok(Key { venue: "binance".into(), symbol: "BTCUSDT".into() })
    );
    // ⚠ `@` is NOT a group marker here: hyperliquid spells real instruments that way, and the
    // symbol is handed to the venue verbatim.
    assert_eq!(
        parse_key("hyperliquid:@107"),
        Ok(Key { venue: "hyperliquid".into(), symbol: "@107".into() })
    );
    // A venue nobody has heard of is NOT refused here — the reachable set belongs to the server.
    assert!(parse_key("frobnicate:X").is_ok(), "no venue roster lives in this crate");

    let series = parse_key("binance:BTCUSDT:1h").expect_err("a series, not a key");
    assert!(series.contains("INTERVAL"), "{series}");
    assert!(series.contains("data history"), "it must say where an interval belongs: {series}");
    for bad in ["binance", "binance:", ":BTCUSDT", "", "a:b:c:d"] {
        assert!(parse_key(bad).is_err(), "{bad:?} is not VENUE:SYMBOL");
    }
    // The SYMBOL rule is the wire's own, reached before a socket opens — a blank one and an
    // over-long one are both the validator's words, forwarded.
    let long = parse_key(&format!("binance:{}", "A".repeat(97)))
        .expect_err("over MARKET_DATA_MAX_SYMBOL_BYTES");
    assert!(long.contains("97"), "the validator names the length: {long}");
}

/// A positional carrying an `=` survives the flag splitter WHOLE.
///
/// ⚠ The hand-rolled flag loop this crate used to carry split every token on its first `=`, which
/// is right for a flag and wrong for a positional — `crate::cmd::data::source` shipped the
/// truncating version and its own comment records what it cost; `clap` reads a positional whole.
/// The symbol is handed to the venue VERBATIM, so a parser that kept the head and dropped the tail
/// would subscribe to something nobody typed.
#[test]
fn a_spec_carrying_an_equals_is_reassembled_rather_than_truncated() {
    let args = parse_of(&["watch", "binance:A=B", "--lane", "trades", "--events", "1"])
        .expect("`A=B` is part of a symbol, not a flag and its value");
    assert_eq!(args.key.expect("a key").symbol, "A=B", "the tail may not be silently dropped");
}

/// `--depth` belongs to the two BOOK lanes, is refused on `trades` by name, and a value above
/// the wire's ceiling is CARRIED rather than clamped here — the server owns that decision.
///
/// ⚠ **The REFUSED range and the ENFORCED one are now the same range, and they were not.**
/// Every unparseable value used to be refused naming `(1..=MARKET_DATA_DEPTH_LEVELS_CEILING)`, a bound
/// [`parse_depth`] does not apply and [`usage`] says is never applied — so `--depth 5000` was
/// accepted in silence (the first case below) while `--depth 70000` was refused for being "not
/// a whole number ... (1..=200)". Both halves of that sentence were false. The boundary cases
/// are what hold the one rule that replaced it: this side refuses only what cannot be SENT.
#[test]
fn depth_is_a_book_flag_and_the_client_clamps_nothing() {
    let args = parse(&watch(&["--lane", "depth", "--depth", "5000", "--events", "1"]), None)
        .expect("a depth above the ceiling is the server's to clamp");
    assert_eq!(args.depth, Some(5000), "the RAW request rides to the wire");

    let trades = parse(&watch(&["--lane", "trades", "--depth", "10", "--events", "1"]), None)
        .expect_err("a print has no levels");
    assert!(trades.contains("--depth does not apply"), "{trades}");
    assert!(trades.contains("IGNORES"), "it must say why silence would be worse: {trades}");

    assert!(parse_depth("0").expect_err("empty ladder").contains("empty ladder"));

    // THE BOUNDARY, both sides of it. The largest sendable number is accepted...
    assert_eq!(parse_depth(&u16::MAX.to_string()), Ok(u16::MAX));
    // ...and one past it is the ONE refusal, which names the field rather than a ceiling.
    let over = parse_depth("70000").expect_err("a u16 field cannot carry 70000");
    assert!(over.contains("u16"), "the refusal names the bound it actually applies: {over}");
    assert!(over.contains(&u16::MAX.to_string()), "...and its size: {over}");
    assert!(
        !over.contains(&format!("1..={MARKET_DATA_DEPTH_LEVELS_CEILING}")),
        "it may not advertise a range nothing enforces: {over}"
    );
    // ...and a value that is not a number at all gets the OTHER answer, so neither is passing
    // because everything is refused alike.
    let typo = parse_depth("x").expect_err("not a number");
    assert!(typo.contains("not a whole number"), "{typo}");
    assert!(!typo.contains("u16"), "a typo is a spelling question, not a transport one: {typo}");

    // ⚠ The `--depth` help states the same rule, and states it as the wire's own number — the
    // three spellings (this parser, its message and the page) agree or this reddens.
    let page = help_of(&["watch", "--help"]);
    assert!(page.contains(&u16::MAX.to_string()), "the page names the sendable maximum: {page}");
    assert!(page.contains("CLAMPED AND ACCEPTED"), "{page}");
}

/// The two verbs take DIFFERENT halves of the output axis, and each refusal names the form that
/// verb actually has.
#[test]
fn the_output_axis_splits_by_the_shape_of_the_answer() {
    // `watch` is a sequence: jsonl yes, json no, --json no.
    assert_eq!(
        parse(&watch(&["--lane", "trades", "--events", "1", "--format", "jsonl"]), None)
            .expect("jsonl is watch's machine form")
            .render,
        Some(Render::Jsonl)
    );
    let doc = parse(&watch(&["--lane", "trades", "--events", "1", "--format", "json"]), None)
        .expect_err("a stream is not one document");
    assert!(doc.contains("jsonl"), "the refusal must name the form that exists: {doc}");
    let short = parse(&watch(&["--lane", "trades", "--events", "1", "--json"]), None)
        .expect_err("--json IS --format json");
    assert!(short.contains("jsonl"), "{short}");

    // `status` is one document: json yes, jsonl no.
    assert_eq!(
        parse_of(&["status", "--json"]).expect("the workspace shorthand").render,
        Some(Render::Json)
    );
    let rows = parse_of(&["status", "--format", "jsonl"]).expect_err("status is not a stream");
    assert!(rows.contains("ONE question about ONE server"), "{rows}");

    // The contradiction is refused rather than resolved, on the verb where both are reachable.
    let clash = parse_of(&["status", "--json", "--format", "table"]).expect_err("two answers");
    assert!(clash.contains("pass one"), "{clash}");

    // ...and the formats this group does not serve are refused by NAME, not as spelling.
    for (name, needle) in [("csv", "data history get"), ("parquet", "no schema")] {
        let why = parse_render(name).expect_err("not served here");
        assert!(why.contains(needle), "`{name}` must say what it is waiting on: {why}");
    }
}

/// The STREAM follows its destination — which is what makes `| jq` and `--out FILE` agree
/// without being told twice — and the DOCUMENT verb follows the plane.
///
/// ⚠ The `status` rows are the ones that matter: with the destination rule applied to both, a
/// piped `status` answered in JSON, and the table assertions written against it passed on the
/// document's own keys. See [`default_render`] for the incident.
#[test]
fn the_stream_follows_its_destination_and_the_document_verb_follows_the_plane() {
    assert_eq!(default_render(Verb::Watch, false, true), Render::Table);
    assert_eq!(default_render(Verb::Watch, false, false), Render::Jsonl);
    // A file is not a terminal, even when stdout is one.
    assert_eq!(default_render(Verb::Watch, true, true), Render::Jsonl);
    // ...and `status` answers `table` from either side of a pipe, like every sibling verb on
    // this plane. `--json` is one word away and is how a consumer asks.
    assert_eq!(default_render(Verb::Status, false, true), Render::Table);
    assert_eq!(default_render(Verb::Status, false, false), Render::Table);
}

/// Flags that shape a STREAM are refused on `status` by name, with the verb they belong to.
#[test]
fn a_stream_flag_on_status_names_the_verb_it_belongs_to() {
    for flag in [
        vec!["--lane", "trades"],
        vec!["--depth", "10"],
        vec!["--for", "30s"],
        vec!["--events", "5"],
        vec!["--unbounded"],
        vec!["--out", "x.jsonl"],
    ] {
        let mut argv = vec!["status".to_string()];
        argv.extend(flag.iter().map(|s| (*s).to_string()));
        let err = parse(&argv, None).expect_err("a stream flag on a handshake read");
        assert!(err.contains("does not apply to `status`"), "{flag:?}: {err}");
        assert!(err.contains("data realtime watch"), "{flag:?}: {err}");
    }
    // ...and a positional is refused with what the operator probably meant.
    let pos = parse_of(&["status", "binance:BTCUSDT"]).expect_err("status takes no key");
    assert!(pos.contains("data realtime watch binance:BTCUSDT"), "{pos}");
}

/// **A SUB-GROUP is in the ROSTER even though it is not a [`Verb`]**, and an unknown word is a
/// different answer — so neither passes because everything is refused alike.
///
/// ⚠ This test used to assert that `record` was refused as "designed and not built". The verb
/// SHIPPED on 2026-09-22 and is routed by [`run`] above [`parse`], so this parser never sees
/// the word at all; what has to hold instead is that the refusals an operator DOES reach still
/// name it, which is [`SUBGROUPS`]' whole job. The old assertion is replaced rather than
/// deleted, because a roster that silently stopped naming a reachable sub-group is exactly the
/// undiscoverable-verb failure [`VERBS`]' doc records.
#[test]
fn the_roster_names_every_verb_and_every_sub_group() {
    let none = parse(&[], None).expect_err("a verb is required");
    for v in VERBS {
        assert!(none.contains(v.as_str()), "the roster must name {}: {none}", v.as_str());
    }
    for g in SUBGROUPS.iter().chain(ROUTED_VERBS) {
        assert!(none.contains(g), "the roster must name the sub-group {g}: {none}");
    }
    let unknown = parse_of(&["frobnicate"]).expect_err("not a verb");
    assert!(unknown.contains("unknown"), "{unknown}");
    for g in SUBGROUPS.iter().chain(ROUTED_VERBS) {
        assert!(unknown.contains(g), "…and it renders the same roster: {unknown}");
    }
    // Anti-vacuity: the two rosters must not be the same set, or the `SUBGROUPS` half above
    // could be passing on a `VERBS` row that happens to share the word.
    assert!(
        SUBGROUPS.iter().all(|g| VERBS.iter().all(|v| v.as_str() != *g)),
        "a sub-group that is also a verb would make this test measure nothing"
    );
}

/// The help is `clap`'s page, rendered from the declarations, so no placeholder survives and every
/// verb is documented.
///
/// ⚠ The verb check asserts on the ROW a verb heads in the command list rather than on the whole
/// page: every verb name also occurs in the surrounding prose, so a `contains` over the page would
/// pass with a verb's row deleted — the exact mistake `crate::cmd::data::catalog`'s own help test
/// records.
#[test]
fn the_help_documents_every_verb_and_leaves_no_placeholder() {
    let page = help_of(&["--help"]);
    assert!(!page.contains('{'), "an unexpanded token survived: {page}");
    for v in VERBS {
        let labelled =
            page.lines().any(|l| l.trim_start().starts_with(&format!("{} ", v.as_str())));
        assert!(labelled, "`{}` has no row of its own on the page", v.as_str());
    }
    // ...and so does every SUB-GROUP and routed verb, which is reachable from this page or from nowhere.
    for g in SUBGROUPS.iter().chain(ROUTED_VERBS) {
        let labelled = page.lines().any(|l| l.trim_start().starts_with(&format!("{g} ")));
        assert!(labelled, "the sub-group `{g}` has no row of its own on the page");
    }
    // `watch`'s page carries the flags with the runtime facts rendered, never typed.
    let watch = help_of(&["watch", "--help"]);
    assert!(!watch.contains('{'), "an unexpanded token survived: {watch}");
    for lane in StreamLabel::ALL {
        assert!(watch.contains(lane.word()), "the lanes are named on the page");
    }
    assert!(
        watch.contains(&MARKET_DATA_DEPTH_LEVELS_CEILING.to_string()),
        "the ceiling is the wire's number and is expanded, never typed: {watch}"
    );
    assert!(
        watch.contains(vike_config::DEFAULT_DATAHUB_ADDRESS),
        "the default address is stated, not implied: {watch}"
    );
    assert!(watch.contains("over `ssh -L 7878:localhost:7878`"), "the port, as it read: {watch}");
    for flag in ["--lane", "--depth", "--for", "--events", "--unbounded", "--out", "--addr"] {
        assert!(watch.contains(flag), "`watch --help` must name {flag}: {watch}");
    }
    // ⚠ The page the group's own `--help` prints ends on the stdout-carries-frames disclosure.
    assert!(page.contains("STDOUT CARRIES FRAMES AND NOTHING ELSE"), "{page}");
}
