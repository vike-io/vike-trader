//! The node's own readings: orders, positions, keys, uptime, the sentinel, counters, logs, alerts, journal.

use super::*;

// ---- orders, positions, prices, keys ----

#[test]
fn resting_orders_are_counted_the_terminal_ones_are_not_and_the_age_is_not_guessed() {
    let mut snap = healthy();
    snap.orders = vec![
        order("c-1", "FILLED"),
        order("c-2", "ACCEPTED"),
        order("c-3", "PARTIALLY_FILLED"),
        order("c-4", "CANCELED"),
        order("c-5", "REJECTED"),
    ];
    let checks = judged(snap);
    let orders = only(&checks, "orders");
    assert_eq!(orders.status, Status::Pass);
    // Each status by its FSM word (`OrderViewWire::status`).
    assert!(
        orders.detail.starts_with("2 resting (ACCEPTED x1, PARTIALLY_FILLED x1)"),
        "{}",
        orders.detail
    );
    assert!(
        orders.detail.contains("first in registry order: c-2 bybit ETHUSDT"),
        "{}",
        orders.detail
    );
    // None of them carries an age (a node that predates the field): said as such, never guessed.
    let age = only(&checks, "order-age");
    assert_eq!(age.status, Status::Unknown);
    assert!(
        age.detail.contains("unknown (node too old)") && age.detail.contains("grep -F 'c-2'"),
        "{}",
        age.detail
    );
}

/// The oldest resting order is judged by the node's own count: under a day is a PASS naming it, over
/// a day is a WARN, a terminal order's age is ignored, and one order without an age does not hide
/// the ages of the others.
#[test]
fn the_oldest_resting_orders_age_is_judged_against_a_day() {
    let judged_with = |orders: Vec<OrderViewWire>| {
        let mut snap = healthy();
        snap.orders = orders;
        let checks = judged(snap);
        only(&checks, "order-age").clone()
    };

    let young = judged_with(vec![
        aged("c-1", "ACCEPTED", 5 * 60 * 1000),
        aged("c-2", "ACCEPTED", 3 * HOUR_MS),
        order("c-3", "ACCEPTED"), // no age: ignored, not zero
    ]);
    assert_eq!(young.status, Status::Pass);
    assert_eq!(young.detail, "the oldest resting order is 3h 0m old: c-2 bybit ETHUSDT");

    // Exactly a day is not yet "older than a day"; one second past it is.
    assert_eq!(judged_with(vec![aged("c-1", "ACCEPTED", DAY_MS)]).status, Status::Pass);
    let stale =
        judged_with(vec![aged("c-1", "ACCEPTED", DAY_MS + 1000), aged("c-2", "NEW", 60_000)]);
    assert_eq!(stale.status, Status::Warn);
    assert!(stale.detail.contains("1d 0h old (over 24h): c-1 bybit ETHUSDT"), "{}", stale.detail);
    assert!(stale.detail.contains("a restart resets the clock"), "{}", stale.detail);

    // A FILLED order's age is not a resting order's: only the resting one is judged.
    let ended = judged_with(vec![aged("c-1", "FILLED", 3 * DAY_MS), aged("c-2", "ACCEPTED", 1000)]);
    assert_eq!(ended.status, Status::Pass);
    assert!(ended.detail.contains("1s old: c-2"), "{}", ended.detail);
}

/// A WARN anywhere moves the verdict; the stale order is one.
#[test]
fn a_stale_order_makes_the_verdict_a_warn() {
    let mut snap = healthy();
    snap.orders = vec![aged("c-1", "ACCEPTED", 2 * DAY_MS)];
    let checks = judged(snap);
    assert_eq!(verdict(&checks), Verdict::Warn);
    assert_eq!(summary_line(&checks), "HEALTH: WARN 1");
}

// ---- uptime ----

