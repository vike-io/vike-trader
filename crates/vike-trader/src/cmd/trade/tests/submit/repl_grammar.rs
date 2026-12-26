//! The REPL's `submit` line: the one-shot verb's flags read by its own functions, and the minted id.

use super::*;

/// The REPL line takes the one-shot verb's wave-2 flags by its own functions: `--display`, `--at`,
/// `--when-price` (spaced or `=`), `--type market-to-limit` and an auction `--time-in-force`, and refuses their
/// misuse in the same words.
#[test]
fn the_repl_submit_takes_the_display_the_release_and_a_market_to_limit() {
    use vike_tradehub_client::wire::{OrderReleasePriceWire, OrderReleaseWire};
    let o = submit(
        parse_line(
            "submit binance BTCUSDT buy 5 @100 --display 1 --at 2099-11-01T12:00:00Z \
             --when-price=below:90",
        )
        .unwrap(),
    );
    assert_eq!(o.display_quantity, Some(1.0));
    assert_eq!(
        o.release,
        Some(OrderReleaseWire {
            at: 4_097_217_600_000,
            price: Some(OrderReleasePriceWire::Below(90.0)),
            symbol: None,
            venue: None,
        })
    );
    let mtl = submit(parse_line("submit binance BTCUSDT buy 1 --type market-to-limit").unwrap());
    assert_eq!(
        (mtl.order_type.as_str(), mtl.price, mtl.trigger_price),
        ("market_to_limit", None, None)
    );
    let auction = submit(
        parse_line("submit binance BTCUSDT buy 1 @market --time-in-force at-close").unwrap(),
    );
    assert_eq!(auction.time_in_force.as_deref(), Some("at-close"));
    for (line, want) in [
        ("submit binance BTCUSDT buy 5 @market --display 1", "belongs to a limit order"),
        ("submit binance BTCUSDT buy 5 @100 --display=5", "hides nothing"),
        ("submit binance BTCUSDT buy 1 @market --when-price above:1", "--when-price needs --at"),
        (
            "submit binance BTCUSDT buy 1 @market --at 2001-01-01T00:00:00Z",
            "error [order.terms.release_past]: --at: the release",
        ),
        ("submit binance BTCUSDT buy 1 --type market-to-limit @100", "takes no @<price>"),
        ("submit binance BTCUSDT buy 1 --type market-to-limit --trigger 9", "takes no --trigger"),
        ("submit binance BTCUSDT buy 1 --at", "--at needs a value"),
    ] {
        let e = parse_line(line).expect_err(line);
        assert!(e.contains(want), "{line}: {e}");
    }
}

/// The REPL line takes the one-shot verb's trailing flags by its own functions: `--trail` and `--offset`
/// (spaced or `=`) beside `--type trailing|trailing-limit` and the optional activation on `--trigger`, and
/// refuses their misuse in the same words.
#[test]
fn the_repl_submit_takes_a_trailing_order() {
    let o = submit(
        parse_line(
            "submit okx BTC-USDT-SWAP sell 1 --type trailing-limit --trail 50 --offset=5 --trigger \
             70000",
        )
        .unwrap(),
    );
    assert_eq!(
        (o.order_type.as_str(), o.trail, o.limit_offset, o.trigger_price),
        ("trailing_limit", Some(50.0), Some(5.0), Some(70000.0))
    );
    let stop = submit(parse_line("sell okx BTC-USDT-SWAP 1 --type trailing --trail=50").unwrap());
    assert_eq!(
        (stop.order_type.as_str(), stop.trail, stop.trigger_price),
        ("trailing", Some(50.0), None)
    );
    for (line, want) in [
        ("submit okx BTC-USDT-SWAP sell 1 --type trailing", "needs a trail distance above zero"),
        ("submit okx BTC-USDT-SWAP sell 1 @100 --trail 5", "a trail belongs to a trailing"),
        ("submit okx BTC-USDT-SWAP sell 1 --type trailing --trail", "--trail needs a value"),
    ] {
        let e = parse_line(line).expect_err(line);
        assert!(e.contains(want), "{line}: {e}");
    }
}

