//! `ls` and the write verbs' own parsers: submit, cancel, modify, mass-cancel and the wrapper flags.

use super::*;

// The bare group, help, an unknown verb and `ls --help` are the grammar the three verb groups
// share, tested once over all three: `crates/vike-trader/src/cmd/trade/tests/reason_and_help.rs`'s
// `VERB_GROUPS`.

#[test]
fn ls_requires_a_node() {
    let e = ls(&[]).unwrap_err();
    assert!(e.contains("--node"), "{e}");
}

#[test]
fn ls_parses_a_leading_book_selector_and_the_flags() {
    let a = ls(&["binance", "--symbol", "BTCUSDT", "--node", "n:1", "--json"])
        .expect("a valid ls line parses");
    assert_eq!(a.node, "n:1");
    assert_eq!(a.symbol.as_deref(), Some("BTCUSDT"));
    assert!(a.json);
    assert_eq!(a.book.expect("a book was given").venue, "binance");
}

#[test]
fn ls_with_no_positional_names_no_book() {
    let a = ls(&["--node", "n:1"]).expect("a bare ls parses");
    assert!(a.book.is_none());
}

// ---- the WRITE verbs' own parsers (task 7) -------------------------------------------------

#[test]
fn submit_parses_the_book_first_then_the_instrument() {
    // A BARE venue, deliberately — this test is about positional ORDER (book, then symbol,
    // side, qty, order type), not about the account label, and a labelled book now refuses
    // (see `submit_refuses_a_labelled_book_the_node_cannot_route`).
    let v = parse_submit_args(&["binance", "BTCUSDT", "buy", "0.01", "@market"]).unwrap();
    match v {
        Verb::Submit(o) => {
            assert_eq!(o.venue, "binance");
            assert_eq!(o.symbol, "BTCUSDT");
            assert_eq!(o.side, 1);
            assert_eq!(o.qty, 0.01);
            assert_eq!(o.order_type, "market");
        }
        other => panic!("expected a Submit, got {other:?}"),
    }
}

#[test]
fn a_price_token_makes_it_a_limit() {
    let v = parse_submit_args(&["binance", "BTCUSDT", "buy", "0.01", "@61000"]).unwrap();
    match v {
        Verb::Submit(o) => {
            assert_eq!(o.order_type, "limit");
            assert_eq!(o.price, Some(61_000.0));
        }
        other => panic!("expected a Submit, got {other:?}"),
    }
}

/// The parser leaves the order client id empty, as the REPL's does; `oneshot::execute_write` mints it with the CLI's
/// letter BEFORE the preview, off the node's frame when one was read, so the id shown is the id sent.
#[test]
fn the_order_client_id_is_minted_before_the_preview_so_the_id_shown_is_the_id_sent() {
    let v = parse_submit_args(&["binance", "BTCUSDT", "buy", "0.01", "@market"]).unwrap();
    let cmd = v.to_wire_command().expect("a write");
    assert!(matches!(&cmd, CommandWire::Submit(o) if o.order_client_id.is_empty()), "{cmd:?}");
    let mut minter =
        verbs::order_client_id_minter(vike_model::orders::client_id::OrderClientIdSource::Cli);
    match verbs::fill_order_client_id(cmd, &mut minter, None, |_| true) {
        CommandWire::Submit(o) => assert!(
            o.order_client_id.starts_with('C')
                && vike_model::is_valid_crypto_order_client_id(&o.order_client_id),
            "a node REFUSES a remote Submit with an empty order_client_id: {:?}",
            o.order_client_id
        ),
        other => panic!("expected a Submit, got {other:?}"),
    }
}

#[test]
fn a_missing_book_is_a_usage_error_naming_the_forms() {
    let e = parse_submit_args(&["BTCUSDT", "buy", "0.01"]).expect_err("the book is required");
    assert!(e.message.contains(vike_model::accounts::account_keys::BOOK_FORMS));
}