#[test]
fn a_node_up_under_two_minutes_is_a_warn_and_one_up_longer_is_a_pass() {
    let up = |ms: Option<u64>| {
        let mut snap = healthy();
        snap.uptime_ms = ms;
        only(&judged(snap), "uptime").clone()
    };
    let fresh = up(Some(45_000));
    assert_eq!(fresh.status, Status::Warn);
    assert_eq!(fresh.detail, "up 45s: restarted recently, so the rest of this table is mid-start");
    assert_eq!(up(Some(RESTARTED_RECENTLY_MS - 1)).status, Status::Warn);
    assert_eq!(up(Some(RESTARTED_RECENTLY_MS)).status, Status::Pass);
    assert_eq!(up(Some(3 * DAY_MS + 5 * HOUR_MS)).detail, "up 3d 5h");

    // A node that predates the field says nothing: not zero seconds, not a restart.
    let silent = up(None);
    assert_eq!(silent.status, Status::Unknown);
    assert!(silent.detail.starts_with("unknown (node too old)"), "{}", silent.detail);
    assert!(silent.detail.contains("bin/vikectl status"), "{}", silent.detail);
    assert!(silent.detail.contains("systemctl show vike-tradehub"), "{}", silent.detail);
}

#[test]
fn a_span_names_its_two_coarsest_units() {
    assert_eq!(span(0), "0s");
    assert_eq!(span(59_999), "59s");
    assert_eq!(span(61_000), "1m 1s");
    assert_eq!(span(HOUR_MS + 60_000), "1h 1m");
    assert_eq!(span(DAY_MS + 3 * HOUR_MS + 59_000), "1d 3h");
}

/// Uptime and the sentinel are the publisher's own readings, true before the core has folded.
#[test]
fn a_pre_fold_frame_still_reports_the_uptime_and_the_sentinel() {
    let mut snap = healthy();
    snap.sequence = 0;
    snap.uptime_ms = Some(5_000);
    snap.halt_sentinel = Some(true);
    let r = Reads { snap: Ok(snap), features: None, directory: None, mounts: None, hubs: None };
    let checks = judge(NODE, &r);
    assert_eq!(only(&checks, "uptime").status, Status::Warn);
    assert_eq!(only(&checks, "halt-sentinel").status, Status::Fail);
    assert!(rows(&checks, "engine").is_empty(), "nothing else is judged");
    assert_eq!(verdict(&checks), Verdict::Fail);
}

// ---- the HALT sentinel ----

#[test]
fn an_engaged_sentinel_is_a_fail_and_a_clear_one_a_pass() {
    let sentinel = |flag: Option<bool>| {
        let mut snap = healthy();
        snap.halt_sentinel = flag;
        let checks = judged(snap);
        (only(&checks, "halt-sentinel").clone(), verdict(&checks))
    };

    let (engaged, verdict_engaged) = sentinel(Some(true));
    assert_eq!(engaged.status, Status::Fail);
    assert!(engaged.detail.contains("HALT sentinel file EXISTS"), "{}", engaged.detail);
    assert!(engaged.items.iter().any(|i| i.contains("remove the file")), "{:?}", engaged.items);
    assert_eq!(verdict_engaged, Verdict::Fail);

    let (clear, verdict_clear) = sentinel(Some(false));
    assert_eq!((clear.status, clear.detail.as_str()), (Status::Pass, "no HALT sentinel file"));
    assert_eq!(verdict_clear, Verdict::Ok);

    // A node that predates the field is NOT "no sentinel": it is unknown, and it names the way to ask.
    let (silent, verdict_silent) = sentinel(None);
    assert_eq!(silent.status, Status::Unknown);
    assert!(silent.detail.starts_with("unknown (node too old)"), "{}", silent.detail);
    assert!(silent.detail.contains("HALT sentinel path resolved"), "{}", silent.detail);
    assert_eq!(verdict_silent, Verdict::Ok, "an unknown row never moves the verdict");
}

// ---- the core's health counters ----

