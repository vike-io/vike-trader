//! The TP/SL bracket: its book, entry and exits, its group stem, its preview and its help.

use super::*;

// ---- the TP/SL bracket: `bracket` -----------------------------------------------------------------

fn bracket_of(argv: &[&str]) -> OrderBracketWire {
    match parse_bracket_args(argv).unwrap_or_else(|e| panic!("{argv:?}: {}", e.message)) {
        Verb::Bracket(b) => b,
        other => panic!("expected a Bracket, got {other:?}"),
    }
}

/// The IG case the proof is for: a market entry, both exits as flags. The book is REQUIRED and reads
/// exactly as `submit`'s does (a bare venue names no account): the wire's three states are argued at
/// `OrderRequestWire::account`.
#[test]
fn a_bracket_takes_the_book_first_and_both_exits_as_flags() {
    let b = bracket_of(&[
        "ig",
        "CS.D.EURUSD.CFD.IP",
        "buy",
        "1",
        "@market",
        "--stop-loss",
        "1.05",
        "--take-profit",
        "1.15",
    ]);
    assert_eq!((b.venue.as_str(), b.symbol.as_str()), ("ig", "CS.D.EURUSD.CFD.IP"));
    assert_eq!((b.side, b.qty, b.entry_price), (1, 1.0, None), "@market is a market entry");
    assert_eq!((b.stop_loss, b.take_profit), (1.05, 1.15));
    assert_eq!(b.account, None);
}

/// **A bracket with no `@` token is refused, never a market entry**: PowerShell drops an unquoted `@60000`,
/// and a missing token used to MEAN market.
#[test]
fn a_bracket_with_no_price_token_is_refused() {
    let e = parse_bracket_args(&["ig", "S", "buy", "1", "--stop-loss", "1", "--take-profit", "9"])
        .expect_err("no price token");
    assert_eq!(e.exit, Exit::Usage);
    assert_eq!(
        e.message,
        "error [cli.trade.order.price_token_missing]: bracket: no price token: write @<price> for \
         a limit or @market for a market order (PowerShell drops an unquoted @60000: quote it, \
         '@60000')"
    );
}

/// `@price` is the entry, wherever it sits among the positionals; `@market` is the market spelling;
/// a sell is side -1; a labelled book reaches the wire unaltered.
#[test]
fn the_entry_is_the_at_token_and_a_label_and_a_side_are_threaded() {
    let limit = bracket_of(&[
        "dukascopy",
        "@150.2",
        "USDJPY",
        "buy",
        "1000",
        "--stop-loss",
        "148",
        "--take-profit",
        "153",
    ]);
    assert_eq!(limit.entry_price, Some(150.2));
    let market = bracket_of(&[
        "dukascopy",
        "USDJPY",
        "sell",
        "1000",
        "@market",
        "--stop-loss",
        "153",
        "--take-profit",
        "148",
    ]);
    assert_eq!((market.side, market.entry_price), (-1, None));
    let labelled = bracket_of(&[
        "binance/ALT",
        "BTCUSDT",
        "buy",
        "1",
        "@market",
        "--stop-loss",
        "1",
        "--take-profit",
        "3",
    ]);
    assert_eq!(labelled.account.as_deref(), Some("ALT"));
}

/// A bracket is an entry WITH both exits: either one missing is a usage error that names the flag,
/// and so is a flag written after `--reason` (it is rationale text there, so the exit is missing).
#[test]
fn a_bracket_without_both_exits_is_a_usage_error_naming_the_flag() {
    for (class, argv, needle) in [
        (
            "no stop-loss",
            vec!["ig", "S", "buy", "1", "@market", "--take-profit", "9"],
            "--stop-loss",
        ),
        (
            "no take-profit",
            vec!["ig", "S", "buy", "1", "@market", "--stop-loss", "1"],
            "--take-profit",
        ),
        (
            "an exit swallowed by --reason",
            vec![
                "ig",
                "S",
                "buy",
                "1",
                "@market",
                "--stop-loss",
                "1",
                "--reason",
                "why",
                "--take-profit",
                "9",
            ],
            "--take-profit",
        ),
    ] {
        let e = parse_bracket_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(
            e.message.contains(needle) && e.message.contains("required"),
            "{class}: {}",
            e.message
        );
    }
}

