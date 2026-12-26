//! An order's lifetime and release: `--time-in-force`, `--post-only`, `--display`, `--at`, market-to-limit.

use super::*;

/// **The lifetime flags.** `--post-only` and `--time-in-force` become the wire word (`post-only`, `ioc`, ...), the
/// default `gtc` (spelled or not) stays the ABSENT field so the frame is the one from before, and a `gtd` order
/// carries its expiry (a UTC instant or epoch milliseconds) beside the word.
#[test]
fn the_lifetime_flags_become_the_wire_word() {
    let po = request_of(&["okx", "BTC-USDT-SWAP", "buy", "1", "@100", "--post-only"]);
    assert_eq!((po.time_in_force.as_deref(), po.gtd_expiry), (Some("post-only"), None));
    for word in ["day", "ioc", "fok", "IOC"] {
        let o = request_of(&["binance", "BTCUSDT", "buy", "1", "@100", "--time-in-force", word]);
        assert_eq!(o.time_in_force.as_deref(), Some(word.to_ascii_lowercase().as_str()), "{word}");
    }
    for argv in [
        vec!["binance", "BTCUSDT", "buy", "1", "@100"],
        vec!["binance", "BTCUSDT", "buy", "1", "@100", "--time-in-force", "gtc"],
    ] {
        let o = request_of(&argv);
        assert_eq!((o.time_in_force, o.gtd_expiry), (None, None), "{argv:?}: the old frame");
    }
    let by_instant = request_of(&[
        "binance",
        "BTCUSDT.P",
        "buy",
        "1",
        "@100",
        "--time-in-force=gtd",
        "--expires",
        "2099-11-01T12:00:00Z",
    ]);
    assert_eq!(by_instant.time_in_force.as_deref(), Some("gtd"));
    assert_eq!(by_instant.gtd_expiry, vike_model::parse_utc_timestamp_ms("2099-11-01T12:00:00Z"));
    let by_ms = request_of(&[
        "binance",
        "BTCUSDT.P",
        "buy",
        "1",
        "@100",
        "--time-in-force",
        "gtd",
        "--expires",
        "4102444800000",
    ]);
    assert_eq!(by_ms.gtd_expiry, Some(4_102_444_800_000));
}

/// **`--tif` is the retired spelling of `--time-in-force`**: refused by name, before any other rule
/// of the verb, never read as the lifetime it used to set.
#[test]
fn the_retired_tif_flag_is_refused_naming_time_in_force() {
    let want = crate::cmd::trade::plane::renamed("--tif", "--time-in-force");
    assert!(want.starts_with("error [cli.trade.renamed]: "), "{want}");
    assert!(want.contains("`--time-in-force`"), "{want}");
    let base = ["binance", "BTCUSDT", "buy", "1", "@100"];
    let cases: [&[&str]; 3] =
        [&["--tif", "ioc"], &["--tif=ioc"], &["--tif", "ioc", "--reduce-only"]];
    for retired in cases {
        let argv: Vec<&str> = base.iter().chain(retired.iter()).copied().collect();
        let e = parse_submit_args(&argv).expect_err("--tif is renamed");
        assert_eq!(e.exit, Exit::Usage, "{argv:?}");
        assert_eq!(e.message, want, "{argv:?}");
    }
    // the qty is no number: the old spelling still wins, before any other rule runs
    let e = parse_submit_args(&["binance", "BTCUSDT", "buy", "x", "--tif", "ioc"]).expect_err("x");
    assert_eq!(e.message, want);
}

/// **The REPL's `submit` refuses `--tif` the same way** (spaced or `=`, on `buy`/`sell` too).
#[test]
fn the_repl_submit_refuses_the_retired_tif_flag() {
    let want = crate::cmd::trade::plane::renamed("--tif", "--time-in-force");
    assert!(want.starts_with("error [cli.trade.renamed]: "), "{want}");
    assert!(want.contains("`--time-in-force`"), "{want}");
    for line in [
        "submit binance BTCUSDT buy 1 @100 --tif ioc",
        "submit binance BTCUSDT buy 1 @100 --tif=ioc",
        "buy binance BTCUSDT 1 @100 --tif ioc",
        "submit binance BTCUSDT buy x --tif ioc",
    ] {
        assert_eq!(
            crate::cmd::trade::parse_repl_line(line).expect_err(line),
            crate::cmd::trade::repl::grammar::LineError::Refused(want.clone()),
            "{line}"
        );
    }
}