/// **A venue event dropped for a NaN or an infinity is a FAIL; every other counter is information.** The non-finite
/// counter has no innocent reading (no venue sends one); a restore, a conflation or an unknown order does, so they
/// are items of a PASS row and move no verdict. A node that predates the block is unknown, never "nothing dropped".
#[test]
fn a_non_finite_venue_number_fails_and_every_other_counter_is_information() {
    let counters = |block: Option<CoreCountersWire>| {
        let mut snap = healthy();
        snap.counters = block;
        let checks = judged(snap);
        (only(&checks, "counters").clone(), verdict(&checks))
    };

    let (quiet, verdict_quiet) = counters(Some(CoreCountersWire::default()));
    assert_eq!(quiet.status, Status::Pass);
    assert!(quiet.items.is_empty(), "nothing moved, nothing listed: {:?}", quiet.items);
    assert_eq!(verdict_quiet, Verdict::Ok);

    let informed = CoreCountersWire {
        restored_orders_adopted: 2,
        restored_orders_gone: 1,
        events_dropped_order_unknown: 4,
        market_updates_dropped_conflated: 9,
        long_asset_words_held: 2,
        ..Default::default()
    };
    let (info, verdict_info) = counters(Some(informed));
    assert_eq!(info.status, Status::Pass, "{}", info.detail);
    assert_eq!(
        info.items,
        [
            "market_updates_dropped_conflated 9",
            "events_dropped_order_unknown 4",
            "restored_orders_adopted 2",
            "restored_orders_gone 1",
            "long_asset_words_held 2",
        ],
        "each counter that moved, by its published name"
    );
    assert_eq!(verdict_info, Verdict::Ok, "information never moves the verdict");

    let poisoned = CoreCountersWire { events_dropped_number_not_finite: 3, ..informed };
    let (fail, verdict_fail) = counters(Some(poisoned));
    assert_eq!(fail.status, Status::Fail);
    assert!(fail.detail.starts_with("3 venue event(s) carried a NaN"), "{}", fail.detail);
    assert!(
        fail.items.contains(&"events_dropped_number_not_finite 3".to_string()),
        "{:?}",
        fail.items
    );
    assert_eq!(verdict_fail, Verdict::Fail);

    let (silent, verdict_silent) = counters(None);
    assert_eq!(silent.status, Status::Unknown);
    assert!(silent.detail.starts_with("unknown (node too old)"), "{}", silent.detail);
    assert!(silent.detail.contains("NON-FINITE"), "{}", silent.detail);
    assert_eq!(verdict_silent, Verdict::Ok);
}

// ---- the tradehub's own log lines ----

