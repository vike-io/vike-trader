//! The REPL's other words (cancel, modify, flatten, close-all, mass-cancel, halt, resume) and their Acks.

use super::*;

#[test]
fn parse_cancel() {
    let v = parse_line("cancel c-123").unwrap();
    assert!(v.is_write());
    assert_eq!(v, Verb::Cancel("c-123".into()));
    assert!(parse_line("cancel").is_err());
    assert!(parse_line("cancel a b").is_err());
}

#[test]
fn parse_modify_variants() {
    assert_eq!(
        parse_line("modify c-1 --qty 2.0").unwrap(),
        Verb::Modify {
            order_client_id: "c-1".into(),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        }
    );
    assert_eq!(
        parse_line("modify c-1 --price 100 --qty 3").unwrap(),
        Verb::Modify {
            order_client_id: "c-1".into(),
            new_qty: Some(3.0),
            new_price: Some(100.0),
            new_trigger_price: None,
        }
    );
    assert!(parse_line("modify c-1").is_err()); // nothing to change
    assert!(parse_line("modify").is_err()); // no order client id
    assert!(parse_line("modify c-1 --qty").is_err()); // dangling value
    assert!(parse_line("modify c-1 --bogus 1").is_err()); // unknown flag
}

/// **`modify C --qty 5 --price 1e999` parsed as inf, previewed `price=inf`, and the JSON frame sent `null`,
/// so the node changed only the qty.** A number that is not finite is refused here as at the one-shot
/// (`order_tests.rs`'s `a_modify_number_that_is_not_finite_is_refused`), in the same words; a zero or a
/// negative one stays the node's to judge.
#[test]
fn a_modify_number_that_is_not_finite_is_refused_at_the_prompt() {
    for (flag, raw, what) in [
        ("--price", "1e999", "price"),
        ("--price", "inf", "price"),
        ("--price", "nan", "price"),
        ("--qty", "1e999", "qty"),
        ("--qty", "inf", "qty"),
        ("--qty", "nan", "qty"),
    ] {
        let want = format!("modify: {what} must be a finite number, got {raw:?}");
        assert_eq!(parse_line(&format!("modify C {flag} {raw}")).expect_err(raw), want);
    }
    assert_eq!(
        parse_line("modify C --qty 0 --price -1").unwrap(),
        Verb::Modify {
            order_client_id: "C".into(),
            new_qty: Some(0.0),
            new_price: Some(-1.0),
            new_trigger_price: None,
        }
    );
}

#[test]
fn parse_flatten() {
    assert_eq!(
        parse_line("flatten binance BTCUSDT").unwrap(),
        Verb::Flatten { venue: "binance".into(), symbol: "BTCUSDT".into(), account: None }
    );
    assert!(parse_line("flatten binance").is_err());
    assert!(parse_line("flatten a b c").is_err());
}

#[test]
fn parse_close_all() {
    assert_eq!(parse_line("close-all").unwrap(), Verb::MarketExit { venue: None, account: None });
    assert_eq!(
        parse_line("close-all binance").unwrap(),
        Verb::MarketExit { venue: Some("binance".into()), account: None }
    );
    assert!(parse_line("close-all a b").is_err());
}

/// A REPL word that was renamed is refused by its id, naming the word that replaced it, and never
/// read as it: `market-exit`/`panic` are `close-all`, and no shortening stands beside a full word.
#[test]
fn a_renamed_repl_word_is_refused_naming_its_new_word() {
    for (was, now) in super::repl::grammar::REPL_RENAMED {
        for line in [was.to_string(), format!("{was} binance")] {
            let err = parse_repl_line(&line).expect_err("a renamed word is no verb");
            let want = crate::cmd::trade::plane::renamed(*was, *now);
            assert!(want.starts_with("error [cli.trade.renamed]: "), "{want}");
            assert_eq!(err, super::repl::grammar::LineError::Refused(want), "{line}");
        }
        assert!(parse_line(now).is_ok(), "`{now}` is the verb now");
    }
}

#[test]
fn parse_mass_cancel() {
    assert_eq!(
        parse_line("mass-cancel").unwrap(),
        Verb::MassCancel { venue: None, symbol: None, account: None }
    );
    assert_eq!(
        parse_line("mass-cancel binance").unwrap(),
        Verb::MassCancel { venue: Some("binance".into()), symbol: None, account: None }
    );
    assert_eq!(
        parse_line("mass-cancel binance BTCUSDT").unwrap(),
        Verb::MassCancel {
            venue: Some("binance".into()),
            symbol: Some("BTCUSDT".into()),
            account: None
        }
    );
    assert!(parse_line("mass-cancel a b c").is_err());
}