/// Every number is finite and above zero, refused before the node is asked. The entry is the one the
/// wire cannot guard: `OrderBracketWire::entry_price` writes a non-finite price as `null`, and the
/// node reads `null` as a MARKET entry.
#[test]
fn a_bracket_number_that_is_not_a_price_is_a_usage_error() {
    let with = |extra: &[&'static str]| {
        let mut argv = vec!["ig", "S", "buy", "1", "--stop-loss", "1", "--take-profit", "9"];
        argv.extend_from_slice(extra);
        argv
    };
    for (class, argv, needle) in [
        ("an infinite entry", with(&["@inf"]), "entry price must be a finite number"),
        ("a NaN entry", with(&["@nan"]), "entry price must be a finite number"),
        ("a zero entry", with(&["@0"]), "entry price must be a finite number"),
        ("a word for an entry", with(&["@soon"]), "not a number for entry price"),
        ("two entries", with(&["@1", "@2"]), "more than one @price token"),
        (
            "a zero qty",
            vec!["ig", "S", "buy", "0", "--stop-loss", "1", "--take-profit", "9"],
            "qty must be a finite number above zero",
        ),
        (
            "an infinite qty",
            vec!["ig", "S", "buy", "inf", "--stop-loss", "1", "--take-profit", "9"],
            "qty must be a finite number above zero",
        ),
        (
            "a NaN stop-loss",
            vec!["ig", "S", "buy", "1", "@market", "--stop-loss", "nan", "--take-profit", "9"],
            "--stop-loss must be a finite number",
        ),
        (
            "a zero take-profit",
            vec!["ig", "S", "buy", "1", "@market", "--stop-loss", "1", "--take-profit", "0"],
            "--take-profit must be a finite number",
        ),
        (
            "a word for a stop-loss",
            vec!["ig", "S", "buy", "1", "@market", "--stop-loss", "low", "--take-profit", "9"],
            "not a number for --stop-loss",
        ),
        (
            "a side that is not one",
            vec!["ig", "S", "hold", "1", "--stop-loss", "1", "--take-profit", "9"],
            "side must be buy|sell",
        ),
    ] {
        let e = parse_bracket_args(&argv).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(e.message.contains(needle), "{class}: {}", e.message);
    }
}

/// Four positionals, book first: three (the book-less count) is the likeliest authoring mistake and
/// names the forms; and the flags of `submit` that mean nothing to a bracket are refused by `clap`
/// rather than ignored (a bracket has no `--reduce-only` and no trigger kind).
#[test]
fn a_bracket_refuses_a_missing_book_and_the_flags_it_has_no_use_for() {
    let e = parse_bracket_args(&["S", "buy", "1", "--stop-loss", "1", "--take-profit", "9"])
        .expect_err("the book is required");
    assert_eq!(e.exit, Exit::Usage);
    assert!(e.message.contains(vike_model::accounts::account_keys::BOOK_FORMS), "{}", e.message);
    for flag in [["--type", "stop"], ["--trigger", "5"]] {
        let argv =
            ["ig", "S", "buy", "1", "--stop-loss", "1", "--take-profit", "9", flag[0], flag[1]];
        let e = parse_bracket_args(&argv).expect_err(flag[0]);
        assert_eq!(e.exit, Exit::Usage, "{}", flag[0]);
        assert!(e.message.contains(flag[0]), "{}: {}", flag[0], e.message);
    }
    let e =
        parse_bracket_args(&["ig", "S", "buy", "1", "--reduce-only"]).expect_err("--reduce-only");
    assert!(e.message.contains("--reduce-only"), "{}", e.message);
}

