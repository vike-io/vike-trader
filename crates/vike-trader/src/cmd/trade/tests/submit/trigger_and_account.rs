//! The REPL's `submit` takes the one-shot verb's trigger order and account, and its `--reason` guard.

use super::*;

// -- the REPL's `submit` takes the one-shot verb's two pieces: a trigger order and an account --------

/// The restart-safe-orders drill's protective stop, typed at the prompt: a reduce-only stop on a
/// LABELLED book. The type and the trigger land on the wire fields the one-shot verb fills, and the
/// account rides as it does there.
#[test]
fn the_repl_submit_takes_a_trigger_order_and_a_named_account() {
    let o = submit(
        parse_line(
            "submit hyperliquid/LIVE ETH sell 0.01 --type stop --trigger 1800 --reduce-only",
        )
        .unwrap(),
    );
    assert_eq!((o.venue.as_str(), o.account.as_deref()), ("hyperliquid", Some("LIVE")));
    assert_eq!((o.order_type.as_str(), o.trigger_price), ("stop", Some(1800.0)));
    assert_eq!(o.price, None, "a stop carries only its trigger");
    assert!(o.reduce_only);

    // stop-limit also takes the limit price; `--flag=value` and the buy/sell sugar work as for order client id.
    let o = submit(
        parse_line("sell bybit/DEMO ETHUSDT 1 @1795 --type=stop-limit --trigger=1800").unwrap(),
    );
    assert_eq!(
        (o.order_type.as_str(), o.price, o.trigger_price),
        ("stop_limit", Some(1795.0), Some(1800.0))
    );
    assert_eq!((o.venue.as_str(), o.account.as_deref(), o.side), ("bybit", Some("DEMO"), -1));

    // `@market` makes the take-profit a market-if-touched; with no token at all it is refused.
    let o = submit(
        parse_line("submit binance BTCUSDT sell 1 @market --type take-profit --trigger 70000")
            .unwrap(),
    );
    assert_eq!(
        (o.order_type.as_str(), o.price, o.trigger_price),
        ("take_profit", None, Some(70000.0))
    );
    assert_eq!(o.account, None, "a bare venue names no account");
}

/// A take-profit with an `@price` is a limit-if-touched at the prompt too, and a trigger kind's
/// `@<price>` at zero or below is refused in the one-shot verb's EXACT words: both grammars call
/// `order::submit_rules_usage`.
#[test]
fn the_repl_takes_a_limit_if_touched_and_refuses_a_bad_limit_in_the_one_shot_words() {
    let o = submit(
        parse_line("submit bybit/DEMO ETHUSDT sell 1 @2105 --type take-profit --trigger 2100")
            .unwrap(),
    );
    assert_eq!(
        (o.order_type.as_str(), o.price, o.trigger_price),
        ("take_profit", Some(2105.0), Some(2100.0))
    );
    for (px, kind) in [("@0", "take-profit"), ("@-1", "take-profit"), ("@0", "stop-limit")] {
        let line = format!("submit binance BTCUSDT sell 1 {px} --type {kind} --trigger 9");
        let argv = ["binance", "BTCUSDT", "sell", "1", px, "--type", kind, "--trigger", "9"];
        let repl = parse_line(&line).expect_err(&line);
        let one_shot = super::order::parse_submit_args(&argv).expect_err(&line).message;
        assert_eq!(repl, one_shot, "{line}");
        assert!(repl.starts_with("submit: ") && repl.contains("limit price"), "{line}: {repl}");
    }
}

/// **The REPL reads the book as the one-shot verb does** (decision 0254): the same words build the same
/// order on both surfaces, a bare venue naming no account, and the node's door judges that. The book's
/// refusals are the selector's.
#[test]
fn the_repl_submit_names_the_account_the_one_shot_verb_names() {
    for (line, argv, account) in [
        (
            "submit binance BTCUSDT buy 1 @market",
            ["binance", "BTCUSDT", "buy", "1", "@market"],
            None,
        ),
        (
            "submit binance/DEFAULT BTCUSDT buy 1 @market",
            ["binance/DEFAULT", "BTCUSDT", "buy", "1", "@market"],
            Some("DEFAULT"),
        ),
        (
            "submit binance/ALT BTCUSDT buy 1 @market",
            ["binance/ALT", "BTCUSDT", "buy", "1", "@market"],
            Some("ALT"),
        ),
        ("buy binance BTCUSDT 1 @market", ["binance", "BTCUSDT", "buy", "1", "@market"], None),
    ] {
        let repl = submit(parse_line(line).unwrap());
        let one_shot = submit(super::order::parse_submit_args(&argv).unwrap());
        assert_eq!(repl.venue, one_shot.venue, "{line}");
        assert_eq!(repl.account, one_shot.account, "{line}");
        assert_eq!(repl.account.as_deref(), account, "{line}");
        assert_eq!(repl.venue, "binance", "{line}");
        assert_eq!(repl.trigger_price, None, "{line}");
    }
    let refused =
        parse_line("buy binance#ALT BTCUSDT 1 @market").expect_err("a route key is no book");
    assert!(refused.starts_with("submit: ") && refused.contains("`binance/ALT`"), "{refused}");
}