/// **The read and the two writes are three separate WORDS** (ruling 17), and each carries the
/// `is_write` classification the preview+confirm gate routes on. `status` is the read; `halt`
/// and `resume` each resolve to the one state they name.
#[test]
fn parse_status_reads_and_halt_resume_write() {
    let v = parse_line("status").unwrap();
    assert!(!v.is_write(), "status is a READ");
    assert_eq!(v, Verb::Status);
    for (line, want) in [("halt", TradingState::Halted), ("resume", TradingState::Active)] {
        let v = parse_line(line).unwrap();
        assert!(v.is_write(), "{line} CHANGES the node's mode");
        assert_eq!(v, Verb::SetState(want));
    }
}

/// **The defect ruling 17 removed, pinned as a property rather than as a spelling.** `state` is
/// gone from the grammar with no alias and no deprecation shim, and — the half that matters —
/// NO read verb can be turned into a mode WRITE by adding a token: every candidate below is a
/// clean parse error, so there is no line in this REPL that halts a live daemon except the one
/// word that says `halt`.
#[test]
fn no_word_plus_an_argument_can_change_the_trading_mode() {
    for line in [
        "state",
        "state halted",
        "state active",
        "state reducing",
        "status halted",
        "status active",
        "halt now",
        "resume all",
    ] {
        let parsed = parse_line(line);
        assert!(parsed.is_err(), "{line:?} must not parse, got {parsed:?}");
    }
    // …and nothing that DOES parse as a read is a write.
    for line in ["status", "orders", "positions", "equity", "snapshot", "recent"] {
        assert!(!parse_line(line).unwrap().is_write(), "{line} must stay a read");
    }
}

/// **The removed word gets typed at 3am, so the refusal names its replacements.**
///
/// `state` is gone and stays gone — this is an `Err`, not an alias, because a shim that still
/// worked would keep alive the exact `state halted` line ruling 17 deleted. But an operator
/// pasting a stale runbook line into a live node's prompt must not be handed a bare
/// "unknown command" and sent off to find a page: the sentence has to carry the READ and both
/// WRITES. Pinned for the bare word AND for the argument form, since `state halted` is the
/// spelling a runbook actually holds.
#[test]
fn the_removed_state_verb_answers_with_the_words_that_replaced_it() {
    for line in ["state", "state halted", "state active"] {
        let err = parse_line(line).unwrap_err();
        assert!(err.contains("REMOVED"), "{line:?}: {err}");
        assert!(err.contains("status"), "{line:?} must name the READ: {err}");
        assert!(err.contains("halt"), "{line:?} must name the WRITE: {err}");
        assert!(err.contains("resume"), "{line:?} must name the way back: {err}");
    }
    // …and it is a REFUSAL: nothing parses, so nothing can be sent.
    assert!(parse_line("state halted").is_err());
}

/// `halt` and `resume` build exactly the wire command the node's kill switch reads, and the
/// preview line names the state — so the operator confirming a halt sees `Halted`, not a verb.
#[test]
fn halt_and_resume_reach_the_wire_as_set_trading_state() {
    assert_eq!(
        parse_line("halt").unwrap().to_wire_command().unwrap(),
        CommandWire::SetTradingState(TradingState::Halted)
    );
    assert_eq!(
        parse_line("resume").unwrap().to_wire_command().unwrap(),
        CommandWire::SetTradingState(TradingState::Active)
    );
    assert!(
        describe_command(&CommandWire::SetTradingState(TradingState::Halted))
            .contains("SET-STATE halted")
    );
}