/// **A retry pins its first send's group stem** (P4 #12): `--order-client-id` reaches the wire as the stem, and the
/// mint keeps it, so the node's door refuses the resend whole if its legs exist. One outside the charset, one that is
/// no group stem, and one swallowed by `--reason` (which would send a FRESH stem, the second bracket) are usage errors.
#[test]
fn a_bracket_pins_its_group_stem_and_refuses_one_it_cannot_send() {
    const STEM: &str = "S00A307k3x9q2m7d1p4";
    let line = |tail: &[&'static str]| {
        let mut argv =
            vec!["ig", "S", "buy", "1", "@market", "--stop-loss", "1", "--take-profit", "9"];
        argv.extend_from_slice(tail);
        argv
    };
    let pinned = bracket_of(&line(&["--order-client-id", STEM]));
    assert_eq!(pinned.order_client_id.as_deref(), Some(STEM));
    let cmd = CommandWire::Bracket(pinned.clone());
    let mut minter =
        verbs::order_client_id_minter(vike_model::orders::client_id::OrderClientIdSource::Cli);
    assert_eq!(verbs::fill_order_client_id(cmd.clone(), &mut minter, None, |_| true), cmd);
    assert_eq!(bracket_of(&line(&[])).order_client_id, None, "unpinned, the mint gives one");
    for (class, tail, id) in [
        (
            "outside the charset",
            vec!["--order-client-id", "S00-bad"],
            "order.edge.order_client_id_charset",
        ),
        (
            "no group stem",
            vec!["--order-client-id", "S00A307k3x9q2m7d1p4OL"],
            "order.edge.bracket_stem_shape",
        ),
    ] {
        let e = parse_bracket_args(&line(&tail)).expect_err(class);
        assert_eq!(e.exit, Exit::Usage, "{class}");
        assert!(
            e.message.starts_with(&format!("bracket: error [{id}]: ")),
            "{class}: {}",
            e.message
        );
    }
    let e = parse_bracket_args(&line(&["--reason", "retry", "--order-client-id", STEM]))
        .expect_err("swallowed by --reason");
    assert_eq!(e.exit, Exit::Usage);
    assert!(e.message.contains("`--order-client-id` appears after --reason"), "{}", e.message);
}

/// The verb is a WRITE that resolves to `CommandWire::Bracket` UNCHANGED (the group stem is minted at the
/// send, below), and the line the operator answers `y/N` to says what is being sent: the
/// entry, both exits and the account.
#[test]
fn a_bracket_is_a_write_and_its_preview_names_every_leg_and_the_account() {
    let verb = parse_bracket_args(&[
        "ig",
        "EURUSD",
        "buy",
        "1",
        "@market",
        "--stop-loss",
        "1.05",
        "--take-profit",
        "1.15",
    ])
    .unwrap();
    assert!(verb.is_write());
    let cmd = verb.to_wire_command().expect("a bracket is a write");
    let CommandWire::Bracket(spec) = &cmd else { panic!("expected a Bracket, got {cmd:?}") };
    assert_eq!(Verb::Bracket(spec.clone()), verb);
    assert_eq!(
        crate::cmd::trade::describe_command(&cmd),
        "BRACKET buy ig EURUSD qty=1 entry=market stop-loss=1.05 take-profit=1.15 account=-"
    );
}

/// **A bracket's group stem is in the line the operator confirms** when the mint gives it one (a node offering
/// `bracket-stem`); for an older node the mint gives none and the line is the one above.
#[test]
fn a_minted_bracket_stem_is_in_the_preview() {
    let argv =
        ["ig", "EURUSD", "buy", "1", "@market", "--stop-loss", "1.05", "--take-profit", "1.15"];
    let cmd = parse_bracket_args(&argv).unwrap().to_wire_command().expect("a write");
    let mint = |takes: bool| {
        let mut minter =
            verbs::order_client_id_minter(vike_model::orders::client_id::OrderClientIdSource::Cli);
        verbs::fill_order_client_id(cmd.clone(), &mut minter, None, |_| takes)
    };
    let stemmed = mint(true);
    let CommandWire::Bracket(spec) = &stemmed else {
        panic!("expected a Bracket, got {stemmed:?}")
    };
    let stem = spec.order_client_id.as_deref().expect("a stem where the node takes one");
    assert!(stem.starts_with("C000000"), "{stem}");
    assert_eq!(
        crate::cmd::trade::describe_command(&stemmed),
        format!(
            "BRACKET buy ig EURUSD qty=1 entry=market stop-loss=1.05 take-profit=1.15 account=- \
             group={stem}"
        )
    );
    assert_eq!(mint(false), cmd, "an older node gets the bracket with no stem");
}

/// `--help` says what the verb needs and what a refusal looks like: both exits, the capability the
/// account owes, the whole-bracket refusal, the no-retry-id warning, and that `--reason` is last.
#[test]
fn the_bracket_help_states_its_exits_its_refusal_and_its_retry_rule() {
    let text = help_of(&["order", "bracket"]);
    for needle in [
        "--stop-loss",
        "--take-profit",
        "bracket-account",
        "WHOLE",
        "SECOND bracket",
        "--order-client-id <the stem it showed>",
        "bracket-stem",
        "--reason must be LAST",
    ] {
        assert!(text.contains(needle), "{needle}:\n{text}");
    }
    assert!(help_of(&["order"]).contains("bracket"), "the group roster names the verb");
}
