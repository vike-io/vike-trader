//! Native trigger orders (stop, take-profit, trailing, pegged) and the preview line that names their price.

use super::*;

// ---- native trigger orders: `--type` + `--trigger` ----------------------------------------------

/// `modify --trigger` names the new trigger price alone or beside the other two, and is a finite number.
#[test]
fn a_modify_names_a_trigger() {
    assert_eq!(
        parse_modify_args(&["c-1", "--trigger", "95"]).expect("a trigger alone is a change"),
        Verb::Modify {
            order_client_id: "c-1".into(),
            new_qty: None,
            new_price: None,
            new_trigger_price: Some(95.0),
        }
    );
    let e = parse_modify_args(&["c-1", "--trigger", "inf"]).expect_err("no finite trigger");
    assert!(e.message.contains("trigger must be a finite number"), "{}", e.message);
    let e = parse_modify_args(&["c-1"]).expect_err("nothing to change");
    assert!(e.message.contains("a new trigger price"), "{}", e.message);
}

/// The restart-safe-orders drill's protective stop: a reduce-only stop on a LABELLED book. The
/// account rides exactly as a market or limit order's does, and the type and trigger land on the
/// wire fields the node and the venue adapters already read.
#[test]
fn a_stop_names_its_type_and_trigger_and_keeps_the_book() {
    let o = request_of(&[
        "hyperliquid/LIVE",
        "ETH",
        "sell",
        "0.01",
        "--type",
        "stop",
        "--trigger",
        "1800",
        "--reduce-only",
    ]);
    assert_eq!(o.order_type, "stop");
    assert_eq!(o.trigger_price, Some(1800.0));
    assert_eq!(o.price, None, "a stop carries only its trigger");
    assert_eq!(o.account.as_deref(), Some("LIVE"));
    assert!(o.reduce_only);
}

#[test]
fn a_stop_limit_takes_its_limit_price_as_the_at_token() {
    let o = request_of(&[
        "bybit/DEMO",
        "ETHUSDT",
        "sell",
        "1",
        "@1795",
        "--type",
        "stop-limit",
        "--trigger",
        "1800",
    ]);
    assert_eq!(o.order_type, "stop_limit");
    assert_eq!((o.price, o.trigger_price), (Some(1795.0), Some(1800.0)));
}

/// A take-profit with an `@price` is a limit-if-touched: the price is its limit, the trigger what
/// arms it. `@market` makes it the market-if-touched, and a take-profit with no token is refused:
/// the token alone tells the two apart, and PowerShell drops an unquoted one.
#[test]
fn a_take_profit_takes_its_limit_price_or_market_as_the_at_token() {
    let lit = request_of(&[
        "bybit/DEMO",
        "ETHUSDT",
        "sell",
        "1",
        "@2105",
        "--type",
        "take-profit",
        "--trigger",
        "2100",
    ]);
    assert_eq!(lit.order_type, "take_profit");
    assert_eq!((lit.price, lit.trigger_price), (Some(2105.0), Some(2100.0)));
    let mit = request_of(&[
        "bybit/DEMO",
        "ETHUSDT",
        "sell",
        "1",
        "@market",
        "--type",
        "take-profit",
        "--trigger",
        "2100",
    ]);
    assert_eq!((mit.order_type.as_str(), mit.price), ("take_profit", None));
    let e = parse_submit_args(&[
        "bybit/DEMO",
        "ETHUSDT",
        "sell",
        "1",
        "--type",
        "take-profit",
        "--trigger",
        "2100",
    ])
    .expect_err("a take-profit with no token");
    assert_eq!(e.exit, Exit::Usage);
    assert!(
        e.message
            .starts_with("error [cli.trade.order.price_token_missing]: submit: no price token: "),
        "{}",
        e.message
    );
}