/// The one-shot verbs' argv grammar, and the two properties that are safety rather than
/// convenience: `--yes` defaults OFF (so an unattended run stops at the prompt unless it says
/// otherwise) and `--reason` is carried, so a halt in a runbook can record WHY.
#[test]
fn the_one_shot_mode_grammar_takes_node_yes_and_reason() {
    let parse = |argv: &[&str]| parse_mode_args(argv.iter().map(|s| s.to_string()));
    let a = parse(&["--node", "127.0.0.1:9200"]).unwrap();
    assert_eq!(a.node.as_deref(), Some("127.0.0.1:9200"));
    assert!(!a.yes, "--yes is OFF unless asked for");
    assert_eq!(a.reason, None);

    let a = parse(&["--node=n:1", "-y", "--reason", "feed gap on binance"]).unwrap();
    assert_eq!(a.node.as_deref(), Some("n:1"));
    assert!(a.yes);
    assert_eq!(a.reason.as_deref(), Some("feed gap on binance"));

    assert!(parse(&["--yes=1"]).unwrap_err().contains("--yes"));
    assert!(parse(&["--wat"]).unwrap_err().contains("--wat"));
    assert!(parse(&["-h"]).unwrap_err().is_help());
    // A bare mode word is not an argument of these verbs either — `halt reducing` is a usage
    // error, not a third state. (A positional is never echoed, so the refusal says `<hidden>`.)
    assert!(!parse(&["reducing"]).unwrap_err().is_help());

    // A repeated `--node` is last-wins, and a `--reason` beginning with a single dash is a value
    // (both shapes sit in runbooks); one beginning with `--` is another flag, refused in the old
    // words, and the `--yes` it would have eaten is not set.
    assert_eq!(parse(&["--node", "a:1", "--node", "b:2"]).unwrap().node.as_deref(), Some("b:2"));
    assert_eq!(parse(&["--reason", "-urgent"]).unwrap().reason.as_deref(), Some("-urgent"));
    assert_eq!(
        parse(&["--reason", "--yes"]).unwrap_err().text(),
        "vike-trader trade halt: --reason requires a value, but the next argument is another flag \
         (--yes)\n"
    );
}

/// The verb NAME is derived from the state it sends, so a message can never say `halt` while
/// sending `Active`, and each help page states what its own verb does.
#[test]
fn the_one_shot_verb_name_follows_the_state_it_sends() {
    assert_eq!(mode_verb(TradingState::Halted), "halt");
    assert_eq!(mode_verb(TradingState::Active), "resume");
    let halt = help_of(&["halt"]);
    assert!(halt.contains("vike-trader trade halt"), "{halt}");
    // The covered-reduce exemption is stated where an operator reads it under pressure: a halt
    // that reads as "I am trapped" gets un-halted, restarting the strategy that caused it.
    assert!(halt.contains("close-all") && halt.contains("flatten"), "{halt}");
    assert!(halt.contains("--node"), "the help lists the flags `clap` reads: {halt}");
    let resume = help_of(&["resume"]);
    assert!(resume.contains("ACTIVE"), "{resume}");
}

/// Only an explicit `y`/`yes` confirms — an empty line, a stray word and whitespace are all NO.
/// One predicate, both readers (the REPL's line editor and the one-shot's plain stdin), so the
/// two surfaces cannot come to disagree about what a confirmation is.
#[test]
fn only_an_explicit_yes_confirms() {
    for yes in ["y", "Y", "yes", "  YES  \n"] {
        assert!(is_yes(yes), "{yes:?}");
    }
    for no in ["", "\n", "n", "no", "halt", "ye", "1"] {
        assert!(!is_yes(no), "{no:?}");
    }
}

#[test]
fn parse_read_verbs_are_not_writes() {
    for line in [
        "orders",
        "orders BTCUSDT",
        "positions",
        "positions binance",
        "equity",
        "snapshot",
        "recent",
        "recent 10",
    ] {
        let v = parse_line(line).unwrap();
        assert!(!v.is_write(), "{line:?} must be a read");
        assert!(v.to_wire_command().is_none(), "{line:?} maps to no wire command");
    }
    assert_eq!(parse_line("orders BTCUSDT").unwrap(), Verb::Orders(Some("BTCUSDT".into())));
    assert_eq!(parse_line("positions binance").unwrap(), Verb::Positions(Some("binance".into())));
    assert_eq!(parse_line("recent 10").unwrap(), Verb::Recent(Some(10)));
    assert_eq!(parse_line("recent").unwrap(), Verb::Recent(None));
    assert!(parse_line("recent notanum").is_err());
    assert!(parse_line("orders a b").is_err());
}

#[test]
fn parse_meta_and_unknown() {
    assert_eq!(parse_line("help").unwrap(), Verb::Help);
    assert_eq!(parse_line("quit").unwrap(), Verb::Quit);
    assert_eq!(parse_line("exit").unwrap(), Verb::Quit);
    assert!(parse_line("").is_err());
    assert!(parse_line("   ").is_err());
    assert!(parse_line("frobnicate").is_err());
}