/// The REPL line takes the one-shot verb's pegged order by its own functions: `--peg` (spaced or `=`) and the
/// peg's `--offset` beside `--type pegged`, and refuses its misuse in the same words.
#[test]
fn the_repl_submit_takes_a_pegged_order() {
    use vike_tradehub_client::wire::OrderPegWire;
    let o =
        submit(parse_line("buy ibkr AAPL 1 --type pegged --peg=market --offset -0.02").unwrap());
    assert_eq!((o.order_type.as_str(), o.limit_offset), ("pegged", None));
    assert_eq!(o.peg, Some(OrderPegWire { anchor: "market".into(), offset: -0.02 }));
    for (line, want) in [
        ("buy ibkr AAPL 1 --type pegged", "a pegged order needs its peg"),
        ("buy ibkr AAPL 1 @100 --peg mid", "a peg belongs to a pegged order"),
        ("buy ibkr AAPL 1 --type pegged --peg", "--peg needs a value"),
    ] {
        let e = parse_line(line).expect_err(line);
        assert!(e.contains(want), "{line}: {e}");
    }
}

/// A `submit` line read by BOTH grammars: the REPL's `parse_line` and the one-shot verb over the same tokens
/// (the book first in both). They must build the same order, the order client id aside (the one-shot verb mints its own;
/// the session mints the REPL's in `run_write`).
fn read_by_both(line: &str) -> OrderRequestWire {
    let repl = submit(parse_line(line).unwrap_or_else(|e| panic!("{line}: {e}")));
    let argv: Vec<&str> = line.split_whitespace().skip(1).collect();
    let one_shot =
        super::order::parse_submit_args(&argv).unwrap_or_else(|e| panic!("{line}: {}", e.message));
    let one_shot = submit(one_shot);
    assert_eq!(repl, OrderRequestWire { order_client_id: String::new(), ..one_shot }, "{line}");
    repl
}

/// **The attributes wave's flags at the prompt** (decision 0267): the attributes, a percent trail, a trailing
/// take-profit, an adjustable stop, a price venue and the opening auction's market-to-limit each ride the wire
/// as the one-shot verb builds them, spaced or `=`, and each misuse is refused in the one-shot verb's exact
/// words, since both grammars call the same helpers and `order::submit_rules_usage`.
#[test]
fn the_repl_submit_takes_the_attributes_waves_flags_as_the_one_shot_verb_does() {
    use vike_model::{OrderAttributes, OrderStopAdjust, OrderStopAdjustTo};
    let o =
        read_by_both("submit ibkr AAPL buy 5 @190 --all-or-none --sweep-to-fill --discretion=0.5");
    assert_eq!(
        o.attributes,
        Some(OrderAttributes {
            all_or_none: true,
            sweep_to_fill: true,
            discretionary_amount: Some(0.5)
        })
    );
    let o = read_by_both("submit okx BTC-USDT-SWAP sell 1 --type trailing --trail-percent 1.5");
    assert_eq!((o.trail, o.trail_percent), (None, Some(1.5)));
    let o =
        read_by_both("submit ibkr AAPL sell 1 --type trailing-take-profit --trail=2 --offset 0.5");
    assert_eq!(
        (o.order_type.as_str(), o.trail, o.limit_offset),
        ("trailing_take_profit", Some(2.0), Some(0.5))
    );
    let o = read_by_both(
        "submit ibkr AAPL sell 1 --type stop --trigger 180 --adjust-at 200 --adjust-to trailing \
         --adjust-stop=195 --adjust-trail-percent 1",
    );
    assert_eq!(
        o.adjust,
        Some(OrderStopAdjust {
            at: 200.0,
            to: OrderStopAdjustTo::Trailing { stop: 195.0, trail: None, trail_percent: Some(1.0) }
        })
    );
    let o = read_by_both(
        "submit ibkr AAPL sell 1 @179 --type stop-limit --trigger 180 --adjust-at=200 --adjust-to \
         stop-limit --adjust-stop 195 --adjust-limit=194",
    );
    assert_eq!(
        o.adjust.map(|a| a.to),
        Some(OrderStopAdjustTo::StopLimit { stop: 195.0, limit: 194.0 })
    );
    let o = read_by_both(
        "submit ibkr AAPL buy 1 @190 --at 2099-11-01T12:00:00Z --when-price above:BTCUSDT:100000 \
         --when-price-on=binance",
    );
    let release = o.release.expect("a release");
    assert_eq!(
        (release.symbol.as_deref(), release.venue.as_deref()),
        (Some("BTCUSDT"), Some("binance"))
    );
    let o = read_by_both("submit ibkr AAPL buy 1 --type market-to-limit --time-in-force at-open");
    assert_eq!(
        (o.order_type.as_str(), o.time_in_force.as_deref()),
        ("market_to_limit", Some("at-open"))
    );
    assert_eq!(read_by_both("submit ibkr AAPL buy 5 @190 --display 0").display_quantity, Some(0.0));
    // the buy/sell sugar takes them too
    let sugar = submit(
        parse_line("sell ibkr AAPL 1 --type trailing-take-profit --trail-percent 2").unwrap(),
    );
    assert_eq!(
        (sugar.order_type.as_str(), sugar.trail_percent),
        ("trailing_take_profit", Some(2.0))
    );

    for (line, needle) in [
        ("submit ibkr AAPL buy 1 @market --all-or-none", "belongs to a limit order"),
        (
            "submit ibkr AAPL buy 1 @190 --all-or-none --time-in-force fok",
            "all-or-none at once is `fok`",
        ),
        ("submit ibkr AAPL buy 1 @190 --sweep-to-fill --post-only", "takes liquidity at once"),
        ("submit ibkr AAPL buy 1 @190 --discretion 0", "is not a finite number above zero"),
        ("submit ibkr AAPL sell 1 --type trailing --trail 5 --trail-percent 1", "not both"),
        (
            "submit ibkr AAPL sell 1 --type trailing-take-profit --trail 2 --trigger 9",
            "takes no --trigger",
        ),
        (
            "submit ibkr AAPL sell 1 --type stop --trigger 180 --adjust-at 170 --adjust-to stop \
             --adjust-stop 175",
            "is not on the protected side of the stop 180",
        ),
        (
            "submit ibkr AAPL sell 1 --type stop --trigger 180 --adjust-at 200",
            "--adjust-at needs --adjust-to",
        ),
        (
            "submit ibkr AAPL buy 1 @190 --at 2099-11-01T12:00:00Z --when-price above:1 \
             --when-price-on binance",
            "names its symbol",
        ),
        (
            "submit ibkr AAPL buy 1 @190 --when-price-on binance",
            "--when-price-on needs --when-price",
        ),
        (
            "submit ibkr AAPL buy 1 --type market-to-limit --time-in-force at-close",
            "belongs to a market or a limit order",
        ),
    ] {
        let repl = parse_line(line).expect_err(line);
        let argv: Vec<&str> = line.split_whitespace().skip(1).collect();
        let one_shot = super::order::parse_submit_args(&argv).expect_err(line).message;
        assert_eq!(repl, one_shot, "{line}");
        assert!(repl.starts_with("submit: ") && repl.contains(needle), "{line}: {repl}");
    }
    let e = parse_line("submit ibkr AAPL sell 1 --type stop --trigger 180 --adjust-at")
        .expect_err("no value");
    assert!(e.contains("--adjust-at needs a value"), "{e}");
}

