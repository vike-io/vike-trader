//! The attributes wave: attributes, a percent trail, a trailing take-profit, an adjustable stop, a price venue.

use super::*;

// ---- the attributes wave: attributes, a percent trail, a trailing take-profit, an adjustable stop, a price venue

/// `submit --help` names the attributes wave's flags and the feature word they owe an older node.
#[test]
fn the_submit_help_names_the_attributes_waves_flags_and_their_word() {
    let text = help_of(&["order", "submit"]);
    for needle in [
        "--all-or-none",
        "--sweep-to-fill",
        "--discretion",
        "--trail-percent",
        "trailing-take-profit",
        "--adjust-at",
        "--adjust-to",
        "--adjust-trail-percent",
        "--when-price-on",
        "HIDDEN",
        "order-attributes",
    ] {
        assert!(text.contains(needle), "{needle}:\n{text}");
    }
}

/// **A limit order's attributes** ride the wire as one `attributes` (absent when none is named, never an empty
/// one) and reach the preview line; each misuse is refused, before a node is asked, in
/// `vike_model::attributes_refusal`'s words.
#[test]
fn the_attributes_ride_a_limit_order_and_their_misuse_is_refused_in_the_models_words() {
    use vike_model::OrderAttributes;
    let base = ["ibkr", "AAPL", "buy", "5", "@190"];
    let with = |extra: &[&'static str]| {
        let mut argv = base.to_vec();
        argv.extend_from_slice(extra);
        argv
    };
    let o = request_of(&with(&["--all-or-none", "--sweep-to-fill", "--discretion", "0.5"]));
    assert_eq!(
        o.attributes,
        Some(OrderAttributes {
            all_or_none: true,
            sweep_to_fill: true,
            discretionary_amount: Some(0.5)
        })
    );
    assert_eq!(request_of(&base).attributes, None, "no flag, no field");
    let line = crate::cmd::trade::describe_command(&CommandWire::Submit(o));
    assert!(line.contains(" [all-or-none] [sweep-to-fill] [discretion=0.5] "), "{line}");
    for (class, argv, needle) in [
        (
            "on a market order",
            vec!["ibkr", "AAPL", "buy", "5", "@market", "--all-or-none"],
            "belongs to a limit order; this is a market order",
        ),
        (
            "all-or-none at once",
            with(&["--all-or-none", "--time-in-force", "ioc"]),
            "all-or-none at once is `fok`",
        ),
        (
            "a sweep that would rest",
            with(&["--sweep-to-fill", "--post-only"]),
            "takes liquidity at once",
        ),
        (
            "an auction",
            with(&["--all-or-none", "--time-in-force", "at-open"]),
            "takes no auction lifetime (`at-open`)",
        ),
        (
            "a zero discretion",
            with(&["--discretion", "0"]),
            "the discretionary amount 0 is not a finite number above zero",
        ),
        (
            "a discretion that is no number",
            with(&["--discretion", "x"]),
            "not an amount: --discretion",
        ),
    ] {
        let e = parse_submit_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(e.message.contains(needle), "{class}: {}", e.message);
    }
}