/// **A plain submit with no `@` token is refused, never a market order** (PowerShell drops an unquoted
/// `@60000`): `@market` makes one, and a kind that takes no price (a stop) still needs no token.
#[test]
fn a_submit_with_no_price_token_is_refused_and_market_is_explicit() {
    for argv in [
        vec!["binance", "BTCUSDT", "buy", "0.001"],
        vec!["binance/ALT", "BTCUSDT", "sell", "1", "--reduce-only"],
        vec!["binance", "BTCUSDT", "buy", "1", "--time-in-force", "ioc"],
    ] {
        let e = parse_submit_args(&argv).expect_err("no price token");
        assert_eq!(e.exit, Exit::Usage, "{argv:?}");
        assert_eq!(
            e.message,
            "error [cli.trade.order.price_token_missing]: submit: no price token: write @<price> \
             for a limit or @market for a market order (PowerShell drops an unquoted @60000: quote \
             it, '@60000')",
            "{argv:?}"
        );
    }
    let o = request_of(&["binance", "BTCUSDT", "buy", "0.001", "@market"]);
    assert_eq!((o.order_type.as_str(), o.price), ("market", None));
    let stop = request_of(&["binance", "BTCUSDT", "sell", "1", "--type", "stop", "--trigger", "9"]);
    assert_eq!((stop.order_type.as_str(), stop.price), ("stop", None));
}

/// The hyphenated flag value, the platform's underscore word and any casing all name one kind.
#[test]
fn the_kind_is_read_in_any_casing_and_either_separator() {
    for (word, wire) in [
        ("take-profit", "take_profit"),
        ("take_profit", "take_profit"),
        ("TAKE-PROFIT", "take_profit"),
        ("Stop", "stop"),
    ] {
        let o = request_of(&[
            "binance",
            "BTCUSDT",
            "sell",
            "1",
            "@market",
            "--type",
            word,
            "--trigger",
            "70000",
        ]);
        assert_eq!(o.order_type, wire, "{word}");
    }
}

/// Without the two flags nothing changed: a limit or market order, with no trigger.
#[test]
fn without_the_flags_there_is_no_trigger() {
    assert_eq!(request_of(&["binance", "BTCUSDT", "buy", "1", "@market"]).trigger_price, None);
    assert_eq!(request_of(&["binance", "BTCUSDT", "buy", "1", "@5"]).trigger_price, None);
}

#[test]
fn a_trigger_order_that_does_not_hang_together_is_a_usage_error() {
    for (class, argv, needle) in [
        (
            "--type without --trigger",
            vec!["binance", "BTCUSDT", "sell", "1", "--type", "stop"],
            "--type needs --trigger",
        ),
        (
            "--trigger without --type",
            vec!["binance", "BTCUSDT", "sell", "1", "--trigger", "9"],
            "--trigger needs --type",
        ),
        (
            "a kind that is not a trigger kind",
            vec!["binance", "BTCUSDT", "sell", "1", "--type", "limit", "--trigger", "9"],
            "not a trigger kind",
        ),
        (
            "stop-limit with no limit price",
            vec!["binance", "BTCUSDT", "sell", "1", "--type", "stop-limit", "--trigger", "9"],
            "needs the limit price",
        ),
        (
            "stop with a price",
            vec!["binance", "BTCUSDT", "sell", "1", "@8", "--type", "stop", "--trigger", "9"],
            "takes no @<price>",
        ),
        (
            "take-profit with a zero limit price",
            vec![
                "binance",
                "BTCUSDT",
                "sell",
                "1",
                "@0",
                "--type",
                "take-profit",
                "--trigger",
                "9",
            ],
            "the limit price 0 of a take_profit order is not above zero",
        ),
        (
            "take-profit with a negative limit price",
            vec![
                "binance",
                "BTCUSDT",
                "sell",
                "1",
                "@-1",
                "--type",
                "take-profit",
                "--trigger",
                "9",
            ],
            "the limit price -1 of a take_profit order is not above zero",
        ),
        (
            "stop-limit with a zero limit price",
            vec!["binance", "BTCUSDT", "sell", "1", "@0", "--type", "stop-limit", "--trigger", "9"],
            "a stop_limit order needs a limit price above zero",
        ),
        (
            "a trigger that is not a number",
            vec!["binance", "BTCUSDT", "sell", "1", "--type", "stop", "--trigger", "high"],
            "not a trigger price",
        ),
        (
            "a trigger that is not finite",
            vec!["binance", "BTCUSDT", "sell", "1", "--type", "stop", "--trigger", "inf"],
            "trigger price must be a finite number",
        ),
        (
            "a zero trigger",
            vec!["binance", "BTCUSDT", "sell", "1", "--type", "stop", "--trigger", "0"],
            "--trigger must be a price above zero",
        ),
        (
            "a negative trigger",
            vec!["binance", "BTCUSDT", "sell", "1", "--type", "stop", "--trigger=-5"],
            "--trigger must be a price above zero",
        ),
        (
            "a NaN trigger",
            vec!["binance", "BTCUSDT", "sell", "1", "--type", "stop", "--trigger", "nan"],
            "--trigger must be a price above zero",
        ),
    ] {
        let e = parse_submit_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(e.message.contains(needle), "{class}: {}", e.message);
    }
}

