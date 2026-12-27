use super::*;
use vike_model::VENUES;

/// **The verbatim matrix pin** (the `venue_caps`/`tif` discipline): the whole table as one
/// list of `(venue, answer)` pairs, in roster order: `armed` around the clock, `market hours`
/// (armed while open, decision 0336) or `inert`. A row that moves has to move here too, in a diff
/// a reviewer reads as "this venue now cancels its book on a link death".
#[test]
fn the_link_deadman_matrix_is_pinned() {
    let answer = |row: LinkDeadMan| match row {
        LinkDeadMan::Armed { .. } => "armed",
        LinkDeadMan::SessionBounded { .. } => "market hours",
        LinkDeadMan::Inert { .. } => "inert",
    };
    let matrix: Vec<(&str, &str)> =
        VENUES.iter().map(|v| (*v, answer(link_deadman_default(crate::venue_of(v))))).collect();
    assert_eq!(
        matrix,
        vec![
            ("binance", "armed"),
            ("bybit", "armed"),
            ("okx", "armed"),
            ("deribit", "armed"),
            ("oanda", "market hours"),
            ("ig", "market hours"),
            ("fxcm", "market hours"),
            ("dukascopy", "market hours"),
            ("polymarket", "armed"),
            ("ibkr", "market hours"),
            ("ctrader", "market hours"),
            ("alpaca", "market hours"),
            ("aster", "armed"),
            ("hyperliquid", "armed"),
        ],
        "the link-dead-man default moved for some venue — if that is intended, the row's \
             own reason must say what was OBSERVED to justify it"
    );
}

/// A row that is not armed must SAY why in terms an operator can act on. An empty or one-word
/// reason is how a silent default gets reintroduced wearing a variant name.
#[test]
fn every_row_reason_is_an_argument() {
    for venue in VENUES {
        match link_deadman_default(crate::venue_of(venue)) {
            LinkDeadMan::Armed { emitter, scope } => {
                assert!(
                    emitter.contains(".rs") && emitter.contains('\''),
                    "{venue}'s Armed row must cite the emitter as `path`'s `symbol`: \
                         {emitter:?}"
                );
                assert!(scope.len() > 30, "{venue}'s Armed row states no scope: {scope:?}");
            }
            LinkDeadMan::SessionBounded { why } | LinkDeadMan::Inert { why } => assert!(
                why.len() > 30 && why.contains(' '),
                "{venue}'s off reason is not something an operator can act on: {why:?}"
            ),
        }
    }
}

/// The off/on split IS the `off_reason` split — every venue not armed around the clock reports
/// one, every armed one reports none. The mount-time report reads exactly this pair.
#[test]
fn only_an_unarmed_venue_carries_a_reason() {
    for venue in VENUES {
        let row = link_deadman_default(crate::venue_of(venue));
        assert_eq!(
            row.is_on(),
            row.off_reason().is_none(),
            "{venue}: an armed row must carry no off-reason and an unarmed one must carry one"
        );
    }
}

/// ⚠ **An ARMED venue must have answered its OWN close-analogue**, not merely failed to be an
/// FX venue. "24/7" is a property of an exchange's hours; every venue still has SOMETHING that
/// looks like a close from a feed's point of view, and the row has to say what it is and how
/// it is disclosed. Polymarket's is a market RESOLVING (its scheduled CLOB maintenance is the
/// other one), and the sibling test below can never catch a missing answer here because an
/// armed venue is by construction not in its list.
#[test]
fn an_armed_venue_states_how_its_own_close_analogue_is_disclosed() {
    let LinkDeadMan::Armed { scope, .. } = link_deadman_default(Venue::Polymarket) else {
        panic!("polymarket is expected to be an Armed row — the matrix pin above says so")
    };
    assert!(
        scope.contains("RESOLVES") && scope.contains("maintenance"),
        "the polymarket row must state BOTH of its close-analogues and how each is \
             disclosed — a resolution and a maintenance window: {scope:?}"
    );
}