/// ⚠ **This test has now flipped THREE times, and this flip follows the node rather than a
/// belief about it.** Task 7 replaced an earlier refusal test with one of THIS name, on the
/// strength of the wire field and the advertised capability — both true, and both one layer
/// short of the node, whose `lower_command` built a `vike_model::OrderRequest` with no
/// `account` field. The account-routing critical fix then flipped it back to
/// `submit_refuses_a_labelled_book_the_node_cannot_route`, pinning a local refusal
/// (`crate::cmd::trade::selector`'s `refuse_an_unroutable_account`) that named that missing field
/// as the cause.
///
/// Stage 5 of `docs/superpowers/specs/2026-09-22-the-order-payload-names-its-account-design.md`
/// DELETED that refusal, because the node half it waited on is on `main` and this branch now
/// carries it: `OrderRequest` has an `account`, `crates/vike-tradehub/src/server/control/lowering.rs`'s
/// `lower_command` reads it back, routing resolves it to the engine it names, and an account the
/// node does not hold is refused at the node's edge before the Ack. So the parser's job is to
/// PASS the label through unaltered — which is what this pins — and the refusal of an unheld
/// account is pinned over a real node (the one order gate refuses it on the client once the frame shows
/// the node's accounts, the node's edge behind it) by
/// `crates/vike-trader/tests/shipped_cli/trade_plane_cli/writes.rs`'s
/// `a_labelled_submit_for_an_unheld_account_is_refused_by_the_one_order_gate`.
#[test]
fn a_labelled_book_threads_its_account_onto_the_wire() {
    let v = parse_submit_args(&["binance/ALT", "BTCUSDT", "buy", "0.01", "@market"])
        .expect("a labelled book is no longer refused locally");
    match v {
        Verb::Submit(o) => {
            assert_eq!(o.venue, "binance");
            assert_eq!(
                o.account.as_deref(),
                Some("ALT"),
                "the label must reach the wire exactly as named — the node routes on it"
            );
        }
        other => panic!("expected a Submit, got {other:?}"),
    }
}

/// **A bare venue and `<venue>/DEFAULT` are different words on a write** (decision 0254): the wire's three
/// states ([`OrderRequestWire::account`]) carry the difference. The bare one names no account, which the
/// node's door takes only where the venue has one; `/DEFAULT` names the unlabelled account.
#[test]
fn a_bare_venue_names_no_account_and_default_names_the_unlabelled_one() {
    let account = |book: &str| match parse_submit_args(&[book, "BTCUSDT", "buy", "0.01", "@market"])
    {
        Ok(Verb::Submit(o)) => o.account,
        other => panic!("expected a Submit, got {other:?}"),
    };
    assert_eq!(account("binance"), None);
    assert_eq!(account("binance/DEFAULT").as_deref(), Some("DEFAULT"));
    assert_eq!(account("binance/ALT").as_deref(), Some("ALT"));
}

#[test]
fn submit_reduce_only_and_pinned_order_client_id_survive_the_book_first_grammar() {
    let v = parse_submit_args(&[
        "okx",
        "BTC-USDT",
        "sell",
        "2",
        "@100",
        "--reduce-only",
        "--order-client-id",
        "MYID001",
    ])
    .unwrap();
    match v {
        Verb::Submit(o) => {
            assert!(o.reduce_only);
            assert_eq!(o.order_client_id, "MYID001");
            assert_eq!(o.side, -1);
        }
        other => panic!("expected a Submit, got {other:?}"),
    }
}

/// The one-shot verb's half of "a PARSE refusal is for an order with NO size, never for a big one": a
/// sizeable submit over EVERY cap still parses, and the preview's guardrail says OVER LIMIT about it
/// (the write then refuses the notional breach: `vike_client::order_gate::judge`). (The parse refusal
/// side — the same classes the REPL and the MCP tool refuse, on the usage rung — is `crate::cmd::trade`'s
/// `the_repl_and_the_one_shot_verb_refuse_the_same_unsizeable_orders`, which drives
/// three parsers off one table.)
#[test]
fn a_sizeable_over_limit_submit_still_parses_and_is_flagged() {
    let capabilities =
        verbs::GuardrailCapabilities { max_qty: Some(1.0), max_notional: Some(10.0) };
    for argv in [
        vec!["binance", "BTCUSDT", "buy", "5", "@100"], // over the qty cap AND the notional cap
        vec!["binance", "BTCUSDT", "buy", "5", "@market"], // a market order: over the qty cap only
        vec!["binance/ALT", "BTCUSDT", "sell", "1e3", "@1e6", "--reduce-only"], // huge but FINITE
    ] {
        let verb = parse_submit_args(&argv)
            .unwrap_or_else(|e| panic!("{argv:?} must still parse: {}", e.message));
        let cmd = verb.to_wire_command().expect("a submit is a write");
        let advisory =
            verbs::guardrail_check(&cmd, capabilities, Ok(Default::default()), false).line();
        assert!(advisory.contains("OVER LIMIT"), "{argv:?} parses and is flagged: {advisory}");
    }
}