/// **A trailing order**: `--type trailing --trail X` (the activation optional on `--trigger`) and
/// `--type trailing-limit --trail X --offset Y` become the wire's kind word, trail, limit offset and trigger
/// price; any spelling of the kind names it.
#[test]
fn a_trailing_order_carries_its_trail_offset_and_activation() {
    let stop =
        request_of(&["okx", "BTC-USDT-SWAP", "sell", "1", "--type", "trailing", "--trail", "50"]);
    assert_eq!(
        (stop.order_type.as_str(), stop.trail, stop.limit_offset, stop.trigger_price, stop.price),
        ("trailing", Some(50.0), None, None, None)
    );
    for word in ["trailing-limit", "TRAILING_LIMIT"] {
        let limit = request_of(&[
            "ibkr",
            "AAPL",
            "sell",
            "1",
            "--type",
            word,
            "--trail",
            "2",
            "--offset=0.5",
            "--trigger",
            "190",
        ]);
        assert_eq!(
            (limit.order_type.as_str(), limit.trail, limit.limit_offset, limit.trigger_price),
            ("trailing_limit", Some(2.0), Some(0.5), Some(190.0)),
            "{word}"
        );
    }
    let plain = request_of(&["binance", "BTCUSDT", "buy", "1", "@5"]);
    assert_eq!((plain.trail, plain.limit_offset), (None, None), "no flag, no field");
}

/// **A pegged order**: `--type pegged --peg <anchor> [--offset X]` becomes the wire's kind word and peg (the
/// anchor lower-cased, no `--offset` an offset of 0), never a limit offset; anything that does not hang
/// together is a usage error before a node is asked.
#[test]
fn a_pegged_order_carries_its_peg_and_one_that_does_not_hang_together_is_refused() {
    let with = |extra: &[&'static str]| {
        let mut argv = vec!["ibkr", "AAPL", "buy", "1", "--type", "pegged"];
        argv.extend_from_slice(extra);
        argv
    };
    let mid = request_of(&with(&["--peg", "MID", "--offset=-0.05"]));
    assert_eq!(
        (mid.order_type.as_str(), mid.price, mid.trigger_price, mid.limit_offset),
        ("pegged", None, None, None)
    );
    assert_eq!(mid.peg, Some(OrderPegWire { anchor: "mid".into(), offset: -0.05 }));
    let best = request_of(&with(&["--peg", "primary"]));
    assert_eq!(best.peg, Some(OrderPegWire { anchor: "primary".into(), offset: 0.0 }));
    assert_eq!(
        request_of(&["binance", "BTCUSDT", "buy", "1", "@5"]).peg,
        None,
        "no flag, no field"
    );
    for (class, argv, needle) in [
        (
            "no peg",
            with(&[]),
            "error [order.terms.peg_needed]: a pegged order needs its peg: an anchor (best, mid, \
             market, primary)",
        ),
        (
            "an unknown anchor",
            with(&["--peg", "near"]),
            "submit: error [order.submit.peg_anchor]: \"near\" is not a peg anchor: expected one \
             of best, mid, market, primary (any case)",
        ),
        ("a price", with(&["--peg", "mid", "@100"]), "a pegged order takes no price"),
        ("a trigger", with(&["--peg", "mid", "--trigger", "9"]), "takes no --trigger"),
        ("an offset that is no number", with(&["--peg", "mid", "--offset", "x"]), "not a price"),
        (
            "a trail",
            with(&["--peg", "mid", "--trail", "1"]),
            "error [order.submit.trail_off_kind]: a trail belongs to a trailing",
        ),
        (
            "a peg on a limit",
            vec!["ibkr", "AAPL", "buy", "1", "@100", "--peg", "mid"],
            "a peg belongs to a pegged order; this limit order states one",
        ),
    ] {
        let e = parse_submit_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(e.message.contains(needle), "{class}: {}", e.message);
    }
}

