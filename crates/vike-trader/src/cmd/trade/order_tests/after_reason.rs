//! A `submit` flag written after `--reason` is refused, never swallowed: one row per flag `clap` defines.

use super::*;

/// One row per flag `submit` defines: how it is typed AFTER `--reason` (bare and, for the long
/// flags that take a value, inline `--flag=value`), and the flag the refusal must name.
/// [`oneshot::flags_of`] derives the list from the `clap` definition, so
/// `every_submit_flag_has_a_row_here` fails the day a flag is added without its row.
const SUBMIT_FLAG_ROWS: [(&str, &str); 52] = [
    ("--reduce-only", "--reduce-only"),
    ("--order-client-id", "--order-client-id"),
    ("--order-client-id=abc123", "--order-client-id"),
    ("--type", "--type"),
    ("--type=stop", "--type"),
    ("--trigger", "--trigger"),
    ("--trigger=100", "--trigger"),
    // swallowed, a trailing order would go out without its trail (and so be refused) or its offset
    ("--trail", "--trail"),
    ("--trail=5", "--trail"),
    ("--offset", "--offset"),
    ("--offset=1", "--offset"),
    // swallowed, a pegged order would go out without its peg (and so be refused)
    ("--peg", "--peg"),
    ("--peg=mid", "--peg"),
    // the lifetime: swallowed by `--reason`, a `--post-only` would go out as a plain limit that takes liquidity
    ("--time-in-force", "--time-in-force"),
    ("--time-in-force=ioc", "--time-in-force"),
    // the retired spelling (hidden, refused by name before `--reason`): after it, still never swallowed
    ("--tif", "--tif"),
    ("--tif=ioc", "--tif"),
    ("--expires", "--expires"),
    ("--expires=2030-01-01T00:00:00Z", "--expires"),
    ("--post-only", "--post-only"),
    // swallowed, an iceberg goes out wholly in view and a held order goes out NOW
    ("--display", "--display"),
    ("--display=1", "--display"),
    ("--at", "--at"),
    ("--at=2030-01-01T00:00:00Z", "--at"),
    ("--when-price", "--when-price"),
    ("--when-price=above:1", "--when-price"),
    // swallowed, the condition reads the order's own venue's price
    ("--when-price-on", "--when-price-on"),
    ("--when-price-on=binance", "--when-price-on"),
    // swallowed, a percent trailing order goes out with no trail (and so is refused)
    ("--trail-percent", "--trail-percent"),
    ("--trail-percent=1", "--trail-percent"),
    // swallowed, a limit order goes out without its attribute: it fills in part, or at its price alone
    ("--all-or-none", "--all-or-none"),
    ("--sweep-to-fill", "--sweep-to-fill"),
    ("--discretion", "--discretion"),
    ("--discretion=0.5", "--discretion"),
    // swallowed, a stop goes out that never adjusts
    ("--adjust-at", "--adjust-at"),
    ("--adjust-at=110", "--adjust-at"),
    ("--adjust-to", "--adjust-to"),
    ("--adjust-to=stop", "--adjust-to"),
    ("--adjust-stop", "--adjust-stop"),
    ("--adjust-stop=105", "--adjust-stop"),
    ("--adjust-limit", "--adjust-limit"),
    ("--adjust-limit=104", "--adjust-limit"),
    ("--adjust-trail", "--adjust-trail"),
    ("--adjust-trail=2", "--adjust-trail"),
    ("--adjust-trail-percent", "--adjust-trail-percent"),
    ("--adjust-trail-percent=1", "--adjust-trail-percent"),
    ("--node", "--node"),
    ("--node=h:1", "--node"),
    ("--yes", "--yes"),
    ("-y", "-y"),
    ("--json", "--json"),
    ("--no-wait", "--no-wait"),
];

/// `--reason` takes everything after it, flags included, so ANY flag of `submit` written after it
/// never reaches the order: `--type`/`--trigger` would send a plain MARKET order, and a dropped
/// `--reduce-only` would OPEN risk. Each is refused instead, telling the operator where the flag goes.
#[test]
fn any_submit_flag_after_reason_is_refused_not_swallowed() {
    for (typed, flag) in SUBMIT_FLAG_ROWS {
        let argv = ["binance", "BTCUSDT", "sell", "1", "--reason", "why", typed];
        let e = parse_submit_args(&argv).expect_err(typed);
        assert_eq!(e.exit, Exit::Usage, "{typed}");
        assert!(e.message.contains(&format!("`{flag}`")), "{typed}: {}", e.message);
        assert!(
            e.message.contains(&format!("Put `{flag}` BEFORE --reason")),
            "{typed}: {}",
            e.message
        );
    }
    // The shapes an operator actually types: several flags, one of them the dangerous one.
    for argv in [
        vec!["binance", "BTCUSDT", "sell", "1", "--reason", "why", "--reduce-only", "--yes"],
        vec![
            "binance",
            "BTCUSDT",
            "sell",
            "1",
            "--reason",
            "why",
            "--type",
            "stop",
            "--trigger",
            "100",
            "--yes",
        ],
    ] {
        let e = parse_submit_args(&argv).expect_err("a swallowed flag is refused");
        assert_eq!(e.exit, Exit::Usage, "{argv:?}");
        assert!(e.message.contains("BEFORE --reason"), "{argv:?}: {}", e.message);
    }
}

/// The list the guard reads is the one the `clap` definition gives, and every flag in it has a row
/// in [`SUBMIT_FLAG_ROWS`] (and every row names a real flag). `--reason` itself is left out: a
/// `--reason` inside the text is only more text.
#[test]
fn every_submit_flag_has_a_row_here() {
    let mut derived = oneshot::flags_of::<SubmitCommand>();
    derived.sort();
    let mut rows: Vec<&str> = SUBMIT_FLAG_ROWS.iter().map(|(_, flag)| *flag).collect();
    rows.sort();
    rows.dedup();
    assert_eq!(derived.iter().map(String::as_str).collect::<Vec<_>>(), rows);
    let o = request_of(&[
        "binance",
        "BTCUSDT",
        "sell",
        "1",
        "@market",
        "--reason",
        "why --reason again",
    ]);
    assert_eq!(o.order_type, "market");
}

#[test]
fn a_reason_that_only_contains_other_words_is_untouched() {
    // Before --reason the same flags build the trigger order, and a reason that merely contains
    // other words (or the words `type` and `trigger` without dashes) is untouched.
    let o = request_of(&[
        "binance",
        "BTCUSDT",
        "sell",
        "1",
        "--type",
        "stop",
        "--trigger",
        "100",
        "--reason",
        "scale out: type of trigger unchanged",
    ]);
    assert_eq!((o.order_type.as_str(), o.trigger_price), ("stop", Some(100.0)));
    assert_eq!(
        request_of(&["binance", "BTCUSDT", "buy", "1", "@market", "--reason", "why"]).trigger_price,
        None
    );
}