/// **The prompt's `--reason` guard knows every flag the one-shot `submit` defines** (its wrapper's `--node`,
/// `--yes`, ... aside, which this line does not take): a flag one grammar gains and the other's table lacks
/// would go out swallowed at the prompt, the order without it.
#[test]
fn every_one_shot_submit_flag_is_refused_after_reason_at_the_prompt_too() {
    use super::oneshot::{WrapperArgs, flags_of};
    let wrapper = flags_of::<WrapperArgs>();
    for flag in
        flags_of::<super::order::SubmitCommand>().into_iter().filter(|f| !wrapper.contains(f))
    {
        let line = format!("submit binance BTCUSDT buy 1 @100 --reason why {flag}");
        let (cmd, reason) = split_reason(&line);
        let msg = super::repl::grammar_orders::swallowed_flag(cmd, reason.as_deref())
            .unwrap_or_else(|| panic!("{flag}: swallowed at the prompt"));
        assert!(msg.contains(&format!("Put `{flag}` BEFORE --reason")), "{flag}: {msg}");
    }
}

#[test]
fn parse_submit_limit_with_reduce_only() {
    let v = parse_line("submit binance BTCUSDT buy 0.5 @59000 --reduce-only").unwrap();
    assert!(v.is_write());
    let o = submit(v);
    assert_eq!(o.venue, "binance");
    assert_eq!(o.symbol, "BTCUSDT");
    assert_eq!(o.side, 1);
    assert_eq!(o.qty, 0.5);
    assert_eq!(o.order_type, "limit");
    assert_eq!(o.price, Some(59000.0));
    assert!(o.reduce_only);
    // The PARSER leaves it empty; `run_write` mints before the preview (see the two tests
    // below and `verbs::fill_order_client_id`). Keeping the parser pure is what makes every
    // grammar test here deterministic.
    assert!(o.order_client_id.is_empty());
}