/// **The bracket is the SPECIFIC id** (the owner's B2): a submit rule that carries the terms rule's refusal is refused
/// under that rule's `order.terms.*` id, never its own `order.submit.*`; a rule that is its own refusal keeps its id.
#[test]
fn a_submit_rule_is_refused_under_the_terms_id_it_carries_and_its_own_otherwise() {
    for (argv, bracket) in [
        (vec!["ibkr", "AAPL", "buy", "1", "--type", "pegged"], "[order.terms.peg_needed]"),
        (
            vec!["ibkr", "AAPL", "buy", "1", "--type", "pegged", "--peg", "mid", "--trail", "1"],
            "[order.submit.trail_off_kind]",
        ),
    ] {
        let e = parse_submit_args(&argv).expect_err(bracket);
        assert!(e.message.starts_with(&format!("submit: error {bracket}: ")), "{}", e.message);
    }
}

#[test]
fn a_trailing_order_that_does_not_hang_together_is_a_usage_error() {
    let base = ["okx", "BTC-USDT-SWAP", "sell", "1"];
    for (class, extra, needle) in [
        ("no trail", vec!["--type", "trailing"], "needs a trail distance above zero"),
        ("a zero trail", vec!["--type", "trailing", "--trail", "0"], "needs a trail distance"),
        ("a trail that is no number", vec!["--type", "trailing", "--trail", "x"], "not a price"),
        (
            "a trailing-limit with no offset",
            vec!["--type", "trailing-limit", "--trail", "5"],
            "needs a limit offset of zero or more",
        ),
        (
            "a negative offset",
            vec!["--type", "trailing-limit", "--trail", "5", "--offset=-1"],
            "is below zero",
        ),
        (
            "an offset on a trailing stop",
            vec!["--type", "trailing", "--trail", "5", "--offset", "1"],
            "belongs to a trailing_limit order",
        ),
        ("a price", vec!["@100", "--type", "trailing", "--trail", "5"], "takes no price"),
        (
            "a zero activation",
            vec!["--type", "trailing", "--trail", "5", "--trigger", "0"],
            "activation price 0",
        ),
        (
            "an activation that is no number",
            vec!["--type", "trailing", "--trail", "5", "--trigger", "x"],
            "not an activation price",
        ),
        (
            "a trail with no trailing kind",
            vec!["@100", "--trail", "5"],
            "a trail belongs to a trailing, trailing_limit or trailing_take_profit order; this \
             limit order states 5",
        ),
        (
            "an offset on a stop",
            vec!["--type", "stop", "--trigger", "9", "--offset", "1"],
            "a limit offset belongs to a trailing_limit order",
        ),
    ] {
        let argv: Vec<&str> = base.iter().copied().chain(extra).collect();
        let e = parse_submit_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(e.message.contains(needle), "{class}: {}", e.message);
    }
}