/// **The REPL's reducing verbs take a book too**, since a bare venue on a venue of several accounts is now
/// refused and this prompt must have a way to name one. No venue stays the node-wide panic button.
#[test]
fn the_repl_reducing_verbs_read_the_book_as_the_one_shot_verbs_do() {
    let account = |line: &str| match parse_line(line).unwrap() {
        Verb::Flatten { venue, account, .. } => (Some(venue), account),
        Verb::MarketExit { venue, account } | Verb::MassCancel { venue, account, .. } => {
            (venue, account)
        }
        other => panic!("{line}: {other:?}"),
    };
    let named = |account: &str| (Some("hyperliquid".to_string()), Some(account.to_string()));
    for verb in ["flatten %s BTC", "close-all %s", "mass-cancel %s", "mass-cancel %s BTC"] {
        let line = |book: &str| verb.replace("%s", book);
        assert_eq!(
            account(&line("hyperliquid")),
            (Some("hyperliquid".to_string()), None),
            "{verb}"
        );
        assert_eq!(account(&line("hyperliquid/LIVE")), named("LIVE"), "{verb}");
        assert_eq!(account(&line("hyperliquid/DEFAULT")), named("DEFAULT"), "{verb}");
        let refused = parse_line(&line("hyperliquid#LIVE")).expect_err("a route key is no book");
        assert!(refused.contains("`hyperliquid/LIVE`"), "{verb}: {refused}");
    }
    assert_eq!(account("close-all"), (None, None), "the panic button");
    assert_eq!(account("mass-cancel"), (None, None), "and its sibling");
}

/// The refusals are the one-shot verb's own (the same function, so the same words): one flag without
/// the other, a kind that is no trigger kind, a stop with a price, a stop-limit without one, a trigger
/// that is zero, negative, NaN, infinite or not a number, and a flag with no value after it. A bad
/// book is the selector's refusal.
#[test]
fn the_repl_submit_refuses_what_the_one_shot_verb_refuses() {
    for (class, line, needle) in [
        (
            "--type without --trigger",
            "submit binance BTCUSDT sell 1 --type stop",
            "--type needs --trigger",
        ),
        (
            "--trigger without --type",
            "submit binance BTCUSDT sell 1 --trigger 9",
            "--trigger needs --type",
        ),
        (
            "a kind that is not a trigger kind",
            "submit binance BTCUSDT sell 1 --type limit --trigger 9",
            "not a trigger kind",
        ),
        (
            "stop-limit with no limit price",
            "submit binance BTCUSDT sell 1 --type stop-limit --trigger 9",
            "needs the limit price",
        ),
        (
            "stop with a price",
            "submit binance BTCUSDT sell 1 @8 --type stop --trigger 9",
            "takes no @<price>",
        ),
        (
            "a trigger that is not a number",
            "submit binance BTCUSDT sell 1 --type stop --trigger high",
            "not a trigger price",
        ),
        (
            "a trigger that is not finite",
            "submit binance BTCUSDT sell 1 --type stop --trigger inf",
            "trigger price must be a finite number",
        ),
        (
            "a zero trigger",
            "submit binance BTCUSDT sell 1 --type stop --trigger 0",
            "--trigger must be a price above zero",
        ),
        (
            "a negative trigger",
            "submit binance BTCUSDT sell 1 --type stop --trigger -5",
            "--trigger must be a price above zero",
        ),
        (
            "a negative trigger, inline",
            "submit binance BTCUSDT sell 1 --type stop --trigger=-5",
            "--trigger must be a price above zero",
        ),
        (
            "a NaN trigger",
            "submit binance BTCUSDT sell 1 --type stop --trigger nan",
            "--trigger must be a price above zero",
        ),
        (
            "a flag with no value",
            "submit binance BTCUSDT sell 1 --trigger",
            "--trigger needs a value",
        ),
        (
            "a flag that eats a flag",
            "submit binance BTCUSDT sell 1 --type --trigger 9",
            "--type needs a value",
        ),
        (
            "a book with two slashes",
            "submit binance/a/b BTCUSDT sell 1 @market",
            "more than one '/'",
        ),
        ("a lower-case label", "submit binance/alt BTCUSDT sell 1 @market", "binance/alt"),
    ] {
        let err = parse_line(line).expect_err(class);
        assert!(err.starts_with("submit: "), "{class}: {err}");
        assert!(err.contains(needle), "{class}: {err}");
    }
}