/// **An ERROR line within the last hour of the frame is a WARN (the count is rising); nothing here is ever a FAIL.** An
/// older ERROR line and every WARN line are items of a PASS row, the loudest target first. A node that predates the field
/// is unknown, never "nothing logged".
#[test]
fn a_recent_error_line_warns_and_no_log_line_ever_fails() {
    use vike_tradehub_client::wire::LogLinesWire;
    const NOW: i64 = 1_800_000_000_000;
    let row = |target: &str, errors: u64, warnings: u64, latest_error_ms: i64| LogLinesWire {
        target: target.into(),
        errors,
        warnings,
        latest_error_ms,
    };
    let judge_lines = |lines: Option<Vec<LogLinesWire>>| {
        let mut snap = healthy();
        snap.published_ms = NOW;
        snap.log_lines = lines;
        let checks = judged(snap);
        (only(&checks, "log-lines").clone(), verdict(&checks))
    };

    let (quiet, verdict_quiet) = judge_lines(Some(Vec::new()));
    assert_eq!(quiet.status, Status::Pass);
    assert_eq!(quiet.detail, "no ERROR line since the node started (0 WARN)");
    assert!(quiet.items.is_empty(), "{:?}", quiet.items);
    assert_eq!(verdict_quiet, Verdict::Ok);

    let warned = vec![row("vike_core::reconcile", 0, 2, 0), row("vike_tradehub::alerts", 0, 5, 0)];
    let (warn_only, verdict_warn_only) = judge_lines(Some(warned));
    assert_eq!(warn_only.status, Status::Pass, "{}", warn_only.detail);
    assert_eq!(warn_only.detail, "no ERROR line since the node started (7 WARN)");
    assert_eq!(
        warn_only.items,
        ["vike_tradehub::alerts: 0 ERROR, 5 WARN", "vike_core::reconcile: 0 ERROR, 2 WARN"],
        "the loudest target first"
    );
    assert_eq!(verdict_warn_only, Verdict::Ok);

    let ten_minutes_ago = NOW - 10 * 60 * 1000;
    let rising =
        vec![row("panic", 1, 0, ten_minutes_ago), row("vike_tradehub::publish", 3, 1, NOW - 1)];
    let (warn, verdict_warn) = judge_lines(Some(rising));
    assert_eq!(warn.status, Status::Warn);
    assert!(
        warn.detail.starts_with("4 ERROR line(s) since the node started (1 WARN)"),
        "{}",
        warn.detail
    );
    assert!(warn.detail.ends_with("the count is rising"), "{}", warn.detail);
    assert_eq!(
        warn.items[..2],
        ["vike_tradehub::publish: 3 ERROR, 1 WARN", "panic: 1 ERROR, 0 WARN"]
    );
    assert!(warn.items[2].starts_with("read them: bin/vikectl logs"), "{:?}", warn.items);
    assert_eq!(verdict_warn, Verdict::Warn, "a WARN, never a FAIL");

    let two_hours_ago = NOW - 2 * 60 * 60 * 1000;
    let (old, verdict_old) =
        judge_lines(Some(vec![row("vike_core::reconcile", 2, 0, two_hours_ago)]));
    assert_eq!(old.status, Status::Pass, "{}", old.detail);
    assert!(
        old.detail.contains("none in the last hour (the newest 2h 0m before this frame)"),
        "{}",
        old.detail
    );
    assert_eq!(old.items, ["vike_core::reconcile: 2 ERROR, 0 WARN"]);
    assert_eq!(verdict_old, Verdict::Ok);

    let (silent, verdict_silent) = judge_lines(None);
    assert_eq!(silent.status, Status::Unknown);
    assert!(silent.detail.starts_with("unknown (node too old)"), "{}", silent.detail);
    assert_eq!(verdict_silent, Verdict::Ok);
}

// ---- the alerts that never reached their webhook target ----

/// **Any alert that failed every ask is a WARN until the node restarts, never a FAIL**; none is a PASS, and a node that
/// predates the field is unknown, never "none failed".
#[test]
fn a_failed_alert_delivery_warns_and_never_fails() {
    let judge_count = |failed: Option<u64>| {
        let mut snap = healthy();
        snap.alert_deliveries_failed = failed;
        let checks = judged(snap);
        (only(&checks, "alerts-unsent").clone(), verdict(&checks))
    };

    let (quiet, verdict_quiet) = judge_count(Some(0));
    assert_eq!((quiet.status, verdict_quiet), (Status::Pass, Verdict::Ok));
    assert!(quiet.items.is_empty(), "{:?}", quiet.items);

    let (lost, verdict_lost) = judge_count(Some(2));
    assert_eq!((lost.status, verdict_lost), (Status::Warn, Verdict::Warn), "a WARN, never a FAIL");
    assert_eq!(
        lost.detail,
        "2 alert(s) failed every ask to their webhook target since the node started: never sent, so read them in \
         the node's log"
    );
    assert_eq!(
        lost.items,
        [
            "read them: bin/vikectl logs | grep 'alert NOT delivered' (system units: journalctl -u vike-tradehub)"
        ]
    );

    let (silent, verdict_silent) = judge_count(None);
    assert_eq!((silent.status, verdict_silent), (Status::Unknown, Verdict::Ok));
    assert!(silent.detail.starts_with("unknown (node too old)"), "{}", silent.detail);
}

// ---- the tradehub journal's size and growth ----