/// Every misuse is a usage error naming the rule, and sends NOTHING: the pair that cannot combine, an
/// expiry that belongs to `gtd` alone (or is missing from it, or past, or seconds), a word that is no
/// lifetime, and a lifetime on an order that is not a limit order.
#[test]
fn a_lifetime_misuse_is_a_usage_error() {
    let base = ["binance", "BTCUSDT", "buy", "1", "@100"];
    let cases: [(&[&str], &str); 10] = [
        (&["--post-only", "--time-in-force", "ioc"], "does not combine with --time-in-force"),
        (&["--time-in-force", "post-only"], "write --post-only"),
        (&["--time-in-force", "gtd"], "time in force `gtd` needs an expiry"),
        (
            &["--time-in-force", "day", "--expires", "2099-01-01T00:00:00Z"],
            "an expiry belongs to time in force `gtd`, not `day`",
        ),
        (&["--time-in-force", "gtd", "--expires", "2001-01-01T00:00:00Z"], "not in the future"),
        (&["--time-in-force", "gtd", "--expires", "1793412600"], "looks like epoch SECONDS"),
        (&["--time-in-force", "gtd", "--expires", "tomorrow"], "not a UTC instant"),
        (&["--time-in-force", "forever"], "expected day, gtc, ioc, fok, gtd, at-open or at-close"),
        (&["--time-in-force", "ioc", "--time-in-force", "fok"], "cannot be used multiple times"),
        (
            &["--post-only", "--expires", "2099-01-01T00:00:00Z"],
            "error [order.terms.expiry_off_gtd]: an expiry belongs to time in force `gtd`",
        ),
    ];
    for (extra, want) in cases {
        let argv: Vec<&str> = base.iter().chain(extra.iter()).copied().collect();
        let e = parse_submit_args(&argv).expect_err(&format!("{extra:?}"));
        assert_eq!(e.exit, Exit::Usage, "{extra:?}");
        assert!(e.message.contains(want), "{extra:?}: wanted /{want}/ in: {}", e.message);
    }
    // a lifetime needs a price: a market order has nothing to expire or protect, and a stop's lifetime
    // is its trigger's business
    for extra in [
        vec!["@market", "--post-only"],
        vec!["@market", "--time-in-force=ioc"],
        vec!["--type", "stop", "--trigger", "90", "--time-in-force", "ioc"],
    ] {
        let argv: Vec<&str> =
            ["binance", "BTCUSDT", "sell", "1"].into_iter().chain(extra.iter().copied()).collect();
        let e = parse_submit_args(&argv).expect_err("a lifetime off the limit path");
        assert!(e.message.contains("belongs to a limit order"), "{argv:?}: {}", e.message);
        assert!(e.message.contains("@<price>"), "it says where the price goes: {}", e.message);
    }
}

/// The preview line the operator answers `y/N` to names the lifetime, and the order that names none reads as
/// it always did.
#[test]
fn the_preview_names_the_lifetime() {
    let line =
        |argv: &[&str]| crate::cmd::trade::describe_command(&CommandWire::Submit(request_of(argv)));
    let plain = line(&["binance", "BTCUSDT", "buy", "1", "@100", "--order-client-id", "c1"]);
    assert!(!plain.contains('['), "{plain}");
    assert!(
        line(&["binance", "BTCUSDT", "buy", "1", "@100", "--post-only"]).contains(" [post-only] ")
    );
    let ioc = line(&["binance", "BTCUSDT", "buy", "1", "@100", "--time-in-force", "ioc"]);
    assert!(ioc.contains(" [ioc] "), "{ioc}");
    let gtd = line(&[
        "binance",
        "BTCUSDT.P",
        "buy",
        "1",
        "@100",
        "--time-in-force",
        "gtd",
        "--expires",
        "2099-11-01T12:00:00Z",
    ]);
    assert!(gtd.contains(" [gtd until 2099-11-01T12:00:00Z] "), "{gtd}");
}