#[test]
fn cancel_takes_exactly_one_order_client_id_and_no_book() {
    let v = parse_cancel_args(&["c-1"]).unwrap();
    assert_eq!(v, Verb::Cancel("c-1".to_string()));
    assert!(parse_cancel_args(&[]).is_err());
    assert!(parse_cancel_args(&["c-1", "extra"]).is_err());
}

#[test]
fn modify_requires_at_least_one_change() {
    let e = parse_modify_args(&["c-1"]).expect_err("nothing to change is an error");
    // the one builder's refusal, the MCP tool's too (`vike_client::verbs::modify_of`)
    assert_eq!(
        e.message,
        "modify: error [order.modify.nothing_to_change]: nothing to change: a modify names a new \
         qty, a new price or a new trigger price, at least one"
    );
    assert_eq!(e.exit, Exit::Usage);
    let v = parse_modify_args(&["c-1", "--qty", "2"]).unwrap();
    assert_eq!(
        v,
        Verb::Modify {
            order_client_id: "c-1".to_string(),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        }
    );
}

/// `modify C --qty 5 --price 1e999` parsed as inf, previewed `price=inf`, and the JSON frame sent `null`, so
/// the node changed only the qty. A number that is not finite is a usage error; a zero is the node's to judge.
#[test]
fn a_modify_number_that_is_not_finite_is_refused() {
    for (flag, raw, what) in [
        ("--price", "1e999", "price"),
        ("--price", "inf", "price"),
        ("--price", "nan", "price"),
        ("--qty", "1e999", "qty"),
        ("--qty", "inf", "qty"),
        ("--qty", "nan", "qty"),
    ] {
        let e = parse_modify_args(&["C", flag, raw]).expect_err(raw);
        assert_eq!(e.exit, Exit::Usage, "{flag} {raw}");
        assert_eq!(e.message, format!("modify: {what} must be a finite number, got {raw:?}"));
    }
    assert_eq!(
        parse_modify_args(&["C", "--qty", "0", "--price", "1e300"]).unwrap(),
        Verb::Modify {
            order_client_id: "C".into(),
            new_qty: Some(0.0),
            new_price: Some(1e300),
            new_trigger_price: None,
        }
    );
}

/// `modify C --qty 5 --reason why --price 100` changed only the qty: `--reason` takes the rest of the
/// line. The swallowed flag is refused and named; before `--reason`, and as a word that is no flag of
/// this verb, nothing changes.
#[test]
fn a_modify_flag_after_reason_is_refused_not_swallowed() {
    for (argv, flag) in [
        (vec!["C", "--qty", "5", "--reason", "why", "--price", "100"], "--price"),
        (vec!["C", "--price", "100", "--reason", "why", "--qty=5"], "--qty"),
    ] {
        let e = parse_modify_args(&argv).expect_err("a swallowed flag is refused");
        assert_eq!(e.exit, Exit::Usage, "{argv:?}");
        assert!(
            e.message.contains(&format!("Put `{flag}` BEFORE --reason")),
            "{argv:?}: {}",
            e.message
        );
    }
    let v = parse_modify_args(&["C", "--qty", "5", "--price", "100", "--reason", "why", "--tp"]);
    assert_eq!(
        v.unwrap(),
        Verb::Modify {
            order_client_id: "C".into(),
            new_qty: Some(5.0),
            new_price: Some(100.0),
            new_trigger_price: None,
        }
    );
}

#[test]
fn mass_cancel_book_is_optional_and_a_bare_venue_names_no_account() {
    let v = parse_mass_cancel_args(&[]).unwrap();
    assert_eq!(v, Verb::MassCancel { venue: None, symbol: None, account: None });

    let v = parse_mass_cancel_args(&["binance", "BTCUSDT"]).unwrap();
    assert_eq!(
        v,
        Verb::MassCancel {
            venue: Some("binance".to_string()),
            symbol: Some("BTCUSDT".to_string()),
            account: None
        }
    );
    let v = parse_mass_cancel_args(&["binance/DEFAULT"]).unwrap();
    assert_eq!(
        v,
        Verb::MassCancel {
            venue: Some("binance".to_string()),
            symbol: None,
            account: Some("DEFAULT".to_string())
        }
    );
}