/// The REPL takes the lifetime flags by the one-shot verb's own rules (`order::lifetime_flags`): the same
/// wire word, the old frame for the default, and a lifetime flag typed after `--reason` is refused, because
/// swallowed there a maker-only order would go out as a plain limit that takes liquidity.
#[test]
fn the_repl_takes_the_lifetime_flags() {
    let o = submit(parse_line("submit okx BTC-USDT-SWAP buy 1 @100 --post-only").unwrap());
    assert_eq!((o.time_in_force.as_deref(), o.gtd_expiry), (Some("post-only"), None));
    let o = submit(parse_line("buy binance BTCUSDT 1 @100 --time-in-force ioc").unwrap());
    assert_eq!(o.time_in_force.as_deref(), Some("ioc"));
    let o = submit(
        parse_line(
            "sell binance BTCUSDT.P 1 @100 --time-in-force=gtd --expires=2099-11-01T12:00:00Z",
        )
        .unwrap(),
    );
    assert_eq!(o.time_in_force.as_deref(), Some("gtd"));
    assert_eq!(o.gtd_expiry, vike_model::parse_utc_timestamp_ms("2099-11-01T12:00:00Z"));
    let o = submit(parse_line("submit binance BTCUSDT buy 1 @100").unwrap());
    assert_eq!((o.time_in_force, o.gtd_expiry), (None, None), "the old frame");
    for bad in [
        "submit okx BTC-USDT-SWAP buy 1 @100 --post-only --time-in-force ioc",
        "submit okx BTC-USDT-SWAP buy 1 @market --post-only",
        "submit binance BTCUSDT buy 1 @100 --time-in-force",
        "submit binance BTCUSDT buy 1 @100 --time-in-force gtd",
        "submit binance BTCUSDT buy 1 @100 --time-in-force forever",
    ] {
        assert!(parse_line(bad).is_err(), "{bad}: must be refused");
    }
    for line in [
        "submit okx BTC-USDT-SWAP buy 1 @100 --reason why --post-only",
        "submit binance BTCUSDT buy 1 @100 --reason why --time-in-force ioc",
        "submit binance BTCUSDT buy 1 @100 --reason why --expires=2099-01-01T00:00:00Z",
    ] {
        let (cmd, reason) = split_reason(line);
        let msg = super::repl::grammar_orders::swallowed_flag(cmd, reason.as_deref())
            .unwrap_or_else(|| panic!("{line}: must be refused"));
        assert!(msg.contains("BEFORE --reason"), "{line}: {msg}");
    }
}

/// **THE defect, at this surface.** A parsed `submit` carries no order client id, and the node REFUSES a
/// remote submit with an empty one — so what actually goes on the wire must be the MINTED
/// command. This pins the exact composition `run_write` performs (mint, then describe), which
/// is the step that was missing entirely.
#[test]
fn a_submit_reaches_the_wire_with_a_minted_venue_valid_order_client_id() {
    let cmd = parse_line("submit sim BTCUSDT buy 1 @100").unwrap().to_wire_command().unwrap();
    let CommandWire::Submit(unminted) = &cmd else { panic!("expected Submit") };
    assert!(unminted.order_client_id.is_empty(), "the parser mints nothing");

    let mut order_client_ids = verbs::order_client_id_minter(OrderClientIdSource::Cli);
    let sent = verbs::fill_order_client_id(cmd, &mut order_client_ids, None, |_| true);
    let CommandWire::Submit(o) = &sent else { panic!("still a Submit") };
    assert!(
        vike_model::is_valid_crypto_order_client_id(&o.order_client_id),
        "the node refuses an empty order client id and the venue refuses a non-alphanumeric one: {:?}",
        o.order_client_id
    );
    // A v2 id the CLI made: `C`, no strategy, no account (no frame), and it opens long.
    assert!(o.order_client_id.starts_with("C000000"), "{:?}", o.order_client_id);
    assert!(o.order_client_id.ends_with("OL"), "{:?}", o.order_client_id);
    // …and the operator can SEE it: the preview line carries the handle they type back.
    let preview = describe_command(&sent);
    assert!(
        preview.contains(&format!("order_client_id={}", o.order_client_id)),
        "the preview must show the id that is sent: {preview}"
    );
}