/// The line the operator answers `y/N` to must carry the number the order fires at, and a
/// non-trigger order's line must not grow one.
#[test]
fn the_preview_line_shows_the_trigger_price() {
    let describe = |argv: &[&str]| {
        let cmd = submit_of(argv).to_wire_command().expect("a submit is a write");
        crate::cmd::trade::describe_command(&cmd)
    };
    let stop =
        describe(&["binance", "BTCUSDT", "sell", "1", "--type", "stop", "--trigger", "1800"]);
    assert!(stop.contains(" stop trigger=1800 "), "{stop}");
    let limit = describe(&["binance", "BTCUSDT", "sell", "1", "@1795"]);
    assert!(!limit.contains("trigger"), "{limit}");
    assert!(!limit.contains("trail") && !limit.contains("offset"), "{limit}");
    let trailing = describe(&[
        "ibkr",
        "AAPL",
        "sell",
        "1",
        "--type",
        "trailing-limit",
        "--trail",
        "2",
        "--offset",
        "0.5",
        "--trigger",
        "190",
    ]);
    assert!(trailing.contains(" trailing_limit trigger=190 trail=2 offset=0.5 "), "{trailing}");
}

/// **The line the operator answers `y/N` to names the ACCOUNT**, on the order verb and on the three
/// that reduce: the venue alone reads the same for `hyperliquid` and `hyperliquid/LIVE`. `-` is "no
/// account named", not `DEFAULT` (a name the sender chose), as in the bracket and mount lines.
#[test]
fn the_confirmation_line_names_the_account_on_every_order_and_reduce_verb() {
    let describe = crate::cmd::trade::describe_command;
    let submit = |book: &str| {
        let cmd = submit_of(&[book, "ETH", "sell", "1", "--type", "stop", "--trigger", "1800"])
            .to_wire_command()
            .expect("a submit is a write");
        describe(&cmd)
    };
    assert!(
        submit("hyperliquid/LIVE").ends_with(" account=LIVE"),
        "{}",
        submit("hyperliquid/LIVE")
    );
    assert!(
        submit("hyperliquid/DEFAULT").ends_with(" account=DEFAULT"),
        "{}",
        submit("hyperliquid")
    );
    assert!(submit("hyperliquid").ends_with(" account=-"), "{}", submit("hyperliquid"));

    let unnamed = CommandWire::Submit(OrderRequestWire {
        order_client_id: "c1".into(),
        venue: "hyperliquid".into(),
        symbol: "ETH".into(),
        side: 1,
        qty: 1.0,
        order_type: "market".into(),
        price: None,
        trigger_price: None,
        reduce_only: false,
        account: None,
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
    });
    assert_eq!(
        describe(&unnamed),
        "SUBMIT buy hyperliquid ETH qty=1 market order_client_id=c1 account=-",
        "a Submit that names no account says so"
    );

    let (venue, account) = (Some("hyperliquid".to_string()), Some("LIVE".to_string()));
    assert_eq!(
        describe(&CommandWire::Flatten {
            venue: "hyperliquid".into(),
            symbol: "ETH".into(),
            account: account.clone()
        }),
        "FLATTEN hyperliquid ETH account=LIVE"
    );
    assert_eq!(
        describe(&CommandWire::MarketExit { venue: venue.clone(), account: account.clone() }),
        "MARKET-EXIT venue=hyperliquid account=LIVE"
    );
    assert_eq!(
        describe(&CommandWire::MassCancel { venue, symbol: None, account }),
        "MASS-CANCEL venue=hyperliquid symbol=* account=LIVE"
    );
    assert_eq!(
        describe(&CommandWire::MarketExit { venue: None, account: None }),
        "MARKET-EXIT venue=* account=-",
        "the unscoped panic button names no account"
    );
}