/// ⚠ **The four CEX rows must cite the TICK PUMP, not the DOM lane alone** — because the tick
/// pump is the lane `vike-tradehub`'s live mount subscribes, and the DOM lane is the one it
/// does not. A row that names only `depth_main` is the state this table shipped in on
/// 2026-09-05: honest about the adapter, and describing an emitter the daemon holding real
/// orders could not hear. Asserted on the row's own text because that text is what an operator
/// is shown, and because dropping the pump's `disclose_link` would otherwise leave this table
/// green while the daemon silently stopped arming.
#[test]
fn the_cex_rows_cite_the_tick_pump_the_daemon_actually_subscribes() {
    // Every CEX row's two emitters are the one market-data engine's (decision 0333): its tick pump's hold and the DOM
    // lane.
    for (venue, needle, dom) in [
        ("binance", "client.rs's hold_ticks", "DataClientBusLane"),
        ("aster", "client.rs's hold_ticks", "DataClientBusLane"),
        ("bybit", "client.rs's hold_ticks", "DataClientBusLane"),
        ("okx", "client.rs's hold_ticks", "DataClientBusLane"),
    ] {
        let LinkDeadMan::Armed { emitter, scope } = link_deadman_default(crate::venue_of(venue))
        else {
            panic!("{venue} is expected to be an Armed row — the matrix pin above says so")
        };
        assert!(
            emitter.contains(needle),
            "{venue}'s row must cite the tick-pump emitter ({needle}), not the DOM lane \
                 alone — that lane is the one vike-tradehub does NOT subscribe: {emitter:?}"
        );
        assert!(
            emitter.contains(dom),
            "{venue}'s row must ALSO keep citing the DOM lane — vike-app subscribes that one, \
                 and a row naming one emitter of two describes half the roster of mounts: \
                 {emitter:?}"
        );
        assert!(
            scope.contains("tick pump"),
            "{venue}'s scope must name the tick pump, since that is the subscription a live \
                 daemon's arming actually rests on: {scope:?}"
        );
    }
}

/// ⚠ **The rule the whole table exists for**: no venue whose market has SESSIONS is armed around
/// the clock; each is armed only while its market is open (decision 0336). Stated as its own test
/// over the FX/equity set rather than left implicit in the matrix, because arming one of these
/// around the clock is precisely the defect that made the silence-observing switch opt-in
/// (`vike_config::Policy::deadman_timeout_ms`'s doc, and decision 0038). The FX venues' own clock
/// closes; alpaca's and ibkr's closes per symbol (a share's session), which their venue alone
/// cannot say (`crate::session::session_for`).
#[test]
fn every_session_venue_is_armed_on_market_hours_only() {
    for venue in ["oanda", "ig", "ctrader", "fxcm", "alpaca", "ibkr", "dukascopy"] {
        let row = link_deadman_default(crate::venue_of(venue));
        assert!(
            row.obeys_market_hours() && !row.is_on(),
            "{venue}'s market CLOSES — it is armed while open, never around the clock"
        );
    }
    for venue in ["oanda", "ig", "ctrader", "fxcm", "dukascopy"] {
        let v = crate::venue_of(venue);
        assert_eq!(crate::session::session_for(v), crate::session::FX_WEEK, "{venue}");
    }
    // ...and no 24/7 venue sleeps: its clock never closes, so the row would be a clock with nothing
    // to say.
    for venue in VENUES {
        let v = crate::venue_of(venue);
        if crate::session::is_crypto_native(v) || *venue == "polymarket" {
            assert!(!link_deadman_default(v).obeys_market_hours(), "{venue}");
        }
    }
}

/// The reopen grace is one venue fact: five minutes, a login plus one retry step at the open.
#[test]
fn the_reopen_grace_is_five_minutes() {
    assert_eq!(LINK_DEADMAN_REOPEN_GRACE, std::time::Duration::from_secs(300));
}

/// The two reserved stream words name their own source, and nothing else does: every word a venue
/// bridge actually discloses (`"quotes"`, `"trades"`, `"book"`, `"depth"`, `"ticks"`, a bar
/// interval) and the recorder's tape hole stay [`DeadManLinkSource::Venue`]. The words are read EXACTLY
/// where they become a `StreamWord` (no prefix, no case fold: `crates/vike-model/src/stream/word_tests.rs`),
/// so a venue lane can never be mistaken for a hub link.
#[test]
fn link_source_of_reads_only_the_two_reserved_words() {
    assert_eq!(DeadManLinkSource::of(StreamWord::TradeLink), DeadManLinkSource::TradeLink);
    assert_eq!(DeadManLinkSource::of(StreamWord::StrategyLink), DeadManLinkSource::StrategyLink);
    for venue_word in ["quotes", "trades", "book", "depth", "ticks", "tape-hole", "1m", "1h"] {
        let word = StreamWord::from_word(venue_word).expect("a stream word");
        assert_eq!(DeadManLinkSource::of(word), DeadManLinkSource::Venue, "{venue_word:?}");
    }
}

/// The reserved words are pinned verbatim: they cross the wire from the remote clients' producers
/// and the dead-man reads them back, so a rename on one side is a silently inert latch. Both are
/// `vike_model::StreamWord`'s (pinned there too), and the strategy link's must never meet the trade link's.
#[test]
fn the_reserved_stream_words_are_pinned() {
    assert_eq!(StreamWord::TradeLink.to_string(), "gateway-trade");
    assert_eq!(StreamWord::StrategyLink.to_string(), "gateway-strat");
}

/// The tick pump's link word is the venue's own socket (no reserved word).
#[test]
fn the_tick_link_word_is_a_venue_word() {
    assert_eq!(DeadManLinkSource::of(StreamWord::TickLink), DeadManLinkSource::Venue);
}