/// `--time-in-force at-open|at-close` is an auction on a market OR a limit order; on a stop it is refused, with
/// no hint to add a price (a market order takes it too).
#[test]
fn an_auction_lifetime_rides_a_market_or_a_limit_order() {
    for price in ["@market", "@100"] {
        for word in ["at-open", "at-close"] {
            let argv = ["binance", "BTCUSDT", "buy", "1", "--time-in-force", word, price];
            assert_eq!(request_of(&argv).time_in_force.as_deref(), Some(word), "{argv:?}");
        }
    }
    let e = parse_submit_args(&[
        "binance",
        "BTCUSDT",
        "sell",
        "1",
        "--type",
        "stop",
        "--trigger",
        "90",
        "--time-in-force",
        "at-open",
    ])
    .expect_err("a stop has no auction");
    assert!(e.message.contains("belongs to a market or a limit order"), "{}", e.message);
    assert_eq!(
        e.message,
        "submit: error [order.terms.at_open_off_kind]: time in force `at-open` belongs to a market or \
         a limit order (or a market_to_limit order); this is a stop order",
        "the model's sentence whole, with no price hint for an auction"
    );
}

/// `--display` rides a limit order onto the wire, and the display rule refuses it off a limit order and at
/// the order's qty or above, as usage errors. A display of 0 is a HIDDEN order since the attributes wave: it
/// rides the wire too, and the venue's `hidden` word judges it at the core edge.
#[test]
fn a_display_rides_a_limit_order_and_its_misuse_is_a_usage_error() {
    let shown = request_of(&["binance", "BTCUSDT", "buy", "5", "@100", "--display", "1"]);
    assert_eq!(shown.display_quantity, Some(1.0));
    assert_eq!(request_of(&["binance", "BTCUSDT", "buy", "5", "@100"]).display_quantity, None);
    let hidden = request_of(&["binance", "BTCUSDT", "buy", "5", "@100", "--display", "0"]);
    assert_eq!(hidden.display_quantity, Some(0.0));
    for (argv, want) in [
        (
            vec!["binance", "BTCUSDT", "buy", "5", "@market", "--display", "1"],
            "belongs to a limit order",
        ),
        (vec!["binance", "BTCUSDT", "buy", "5", "@100", "--display", "5"], "hides nothing"),
        (
            vec!["binance", "BTCUSDT", "buy", "5", "@100", "--display", "x"],
            "not a display quantity",
        ),
    ] {
        let e = parse_submit_args(&argv).expect_err(&format!("{argv:?}"));
        assert_eq!(e.exit, Exit::Usage, "{argv:?}");
        assert!(e.message.contains(want), "{argv:?}: wanted /{want}/ in: {}", e.message);
    }
}