/// A labelled book on `mass-cancel` is no longer refused HERE — this replaces
/// `mass_cancel_refuses_a_labelled_book_the_node_cannot_route`, which pinned the local refusal
/// stage 5 deleted (see this module's doc). The parser now passes the label through, and what
/// keeps it off a node that would drop it is the CLIENT's capability gate:
/// `crates/vike-tradehub-client/src/tradehub_control.rs`'s `required_feature` answers
/// `FEATURE_ACCOUNT_SCOPED_REDUCE` for a `MassCancel` naming an account, which no node
/// advertises until it can confine the cancel to that account. That refusal is pinned over a
/// scripted node by `crates/vike-trader/tests/shipped_cli/trade_plane_cli/writes.rs`'s
/// `a_labelled_reducing_verb_to_a_released_node_that_drops_the_account_is_refused_client_side`. Naming NO
/// book at all (the first case above) is untouched — no account, so no gate sees one.
#[test]
fn mass_cancel_threads_a_labelled_book_onto_the_wire() {
    let v = parse_mass_cancel_args(&["binance/ALT"])
        .expect("a labelled book is no longer refused locally");
    assert_eq!(
        v,
        Verb::MassCancel {
            venue: Some("binance".to_string()),
            symbol: None,
            account: Some("ALT".to_string())
        }
    );
}

/// `--help` must not promise what the client gate refuses. `mass-cancel`'s help and its roster row
/// in the group's help offered a book as an ordinary narrowing ("optionally scoped to one book"),
/// while ANY named account on a risk-reducing verb — the bare venue's positive `DEFAULT`
/// included — needs a node advertising `account-scoped-reduce` and is refused client-side,
/// before anything is sent, against one that does not. Pinned so the omission cannot grow back.
#[test]
fn mass_cancel_help_names_the_capability_a_book_needs() {
    let text = help_of(&["order", "mass-cancel"]);
    assert!(text.contains("account-scoped-reduce"), "{text}");
    assert!(text.contains("DEFAULT"), "a bare venue names its DEFAULT account\n{text}");
    let group = help_of(&["order"]);
    assert!(group.contains("account-scoped-reduce"), "the roster row names it too: {group}");
}

/// The wrapper flags are read ANYWHERE among the tokens, in both spellings, and `--reason`
/// swallows the rest of the argv (a flag included) as its rationale — the contract the old
/// hand-written wrapper walk had, now `clap`'s.
#[test]
fn the_wrapper_flags_sit_anywhere_and_reason_swallows_the_rest() {
    let OrderVerb::Submit(c) = parsed(&[
        "submit", "binance", "--node", "n:1", "BTCUSDT", "buy", "--yes", "1", "@100", "--reason",
        "scale", "in", "--json",
    ])
    .expect("a submit with flags between its positionals reads") else {
        panic!("expected a submit");
    };
    assert_eq!(c.tokens, ["binance", "BTCUSDT", "buy", "1", "@100"]);
    assert_eq!(c.wrap.node.as_deref(), Some("n:1"));
    assert!(c.wrap.yes);
    assert!(!c.wrap.json, "a --json after --reason is part of the rationale");
    assert_eq!(c.wrap.reason().as_deref(), Some("scale in --json"));
}

/// A repeated `--node` is last-wins, `-y`/`--yes` may repeat, and `--order-client-id=ID`, `--node=ADDR` and a
/// `--reason` beginning with a single dash are all read — each an argv an operator already types.
#[test]
fn repeats_and_inline_spellings_are_read() {
    let OrderVerb::Submit(c) = parsed(&[
        "submit",
        "binance",
        "BTCUSDT",
        "buy",
        "1",
        "--node",
        "a:1",
        "--node=b:2",
        "-y",
        "--yes",
        "--order-client-id=abc123",
        "--reason",
        "-urgent",
    ])
    .expect("the spellings read") else {
        panic!("expected a submit");
    };
    assert_eq!(c.wrap.node.as_deref(), Some("b:2"), "the last --node wins");
    assert!(c.wrap.yes);
    assert_eq!(c.order_client_id.as_deref(), Some("abc123"));
    assert_eq!(c.wrap.reason().as_deref(), Some("-urgent"));
}

/// An unknown flag is refused by name (it used to fall through as a positional and fail the count),
/// and the `@price` token may sit anywhere among the positionals.
#[test]
fn an_unknown_flag_is_refused_and_the_price_token_floats() {
    let e = parse_submit_args(&["binance", "BTCUSDT", "buy", "1", "--bogus"]).unwrap_err();
    assert!(e.message.contains("--bogus"), "{}", e.message);
    let v = parse_submit_args(&["binance", "BTCUSDT", "@100", "buy", "1"]).unwrap();
    match v {
        Verb::Submit(o) => assert_eq!(o.price, Some(100.0)),
        other => panic!("expected a Submit, got {other:?}"),
    }
}