/// **A journal the node judges over its alert rows is a WARN while it is over, never a FAIL**; under them a PASS with the
/// numbers, and a node that does not say is unknown, never "an empty journal".
#[test]
fn the_journal_size_row_warns_while_over_and_never_fails() {
    let judge_journal = |journal: Option<JournalWire>| {
        let mut snap = healthy();
        snap.journal = journal;
        let checks = judged(snap);
        (only(&checks, "journal-size").clone(), verdict(&checks))
    };

    let (under, verdict_under) = judge_journal(Some(JOURNAL_UNDER));
    assert_eq!((under.status, verdict_under), (Status::Pass, Verdict::Ok));
    assert_eq!(
        under.detail,
        "128.0 MiB in 2 segment(s), growing 64.0 MiB an hour: under its alert rows"
    );

    let flood = JournalWire {
        total_bytes: 2_200 * MIB,
        segments: 35,
        bytes_per_hour: Some(400 * MIB),
        over: true,
    };
    let (over, verdict_over) = judge_journal(Some(flood));
    assert_eq!((over.status, verdict_over), (Status::Warn, Verdict::Warn), "a WARN, never a FAIL");
    assert_eq!(
        over.detail,
        "OVER its alert rows (`config.journal_size_alert_mib`, `config.journal_growth_alert_mib_per_hour`): 2200.0 MiB \
         in 35 segment(s), growing 400.0 MiB an hour; every record past the last snapshot is replayed at the next start"
    );
    assert_eq!(
        over.items,
        [
            "read the watch's lines: bin/vikectl logs | grep 'the journal is' (system units: journalctl -u vike-tradehub)"
        ]
    );

    let young = JournalWire { bytes_per_hour: None, ..flood };
    let (no_rate, _) = judge_journal(Some(young));
    assert!(no_rate.detail.contains("growing at a rate not measured yet;"), "{}", no_rate.detail);

    let (silent, verdict_silent) = judge_journal(None);
    assert_eq!((silent.status, verdict_silent), (Status::Unknown, Verdict::Ok));
    assert!(silent.detail.starts_with("unknown (node too old)"), "{}", silent.detail);
}

// ---- a node that predates all of it ----

/// The same node without the seven newer fields: every row they feed is `unknown (node too old)`,
/// none is a guess, and the verdict is what it was.
#[test]
fn an_older_node_reads_unknown_node_too_old_on_each_row_it_cannot_feed() {
    let mut snap = older();
    snap.orders = vec![order("c-1", "ACCEPTED")];
    let checks = judged(snap);
    for name in [
        "uptime",
        "halt-sentinel",
        "counters",
        "log-lines",
        "alerts-unsent",
        "journal-size",
        "order-age",
    ] {
        let c = only(&checks, name);
        assert_eq!(c.status, Status::Unknown, "{name}");
        assert!(c.detail.starts_with("unknown (node too old)"), "{name}: {}", c.detail);
        assert!(c.detail.contains("Ask: "), "{name}: {}", c.detail);
    }
    // The rows no node can feed keep their own wording.
    assert!(only(&checks, "price-feeds").detail.starts_with("unknown (not on the wire)"));
    assert_eq!(verdict(&checks), Verdict::Ok);
    let table = human(NODE, &checks);
    assert!(table.contains("unknown (node too old)"), "{table}");
    assert!(table.contains("or the node is too old to publish them"), "{table}");
}

#[test]
fn no_resting_order_is_a_pass_with_no_age_row() {
    let mut snap = healthy();
    snap.orders = vec![order("c-1", "FILLED")];
    let checks = judged(snap);
    assert_eq!(only(&checks, "orders").detail, "no order is resting");
    assert!(rows(&checks, "order-age").is_empty());
}

#[test]
fn non_flat_positions_are_listed_and_flat_ones_are_not() {
    let mut snap = healthy();
    snap.venues[1].positions = vec![position("ETHUSDT", 8.34), position("BTCUSDT", 0.0)];
    let checks = judged(snap);
    let p = only(&checks, "positions");
    assert_eq!(p.status, Status::Pass);
    assert_eq!(p.detail, "1 non-flat");
    assert_eq!(p.items.len(), 1);
    assert!(p.items[0].starts_with("bybit#DEMO ETHUSDT BOTH 8.34 @ 2414"), "{:?}", p.items);
    assert!(p.items[0].contains("leverage 2.0x"), "{:?}", p.items);
    let flat = judged(healthy());
    assert_eq!(only(&flat, "positions").detail, "flat: no non-flat position");
}