/// `--order-client-id` pins an id (both flag forms), and an unusable one is a clean parse error rather
/// than a silent fallback to a minted id the caller did not ask for.
#[test]
fn order_client_id_override_pins_the_id_and_rejects_an_unusable_one() {
    for line in [
        "submit sim BTCUSDT buy 1 @100 --order-client-id abc123",
        "buy sim BTCUSDT 1 @market --order-client-id=abc123",
    ] {
        let o = submit(parse_line(line).unwrap());
        assert_eq!(o.order_client_id, "abc123", "{line}");
    }
    // A pinned id survives the mint untouched — that is what "pin" means.
    let cmd = parse_line("submit sim BTCUSDT buy 1 @market --order-client-id abc123")
        .unwrap()
        .to_wire_command();
    let mut order_client_ids = verbs::order_client_id_minter(OrderClientIdSource::Cli);
    let CommandWire::Submit(o) =
        verbs::fill_order_client_id(cmd.unwrap(), &mut order_client_ids, None, |_| true)
    else {
        panic!("still a Submit")
    };
    assert_eq!(o.order_client_id, "abc123");

    assert!(parse_line("submit sim BTCUSDT buy 1 --order-client-id").is_err()); // dangling value
    assert!(parse_line("submit sim BTCUSDT buy 1 --order-client-id=").is_err()); // empty is not a pin
    assert!(parse_line("submit sim BTCUSDT buy 1 --order-client-id has space").is_err()); // eats a positional
    assert!(parse_line("submit sim BTCUSDT buy 1 --order-client-id c-1").is_err()); // '-' is not venue-safe
    assert!(
        parse_line(&format!("submit sim B buy 1 --order-client-id {}", "x".repeat(33))).is_err()
    );
}

/// **A missing `@` token is refused, never a market order** (PowerShell drops an unquoted `@60000`): only
/// `@market` makes one. The one-shot verb refuses the same line in the same words (`order::trigger_order`).
#[test]
fn parse_submit_needs_a_price_token_and_market_is_explicit() {
    for line in [
        "submit sim ETHUSDT sell 2",
        "sell binance BTCUSDT 1.0",
        "buy binance BTCUSDT 1.0 --reduce-only",
        "submit binance BTCUSDT sell 1 --type take-profit --trigger 70000",
    ] {
        let repl = parse_line(line).expect_err(line);
        assert!(
            repl.starts_with(
                "error [cli.trade.order.price_token_missing]: submit: no price token: write \
                 @<price> for a limit or @market"
            ) && repl.contains("quote it, '@60000'"),
            "{line}: {repl}"
        );
        if line.starts_with("submit ") {
            let argv: Vec<&str> = line.split_whitespace().skip(1).collect();
            let one_shot = super::order::parse_submit_args(&argv).expect_err(line).message;
            assert_eq!(repl, one_shot, "{line}");
        }
    }
    // Explicit @market → market.
    let o = submit(parse_line("submit sim ETHUSDT sell 2 @market").unwrap());
    assert_eq!((o.side, o.order_type.as_str(), o.price), (-1, "market", None));
    assert!(!o.reduce_only);
    // A kind that takes no price needs no token: a stop is still taken without one.
    let o = read_by_both("submit sim ETHUSDT sell 2 --type stop --trigger 1800");
    assert_eq!((o.order_type.as_str(), o.price, o.trigger_price), ("stop", None, Some(1800.0)));
}

#[test]
fn parse_submit_buy_sell_sugar() {
    let o = submit(parse_line("buy binance BTCUSDT 1.0 @100").unwrap());
    assert_eq!(o.side, 1);
    assert_eq!(o.price, Some(100.0));
    let o = submit(parse_line("sell binance BTCUSDT 1.0 @market").unwrap());
    assert_eq!(o.side, -1);
    assert_eq!(o.order_type, "market");
}

#[test]
fn parse_submit_rejects_bad_input() {
    assert!(parse_line("submit binance BTCUSDT buy").is_err()); // missing qty
    assert!(parse_line("submit binance BTCUSDT sideways 1").is_err()); // bad side
    assert!(parse_line("submit binance BTCUSDT buy notaqty").is_err()); // bad qty
    assert!(parse_line("submit binance BTCUSDT buy 0 @100").is_err()); // qty must be > 0
    assert!(parse_line("submit binance BTCUSDT buy -1 @100").is_err()); // negative qty
    assert!(parse_line("submit binance BTCUSDT buy 1 @notaprice").is_err()); // bad price
    assert!(parse_line("submit only three tokens").is_err()); // too few positionals
}