/// The node's Ack of a cancel, mass-cancel or close-all is the receipt for the COMMAND: its line
/// says so and where the refusal of an order the node does not hold is read.
#[test]
fn a_cancel_mass_cancel_or_close_all_ack_says_it_is_not_the_cancel() {
    for line in ["cancel c-9", "mass-cancel sim", "mass-cancel sim BTCUSDT", "close-all"] {
        let cmd = parse_line(line).unwrap().to_wire_command().unwrap();
        let tail = accepted_tail(&cmd, "orders", "positions");
        assert!(tail.contains("not for the cancel"), "{tail}");
        assert!(tail.contains("OrderCancelRejected"), "{tail}");
        assert!(tail.ends_with("; run `orders` to see whether the order is gone"), "{tail}");
    }
}

/// A submit, modify or flatten says the same of its Ack AFTER its unchanged text, so a script that
/// reads the leading words is untouched; every other command keeps its line exactly.
#[test]
fn an_order_write_ack_says_it_is_only_the_receipt_and_where_the_result_is() {
    let unchanged = "run `orders`/`positions` to observe the result; the node's ControlLimits + \
                     RiskGate are the enforcing gate";
    for line in ["submit sim BTCUSDT buy 1 @100", "modify c-9 --qty 5", "flatten sim BTCUSDT"] {
        let cmd = parse_line(line).unwrap().to_wire_command().unwrap();
        let tail = accepted_tail(&cmd, "orders", "positions");
        assert!(tail.starts_with(unchanged), "{line}: the old words stay first: {tail}");
        assert!(tail.contains("only the receipt for the COMMAND"), "{line}: {tail}");
        assert!(tail.contains("recent events") && tail.contains("`recent`"), "{line}: {tail}");
    }
    for line in ["halt", "resume", "mount sim BTCUSDT 1m --strategy grid.rs", "unmount grid"] {
        let cmd = parse_repl_line(line).unwrap().to_wire_command().unwrap();
        assert_eq!(accepted_tail(&cmd, "orders", "positions"), unchanged, "{line}");
    }
    // The one-shot verbs read the same words under their own command names.
    let cmd = parse_line("submit sim BTCUSDT buy 1 @100").unwrap().to_wire_command().unwrap();
    let tail = accepted_tail(&cmd, "trade order ls", "trade position ls");
    assert!(tail.starts_with("run `trade order ls`/`trade position ls` to observe"), "{tail}");
}

/// Each WRITE verb maps to the correct [`CommandWire`]; each READ verb maps to `None`.
#[test]
fn verb_to_wire_command_mapping() {
    // Submit
    let cmd = parse_line("submit sim BTCUSDT buy 1 @100").unwrap().to_wire_command().unwrap();
    match cmd {
        CommandWire::Submit(o) => {
            assert_eq!(o.symbol, "BTCUSDT");
            assert_eq!(o.side, 1);
            assert_eq!(o.qty, 1.0);
            assert_eq!(o.price, Some(100.0));
        }
        other => panic!("expected Submit, got {other:?}"),
    }
    assert_eq!(
        parse_line("cancel c-9").unwrap().to_wire_command().unwrap(),
        CommandWire::Cancel("c-9".into())
    );
    assert_eq!(
        parse_line("modify c-9 --qty 5").unwrap().to_wire_command().unwrap(),
        CommandWire::Modify {
            order_client_id: "c-9".into(),
            new_qty: Some(5.0),
            new_price: None,
            new_trigger_price: None,
        }
    );
    assert_eq!(
        parse_line("flatten sim BTCUSDT").unwrap().to_wire_command().unwrap(),
        CommandWire::Flatten { venue: "sim".into(), symbol: "BTCUSDT".into(), account: None }
    );
    assert_eq!(
        parse_line("mass-cancel sim").unwrap().to_wire_command().unwrap(),
        CommandWire::MassCancel { venue: Some("sim".into()), symbol: None, account: None }
    );
    assert_eq!(
        parse_line("close-all").unwrap().to_wire_command().unwrap(),
        CommandWire::MarketExit { venue: None, account: None }
    );
    assert_eq!(
        parse_line("halt").unwrap().to_wire_command().unwrap(),
        CommandWire::SetTradingState(TradingState::Halted)
    );
}