#[test]
fn a_position_with_no_price_source_is_a_fail() {
    let mut snap = healthy();
    snap.venues[0].missing_prices = 1;
    let checks = judged(snap);
    let fail =
        rows(&checks, "prices").into_iter().find(|c| c.status == Status::Fail).expect("a FAIL");
    assert_eq!(fail.scope, "binance");
    assert!(fail.detail.contains("no priceable source"));
    assert_eq!(rows(&checks, "price-feeds").len(), 1, "the feed question stays unknown");
}

#[test]
fn a_changed_key_is_a_warn_naming_the_account() {
    let mut snap = healthy();
    snap.key_changed = vec!["bybit#DEMO".into()];
    let checks = judged(snap);
    let k = only(&checks, "keys");
    assert_eq!((k.status, k.scope.as_str()), (Status::Warn, "bybit#DEMO"));
    assert_eq!(k.detail, KEY_CHANGED_WARNING);
}

/// **A held balance is a WARN row naming the account and the reason**, one per account; a node that holds nothing
/// back (or predates the field) gets NO row, because a PASS would claim a fact it cannot know.
#[test]
fn a_held_balance_is_a_warn_naming_the_account_and_the_reason_and_none_is_silent() {
    let checks = judged(healthy());
    assert!(rows(&checks, "balance").is_empty(), "nothing held: no row at all");

    let mut snap = healthy();
    snap.balance_withheld = vec![
        BalanceWithheldWire { route_key: "bybit#DEMO".into(), says: held_for("assumed USD") },
        BalanceWithheldWire {
            route_key: "binance".into(),
            says: held_for("stated EUR not anchored"),
        },
    ];
    let checks = judged(snap);
    let held = rows(&checks, "balance");
    assert_eq!(held.len(), 2, "one row per account");
    assert_eq!((held[0].status, held[0].scope.as_str()), (Status::Warn, "bybit#DEMO"));
    assert!(held[0].detail.starts_with("balance held: assumed USD"), "{}", held[0].detail);
    assert!(
        held[1].detail.starts_with("balance held: stated EUR not anchored"),
        "{}",
        held[1].detail
    );
    assert!(held[1].detail.contains("seed + PnL"), "{}", held[1].detail);
}

/// **A stale conversion rate that values an open position is a WARN row naming the account and the rate**
/// (decision 0183: it was invisible, the node valuing the position at the last rate with no word). A stale
/// rate nobody holds anything in, a fresh one that is held, an older node's table (no `held` key) and a
/// stopped account's retained block all get NO row: a PASS would claim what the frame cannot know.
#[test]
fn a_stale_rate_under_a_held_position_is_a_warn_and_nothing_else_is() {
    use vike_tradehub_client::wire::QuoteRateViewWire;
    let rate = |currency_value: &str, stale: bool, held: bool| QuoteRateViewWire {
        currency: vike_model::Asset::from_word(currency_value).expect("an asset"),
        rate: 0.862_069,
        as_of_ms: 1,
        stale,
        held,
    };
    let with_rates = |rates: Vec<QuoteRateViewWire>| {
        let mut snap = healthy();
        snap.venues[1].quote_rates = rates;
        snap.venues[1].quote_rates_in = vike_model::Asset::from_word("EUR");
        snap
    };
    for quiet in [
        vec![],
        vec![rate("USD", false, false)],
        vec![rate("USD", false, true)],
        vec![rate("JPY", true, false)],
    ] {
        let checks = judged(with_rates(quiet.clone()));
        assert!(rows(&checks, "rate").is_empty(), "{quiet:?}: {checks:#?}");
    }

    let checks = judged(with_rates(vec![rate("JPY", true, false), rate("USD", true, true)]));
    let warn = only(&checks, "rate");
    assert_eq!((warn.status, warn.scope.as_str()), (Status::Warn, "bybit#DEMO"));
    assert!(warn.detail.contains("quote-rate-stale"), "{}", warn.detail);
    assert_eq!(
        warn.items,
        ["1 USD = 0.862069 EUR STALE (an open position is valued at it)"],
        "only the held rate is named"
    );
    assert_eq!(verdict(&checks), Verdict::Warn);

    // a stopped account's retained block is history: nothing manages it and nothing is valued by a live rate
    let mut snap = with_rates(vec![rate("USD", true, true)]);
    snap.not_running = vec![not_running("bybit", Some("DEMO"), Some("demo"), "no credentials")];
    assert!(rows(&judged(snap), "rate").is_empty());
}