/// `--at` holds the order until a moment in the future, read as `--expires` reads an instant; a past one, epoch
/// seconds, and one at or after a `gtd` expiry are usage errors. The preview line says when it goes.
#[test]
fn a_release_rides_the_wire_and_its_misuse_is_a_usage_error() {
    let held =
        request_of(&["binance", "BTCUSDT", "buy", "1", "@market", "--at", "2099-11-01T12:00:00Z"]);
    assert_eq!(
        held.release,
        Some(OrderReleaseWire { at: 4_097_217_600_000, price: None, symbol: None, venue: None })
    );
    let line = crate::cmd::trade::describe_command(&CommandWire::Submit(held));
    assert!(line.contains(" [held until 2099-11-01T12:00:00Z] "), "{line}");
    assert_eq!(request_of(&["binance", "BTCUSDT", "buy", "1", "@market"]).release, None);
    let conditional = request_of(&[
        "binance",
        "BTCUSDT",
        "buy",
        "1",
        "@market",
        "--at",
        "2099-11-01T12:00:00Z",
        "--when-price",
        "above:100",
    ]);
    assert_eq!(
        conditional.release,
        Some(OrderReleaseWire {
            at: 4_097_217_600_000,
            price: Some(vike_tradehub_client::wire::OrderReleasePriceWire::Above(100.0)),
            symbol: None,
            venue: None,
        })
    );
    // another symbol's price, named in the word
    let on_eth = request_of(&[
        "binance",
        "BTCUSDT",
        "buy",
        "1",
        "@market",
        "--at",
        "2099-11-01T12:00:00Z",
        "--when-price",
        "below:ETHUSDT:3000",
    ]);
    assert_eq!(on_eth.release.and_then(|r| r.symbol).as_deref(), Some("ETHUSDT"));
    for (extra, want) in [
        (
            vec!["--at", "2001-01-01T00:00:00Z"],
            "error [order.terms.release_past]: --at: the release",
        ),
        (vec!["--at", "1793412600"], "--at 1793412600 looks like epoch SECONDS"),
        (vec!["--at", "soon"], "not a UTC instant"),
        (vec!["--when-price", "above:100"], "--when-price needs --at"),
        (vec!["--at", "2099-11-01T12:00:00Z", "--when-price", "over:1"], "--when-price: "),
        (
            vec![
                "--time-in-force",
                "gtd",
                "--expires",
                "2099-01-01T00:00:00Z",
                "--at",
                "2099-11-01T12:00:00Z",
            ],
            "would expire before it is released",
        ),
    ] {
        let argv: Vec<&str> = ["binance", "BTCUSDT", "buy", "1", "@100"]
            .into_iter()
            .chain(extra.iter().copied())
            .collect();
        let e = parse_submit_args(&argv).expect_err(&format!("{argv:?}"));
        assert_eq!(e.exit, Exit::Usage, "{argv:?}");
        assert!(e.message.contains(want), "{argv:?}: wanted /{want}/ in: {}", e.message);
    }
}

/// `--type market-to-limit` is a market order whose remainder rests as a limit at its first fill's price: it goes
/// out as `market_to_limit` with no price and no trigger, and refuses both, as usage errors. The wire word reaches
/// the preview line.
#[test]
fn a_market_to_limit_takes_no_price_and_no_trigger() {
    for spelling in ["market-to-limit", "market_to_limit", "Market-To-Limit"] {
        let o = request_of(&["binance", "BTCUSDT", "buy", "1", "--type", spelling]);
        assert_eq!(
            (o.order_type.as_str(), o.price, o.trigger_price),
            ("market_to_limit", None, None),
            "{spelling}"
        );
    }
    let line = crate::cmd::trade::describe_command(&CommandWire::Submit(request_of(&[
        "binance",
        "BTCUSDT",
        "buy",
        "1",
        "--type",
        "market-to-limit",
    ])));
    assert!(line.contains(" qty=1 market_to_limit "), "{line}");
    for (extra, want) in [
        (vec!["@100"], "--type market-to-limit takes no @<price>"),
        (vec!["--trigger", "9"], "--type market-to-limit takes no --trigger"),
    ] {
        let argv: Vec<&str> = ["binance", "BTCUSDT", "buy", "1", "--type", "market-to-limit"]
            .into_iter()
            .chain(extra.iter().copied())
            .collect();
        let e = parse_submit_args(&argv).expect_err(&format!("{argv:?}"));
        assert_eq!(e.exit, Exit::Usage, "{argv:?}");
        assert!(e.message.contains(want), "{argv:?}: {}", e.message);
    }
}

/// `--type market-to-limit --time-in-force at-open` is the opening auction's market-to-limit (IB `AUC`): it rides
/// the wire with its lifetime word, and the closing auction is refused in the model's words.
#[test]
fn a_market_to_limit_takes_the_opening_auction_and_not_the_closing_one() {
    let argv =
        |tif| ["ibkr", "AAPL", "buy", "1", "--type", "market-to-limit", "--time-in-force", tif];
    let o = request_of(&argv("at-open"));
    assert_eq!(
        (o.order_type.as_str(), o.time_in_force.as_deref()),
        ("market_to_limit", Some("at-open"))
    );
    let e = parse_submit_args(&argv("at-close"))
        .expect_err("nothing of the session is left for its remainder");
    assert_eq!(e.exit, Exit::Usage);
    assert!(
        e.message.contains("time in force `at-close` belongs to a market or a limit order"),
        "{}",
        e.message
    );
}