/// **A percent trail and a trailing take-profit**: `--trail-percent` rides the wire in place of `--trail` on the
/// three trailing kinds, and `--type trailing-take-profit` (any spelling) takes a trail or a percent and an
/// optional `--offset`; the preview names the percent. Each misuse is refused before a node is asked:
/// `--trigger` on a trailing take-profit by name, the rest in `vike_model::order_terms_refusal`'s words.
#[test]
fn a_percent_trail_and_a_trailing_take_profit_ride_the_wire() {
    let pct = request_of(&[
        "okx",
        "BTC-USDT-SWAP",
        "sell",
        "1",
        "--type",
        "trailing",
        "--trail-percent",
        "1.5",
    ]);
    assert_eq!(
        (pct.order_type.as_str(), pct.trail, pct.trail_percent, pct.trigger_price),
        ("trailing", None, Some(1.5), None)
    );
    let line = crate::cmd::trade::describe_command(&CommandWire::Submit(pct));
    assert!(line.contains(" trailing trail=1.5% "), "{line}");
    for word in ["trailing-take-profit", "TRAILING_TAKE_PROFIT"] {
        let ttp = request_of(&["ibkr", "AAPL", "sell", "1", "--type", word, "--trail", "2"]);
        assert_eq!(
            (ttp.order_type.as_str(), ttp.trail, ttp.limit_offset, ttp.trigger_price, ttp.price),
            ("trailing_take_profit", Some(2.0), None, None, None),
            "{word}"
        );
    }
    let lit = request_of(&[
        "ibkr",
        "AAPL",
        "sell",
        "1",
        "--type",
        "trailing-take-profit",
        "--trail-percent",
        "2",
        "--offset",
        "0.5",
    ]);
    assert_eq!((lit.trail_percent, lit.limit_offset), (Some(2.0), Some(0.5)));
    assert_eq!(request_of(&["binance", "BTCUSDT", "buy", "1", "@5"]).trail_percent, None);

    let base = ["ibkr", "AAPL", "sell", "1"];
    for (class, extra, needle) in [
        (
            "both distances",
            vec!["--type", "trailing", "--trail", "5", "--trail-percent", "1"],
            "trails by a distance or by a percent, not both",
        ),
        (
            "a percent of 100",
            vec!["--type", "trailing-limit", "--trail-percent", "100", "--offset", "0"],
            "the trail percent 100 of a trailing_limit order is not above 0 and below 100",
        ),
        (
            "a percent that is no number",
            vec!["--type", "trailing", "--trail-percent", "x"],
            "not a percent: --trail-percent",
        ),
        (
            "a percent off the trailing kinds",
            vec!["@100", "--trail-percent", "1"],
            "error [order.terms.trail_percent_off_trailing]: a trail percent belongs to a trailing order",
        ),
        (
            "an activation on a trailing take-profit",
            vec!["--type", "trailing-take-profit", "--trail", "2", "--trigger", "9"],
            "--type trailing-take-profit takes no --trigger",
        ),
        (
            "a trailing take-profit with no trail",
            vec!["--type", "trailing-take-profit"],
            "needs a trail distance above zero",
        ),
        (
            "a trailing take-profit with a price",
            vec!["@100", "--type", "trailing-take-profit", "--trail", "2"],
            "takes no price",
        ),
        (
            "a negative offset",
            vec!["--type", "trailing-take-profit", "--trail", "2", "--offset=-1"],
            "is below zero",
        ),
    ] {
        let argv: Vec<&str> = base.iter().copied().chain(extra).collect();
        let e = parse_submit_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(e.message.contains(needle), "{class}: {}", e.message);
    }
}