#[test]
fn a_hyperliquid_account_adds_the_leverage_and_approval_rows() {
    let mut snap = healthy();
    snap.venues.push(block("hyperliquid", Some("LIVE"), "live", TradingState::Active));
    let checks = judged(snap);
    assert!(only(&checks, "leverage").detail.contains("vike-trader account ls"));
    assert!(only(&checks, "hl-approval").detail.contains("TRADE-AGENT:"));
    assert!(
        [only(&checks, "leverage"), only(&checks, "hl-approval")]
            .iter()
            .all(|c| c.status == Status::Unknown)
    );
}

// ---- the typed wire's pairs (the observe typed-wire spec's §5), judged where `vike_client::health` compares ----

/// **W-1, the order status: a status this build does not read RESTS** (the spec's §4.4: hiding a resting order is the
/// dangerous side), and the row shows it by its word, as the node wrote it.
#[test]
fn an_order_status_this_build_does_not_read_rests_and_is_shown_by_its_word() {
    let mut snap = healthy();
    snap.orders = vec![order("c-1", "FILLED"), order("c-2", "SOMETHING_NEW")];
    let orders = only(&judged(snap), "orders").clone();
    assert!(orders.detail.starts_with("1 resting (SOMETHING_NEW x1)"), "{}", orders.detail);
}

/// **W-1, the tier: only a `paper` account holds no trade lease**; a tier word this build does not read is NOT paper
/// (it reads as `live` where safety is at stake), so its engine is judged on the gateway-link hop.
#[test]
fn a_tier_this_build_does_not_read_holds_a_lease_as_live() {
    for (tier, leased) in [("paper", false), ("quantum", true)] {
        let mut snap = healthy();
        snap.venues = vec![block("polymarket", None, tier, TradingState::Active)];
        let checks = judged(snap);
        assert_eq!(!rows(&checks, "gateway-link").is_empty(), leased, "{tier}: {checks:#?}");
    }
}

/// **V-2, the venue literal: the Hyperliquid-only rows ask the account's venue typed**, so a roster `hyperliquid` account
/// gets them and a venue this build does not know (kept by its word, `AccountNamed::Unknown`) does not.
#[test]
fn the_hyperliquid_rows_follow_the_typed_venue() {
    for (venue, said) in [("hyperliquid", true), ("hyperliquidx", false)] {
        let mut snap = healthy();
        snap.venues.push(block(venue, None, "demo", TradingState::Active));
        let checks = judged(snap);
        assert_eq!(!rows(&checks, "hl-approval").is_empty(), said, "{venue}");
    }
}

/// **K-1, the route-key pair: a link row meets its account by key, typed.** An older node's block names no route key
/// and is keyed by its venue and label; the venue path down under that account's key still degrades its engine row.
#[test]
fn the_route_key_pair_meets_an_older_nodes_block_typed() {
    let mut snap = healthy();
    for b in &mut snap.venues {
        b.route_key = None;
    }
    snap.venue_link_down = vec![VenueLinkDownWire {
        route_key: "bybit#DEMO".into(),
        failed_restarts: 1,
        retry_in_ms: 0,
        no_adapter: false,
        why_says: said("the sidecar exited"),
        effect_says: None,
    }];
    let checks = judged(snap);
    let row = engine_row(&checks, "bybit#DEMO");
    assert_eq!(row.status, Status::Warn, "{row:?}");
    assert!(row.detail.contains("the venue path is DOWN: the sidecar exited"), "{}", row.detail);
}