/// `--reason` takes the rest of the line, so a trigger flag typed after it would be rationale text and
/// the order would go out as a plain market order. It is refused, in the one-shot verb's words, for
/// both flag spellings and for the buy/sell sugar; a reason that only CONTAINS such words, and any other
/// verb, is left alone.
#[test]
fn a_trigger_flag_after_reason_is_refused_not_swallowed() {
    let refused = |line: &str| {
        let (cmd, reason) = split_reason(line);
        super::repl::grammar_orders::swallowed_flag(cmd, reason.as_deref())
    };
    for line in [
        "submit binance BTCUSDT sell 1 --reason scale out --type stop --trigger 100",
        "submit binance BTCUSDT sell 1 --reason why --trigger=100",
        "sell binance BTCUSDT 1 --reason why --type=stop",
        "SUBMIT binance BTCUSDT sell 1 --reason --type",
    ] {
        let msg = refused(line).unwrap_or_else(|| panic!("{line}: must be refused"));
        assert!(
            msg.starts_with("submit: `--type`") || msg.starts_with("submit: `--trigger`"),
            "{msg}"
        );
        assert!(msg.contains("BEFORE --reason"), "{line}: {msg}");
    }
    for line in [
        "submit binance BTCUSDT sell 1 --type stop --trigger 100 --reason scale out",
        "submit binance BTCUSDT sell 1 --reason the type of trigger is unchanged",
        "submit binance BTCUSDT sell 1",
        "cancel c-1 --reason why --type stop",
        "flatten binance BTCUSDT --reason why --trigger 5",
    ] {
        assert_eq!(refused(line), None, "{line}");
    }
}

/// **A close typed with `--reduce-only` after `--reason` went out as a plain sell, which can OPEN a
/// short**, and a `--order-client-id` there was lost for a minted id. Both are refused like the trigger flags, in
/// both spellings; before `--reason` they are the order's.
#[test]
fn a_reduce_only_or_an_order_client_id_after_reason_is_refused_not_swallowed() {
    let refused = |line: &str| {
        let (cmd, reason) = split_reason(line);
        super::repl::grammar_orders::swallowed_flag(cmd, reason.as_deref())
    };
    for (line, flag) in [
        ("sell binance BTCUSDT 1 --reason close it --reduce-only", "--reduce-only"),
        ("submit binance BTCUSDT buy 1 --reason why --order-client-id abc123", "--order-client-id"),
        ("buy binance BTCUSDT 1 --reason why --order-client-id=abc123", "--order-client-id"),
    ] {
        let msg = refused(line).unwrap_or_else(|| panic!("{line}: must be refused"));
        assert!(msg.contains(&format!("Put `{flag}` BEFORE --reason")), "{line}: {msg}");
    }
    let line =
        "sell binance BTCUSDT 1 @market --reduce-only --order-client-id abc123 --reason close it";
    assert_eq!(refused(line), None, "{line}");
    let o = submit(parse_line(split_reason(line).0).unwrap());
    assert!(o.reduce_only);
    assert_eq!(o.order_client_id, "abc123");
}

/// **At this prompt too, `modify C --qty 5 --reason why --price 100` changed only the qty and `mount …
/// --reason why --params {..}` started on default params.** Refused like the one-shot verbs, in both
/// spellings; a flag before `--reason`, a reason that only mentions the word, and a word that is no flag of
/// this line (`--yes` is the session's) are not.
#[test]
fn a_modify_or_mount_flag_after_reason_is_refused_not_swallowed() {
    let refused = |line: &str| {
        let (cmd, reason) = split_reason(line);
        super::repl::grammar_orders::swallowed_flag(cmd, reason.as_deref())
    };
    for (line, verb, flag) in [
        ("modify C --qty 5 --reason why --price 100", "modify", "--price"),
        ("modify C --price 100 --reason why --qty=5", "modify", "--qty"),
        ("mount bybit BTC 1m --strategy grid.rs --reason why --params {}", "mount", "--params"),
        ("mount bybit BTC 1m --strategy grid.rs --reason why --id=m1", "mount", "--id"),
        ("mount bybit BTC 1m --reason why --strategy grid.rs", "mount", "--strategy"),
        ("unmount m1 --reason why --close", "unmount", "--close"),
    ] {
        let msg = refused(line).unwrap_or_else(|| panic!("{line}: must be refused"));
        assert!(msg.starts_with(&format!("{verb}: `{flag}`")), "{line}: {msg}");
        assert!(msg.contains(&format!("Put `{flag}` BEFORE --reason")), "{line}: {msg}");
    }
    for line in [
        "modify C --qty 5 --price 100 --reason why",
        "modify C --qty 5 --reason the price is unchanged",
        "modify C --qty 5 --reason why --yes",
        "mount bybit BTC 1m --strategy grid.rs --params {} --reason why",
        "unmount m1 --reason why --params {}",
    ] {
        assert_eq!(refused(line), None, "{line}");
    }
}