/// **An adjustable stop**: `--adjust-at` with `--adjust-to stop|stop-limit|trailing` and the target's prices
/// becomes the wire's `adjust` (each target, any spelling), and the preview names it. Each misuse is refused
/// before a node is asked: a flag without its partner and a term of another target by the shared reader's
/// words, the numbers in `vike_model::stop_adjust_refusal`'s.
#[test]
fn an_adjustable_stop_rides_the_wire_and_its_misuse_is_refused() {
    use vike_model::{OrderStopAdjust, OrderStopAdjustTo};
    // a sell stop at 90: its adjustment level is above it, the target's stop below that level
    let base = ["okx", "BTC-USDT-SWAP", "sell", "1", "--type", "stop", "--trigger", "90"];
    let with = |extra: &[&'static str]| {
        let mut argv = base.to_vec();
        argv.extend_from_slice(extra);
        argv
    };
    let adjust = |extra: &[&'static str]| request_of(&with(extra)).adjust;
    assert_eq!(
        adjust(&["--adjust-at", "110", "--adjust-to", "stop", "--adjust-stop", "100"]),
        Some(OrderStopAdjust { at: 110.0, to: OrderStopAdjustTo::Stop { stop: 100.0 } })
    );
    assert_eq!(
        adjust(&[
            "--adjust-at=110",
            "--adjust-to",
            "STOP-LIMIT",
            "--adjust-stop",
            "100",
            "--adjust-limit",
            "99",
        ]),
        Some(OrderStopAdjust {
            at: 110.0,
            to: OrderStopAdjustTo::StopLimit { stop: 100.0, limit: 99.0 }
        })
    );
    assert_eq!(
        adjust(&[
            "--adjust-at",
            "110",
            "--adjust-to",
            "trailing",
            "--adjust-stop",
            "100",
            "--adjust-trail-percent",
            "2",
        ]),
        Some(OrderStopAdjust {
            at: 110.0,
            to: OrderStopAdjustTo::Trailing { stop: 100.0, trail: None, trail_percent: Some(2.0) }
        })
    );
    assert_eq!(request_of(&base).adjust, None, "no flag, no field");
    let line = crate::cmd::trade::describe_command(&CommandWire::Submit(request_of(&with(&[
        "--adjust-at",
        "110",
        "--adjust-to",
        "trailing",
        "--adjust-stop",
        "100",
        "--adjust-trail",
        "3",
    ]))));
    assert!(line.contains(" [adjust at 110 to trailing from 100 by 3] "), "{line}");

    for (class, argv, needle) in [
        ("a level with no target", with(&["--adjust-at", "110"]), "--adjust-at needs --adjust-to"),
        (
            "a target with no level",
            with(&["--adjust-to", "stop", "--adjust-stop", "100"]),
            "need --adjust-at <price>",
        ),
        (
            "a target with no stop",
            with(&["--adjust-at", "110", "--adjust-to", "stop"]),
            "--adjust-to: an adjustment to `stop` needs its target's stop price",
        ),
        (
            "a target that is none",
            with(&["--adjust-at", "110", "--adjust-to", "sideways", "--adjust-stop", "100"]),
            "is not an adjustment target",
        ),
        (
            "a term of another target",
            with(&[
                "--adjust-at",
                "110",
                "--adjust-to",
                "stop",
                "--adjust-stop",
                "100",
                "--adjust-limit",
                "99",
            ]),
            "takes no limit price",
        ),
        (
            "a level that is no number",
            with(&["--adjust-at", "x", "--adjust-to", "stop", "--adjust-stop", "100"]),
            "not a price: --adjust-at",
        ),
        (
            "a level on the stop's own side",
            with(&["--adjust-at", "80", "--adjust-to", "stop", "--adjust-stop", "85"]),
            "is not on the protected side of the stop 90",
        ),
        (
            "a target that would fire at once",
            with(&["--adjust-at", "110", "--adjust-to", "stop", "--adjust-stop", "120"]),
            "is not on the near side of its level 110",
        ),
        (
            "a trailing target with two distances",
            with(&[
                "--adjust-at",
                "110",
                "--adjust-to",
                "trailing",
                "--adjust-stop",
                "100",
                "--adjust-trail",
                "2",
                "--adjust-trail-percent",
                "1",
            ]),
            "the adjustment's target: a trailing order trails by a distance or by a percent",
        ),
        (
            "an adjustment on a limit",
            vec![
                "okx",
                "BTC-USDT-SWAP",
                "sell",
                "1",
                "@100",
                "--adjust-at",
                "110",
                "--adjust-to",
                "stop",
                "--adjust-stop",
                "100",
            ],
            "an adjustment belongs to a stop or a stop_limit order; this is a limit order",
        ),
    ] {
        let e = parse_submit_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(e.message.contains(needle), "{class}: {}", e.message);
    }
}

/// **A condition read on another venue** (decision 0267's 2.13): `--when-price-on` rides the release as typed
/// beside a condition that names its symbol, and the preview says whose price it waits for. It needs
/// `--when-price` (which needs `--at`), a symbol in the word, and a venue id exactly, each refused before a node
/// is asked.
#[test]
fn a_price_venue_rides_the_release_and_its_misuse_is_refused() {
    use vike_tradehub_client::wire::OrderReleasePriceWire;
    let base = ["ibkr", "AAPL", "buy", "1", "@190"];
    let with = |extra: &[&'static str]| {
        let mut argv = base.to_vec();
        argv.extend_from_slice(extra);
        argv
    };
    let at = ["--at", "2099-11-01T12:00:00Z"];
    let o = request_of(&with(&[
        at[0],
        at[1],
        "--when-price",
        "above:BTCUSDT:100000",
        "--when-price-on",
        "binance",
    ]));
    assert_eq!(
        o.release,
        Some(OrderReleaseWire {
            at: 4_097_217_600_000,
            price: Some(OrderReleasePriceWire::Above(100_000.0)),
            symbol: Some("BTCUSDT".into()),
            venue: Some("binance".into()),
        })
    );
    let line = crate::cmd::trade::describe_command(&CommandWire::Submit(o));
    assert!(
        line.contains(
            " [releases at 2099-11-01T12:00:00Z once BTCUSDT on binance is at or above 100000] "
        ),
        "{line}"
    );
    for (class, argv, needle) in [
        (
            "a venue with no condition",
            with(&["--when-price-on", "binance"]),
            "--when-price-on needs --when-price",
        ),
        (
            "a condition with no moment",
            with(&["--when-price", "above:BTCUSDT:1", "--when-price-on", "binance"]),
            "--when-price needs --at",
        ),
        (
            "a condition with no symbol",
            with(&[at[0], at[1], "--when-price", "above:1", "--when-price-on", "binance"]),
            "--when-price-on: a price read on `binance` names its symbol",
        ),
        (
            "a venue that is no roster id",
            with(&[at[0], at[1], "--when-price", "above:BTCUSDT:1", "--when-price-on", "Binance"]),
            "--when-price-on: the price venue `Binance` is not a venue this platform knows",
        ),
    ] {
        let e = parse_submit_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(e.message.contains(needle), "{class}: {}", e.message);
    }
}
