use super::account::columns::{
    arming_consequence, leverage_missing_message, live_leverage_lines, margin_mode_text,
    max_exposure_missing_message, parse_leverage, parse_margin_mode, parse_max_exposure,
    states_posted_leverage, tier_missing_message, tier_unknown_message,
};
use super::*;

/// **MAJOR 1 of the 2026-09-23 task-3/7 review.** The `sim` -> `paper` rename (ruling 7) put
/// `paper` INTO the tier vocabulary (now `vike_model::AccountTier`), and both of `account add`'s tier refusals
/// denied it by name while printing the very roster that now contains it — a five-path sweep
/// of the rename's operator-facing prose that stopped one call site short of its own
/// conclusion. This calls the exact functions production calls, and is derived from the
/// roster rather than a hand-copied word list, so the NEXT tier rename reddens this instead of
/// rotting the way this one did.
///
/// ⚠ Driven over BOTH actions that take `--tier` since stage 5 added `set-tier`, because the
/// messages are now parameterised on the action and an action that named the wrong command
/// would send the operator of `set-tier` to `add`.
#[test]
fn the_tier_refusals_do_not_deny_a_tier_the_roster_contains() {
    let roster = vike_model::AccountTier::legal_words();
    for action in ["add", "set-tier"] {
        // Decision 0156 item 6: no credential write creates an account or chooses its tier, so the
        // whole sentence is pinned — it says no credential write creates one, and it denies no
        // tier the roster holds.
        let missing = format!(
            "`account {action}` needs --tier, one of: {roster}. The tier is what this account \
             TRADES at while it is active: a RUNNING tradehub follows the row within a second and \
             restarts the account at a changed tier (decision 0169). `paper` is a tier too: the \
             paper simulator. The tier is written here and nowhere else — no credential write \
             creates an account or chooses its tier."
        );
        let unknown = format!(
            "unknown tier 'not-a-real-tier'. `account {action} --tier` takes one of: {roster}. \
             `paper` IS one of them — the paper simulator."
        );
        for (msg, exact) in [
            (tier_missing_message(action), missing),
            (tier_unknown_message(action, "not-a-real-tier"), unknown),
        ] {
            assert!(msg.contains(&roster), "must print the real roster: {msg}");
            assert!(
                msg.contains(&format!("account {action}")),
                "the refusal must name the action it came from: {msg}"
            );
            assert_eq!(msg, exact, "a credential write creates no account, and no tier is denied");
        }
    }
}

/// **The claim `account_action_missing`'s doc has always made — *spelled once* — now holds, and
/// this is what holds it.**
///
/// It was false when it was written: `parse`'s second-positional refusal carried a hand copy
/// of the action list and the comment above it called an action *"one of five words"*. Adding
/// `set-tier` is exactly the edit that drifts a copy like that, so both refusals now render
/// [`ACCOUNT_ACTIONS`] and this test fails if either stops — and it is derived from the array
/// rather than from a word list of its own, so the SEVENTH action reddens it instead of
/// rotting it.
///
/// ⚠ **DECLARED BOUND: this holds the LIST against the two REFUSALS and the PARSER, and it
/// does not reach `run_account`'s `match`.** Every arm of that match opens a store and writes,
/// so proving *the dispatcher answers for every listed action* from a unit test would mean
/// building a migrated store here; `crates/vike-trader/tests/cli_verbs/secrets_cli.rs` is where a verb is
/// driven end to end. What is claimed here is exactly what is checked — a listed action parses
/// as an action, and both refusals print the list the array holds.
#[test]
fn the_account_action_list_is_spelled_once() {
    fn parse_of(argv: &[&str]) -> Result<Args, args::Stop> {
        parse_account(argv.iter().map(|s| (*s).to_string()))
    }

    let rendered = ACCOUNT_ACTIONS.join(" | ");
    assert!(rendered.contains("set-tier"), "the array must carry stage 5's action: {rendered}");

    let missing = account_action_missing();
    assert!(missing.contains(&rendered), "the no-action refusal must render the list: {missing}");

    // The parse-site twin — the copy this branch had to remove. A stray positional is what
    // prints it there, and it printed a HAND-WRITTEN list until stage 5.
    let second = parse_of(&["add", "rename"])
        .expect_err("a second positional is a command that has not decided what it asks");
    assert!(second.contains(&rendered), "the parse refusal must render the SAME list: {second}");

    for action in ACCOUNT_ACTIONS {
        let args = parse_of(&[action]).expect("a listed action must parse");
        assert_eq!(args.account_action.as_deref(), Some(action));
    }
}

/// **`account set-symbol` takes ONE second positional, its SYMBOL, and no other action takes one**;
/// `none` clears it, a token the store's floor refuses is refused without being quoted.
#[test]
fn set_symbol_takes_its_symbol_as_the_second_positional_and_nothing_else_does() {
    fn parse_of(argv: &[&str]) -> Result<Args, args::Stop> {
        parse_account(argv.iter().map(|s| (*s).to_string()))
    }
    let args = parse_of(&["set-symbol", "--id", "19", "BTCUSD"]).expect("it parses");
    assert_eq!(args.account_action.as_deref(), Some("set-symbol"));
    assert_eq!(args.account_symbol.as_deref(), Some("BTCUSD"));
    assert_eq!(args.account_id, Some(19));
    assert!(parse_of(&["set-symbol", "BTCUSD", "ETHUSD"]).is_err(), "one symbol");
    assert!(parse_of(&["set-leverage", "BTCUSD"]).is_err(), "only set-symbol takes it");

    assert_eq!(super::account::parse_symbol(" NONE "), Ok(None));
    assert_eq!(super::account::parse_symbol("BTCUSD"), Ok(Some("BTCUSD".to_string())));
    let refused = super::account::parse_symbol("BTC SECRETISH").expect_err("two tokens");
    assert!(!refused.contains("SECRETISH") && refused.contains("Nothing was written"), "{refused}");
}

/// **`account set-fact` takes TWO positionals, its FACT and its VALUE, and no other action takes them**; a lone
/// dash is a value (IG's undated expiry, the runbook's `fallback_symbol_expiry -`).
#[test]
fn set_fact_takes_its_fact_and_value_and_nothing_else_does() {
    fn parse_of(argv: &[&str]) -> Result<Args, args::Stop> {
        parse_account(argv.iter().map(|s| (*s).to_string()))
    }
    let args =
        parse_of(&["set-fact", "--id", "19", "lane_twin_symbol", "BTCUSDT.P"]).expect("it parses");
    assert_eq!(args.account_action.as_deref(), Some("set-fact"));
    assert_eq!(
        (args.account_fact.as_deref(), args.account_fact_value.as_deref()),
        (Some("lane_twin_symbol"), Some("BTCUSDT.P"))
    );
    assert_eq!((args.account_symbol, args.account_id), (None, Some(19)));
    let dash = parse_of(&["set-fact", "--id", "3", "fallback_symbol_expiry", "-"])
        .expect("a dash is a value");
    assert_eq!(dash.account_fact_value.as_deref(), Some("-"));
    assert!(parse_of(&["set-fact", "a", "b", "c"]).is_err(), "two, not three");
    assert!(
        parse_of(&["set-symbol", "BTCUSD", "lane_twin_symbol"]).is_err(),
        "set-symbol takes one"
    );
    assert!(parse_of(&["set-tier", "lane_twin_symbol", "X"]).is_err(), "only set-fact takes them");
}

/// **A user name is stored byte for byte** (decision 0290): every roster venue's account symbol, written as its kept
/// row's user name, passes `set-symbol`'s door unchanged, on the unlabelled row too; polymarket's account-wide engine
/// states none.
#[test]
fn every_runbook_symbol_is_stored_as_written() {
    use super::account::columns::stated_symbol;
    use vike_model::AccountTier::Demo;
    use vike_model::{
        Asset, Contract, ContractEquity, ContractFx, ContractPerp, Instrument, Margining, Venue,
    };
    let perp = |settle: &str, margining| {
        Contract::Perp(ContractPerp {
            margining,
            settle: Asset::from_word(settle).expect("a settle word"),
            value_currency: None,
            funding_interval_ms: None,
            settling_ms: None,
        })
    };
    let fx = || Contract::Fx(ContractFx::default());
    let equity = || Contract::Equity(ContractEquity::default());
    let row = Instrument::new;
    // Each venue's kept row, keyed as its list keys it, and the user name an account states for it.
    let table = [
        (row(Venue::Binance, "BTCUSDT", "BTC", "USDT", Contract::CryptoSpot), "BTCUSDT"),
        (
            row(Venue::Bybit, "BTCUSDT.P", "BTC", "USDT", perp("USDT", Margining::Linear)),
            "BTCUSDT.P",
        ),
        (
            row(Venue::Okx, "BTC-USDT-SWAP", "BTC", "USDT", perp("USDT", Margining::Linear)),
            "BTCUSDT.P",
        ),
        (
            row(Venue::Deribit, "BTC-PERPETUAL", "BTC", "USD", perp("BTC", Margining::Inverse)),
            "BTCUSD.P",
        ),
        (
            row(Venue::Hyperliquid, "BTC", "BTC", "USDC", perp("USDC", Margining::Linear)),
            "BTCUSDC.P",
        ),
        (
            row(Venue::Aster, "BTCUSDT.P", "BTC", "USDT", perp("USDT", Margining::Linear)),
            "BTCUSDT.P",
        ),
        (row(Venue::Alpaca, "AAPL", "AAPL", "USD", equity()), "AAPL"),
        (row(Venue::Ctrader, "EURUSD", "EUR", "USD", fx()), "EURUSD"),
        (row(Venue::Ig, "CS.D.EURUSD.MINI.IP", "EUR", "USD", fx()), "EURUSD"),
        (row(Venue::Oanda, "EUR_USD", "EUR", "USD", fx()), "EURUSD"),
        (row(Venue::Ibkr, "AAPL.SMART.USD", "AAPL", "USD", equity()), "AAPL"),
        (row(Venue::Fxcm, "EUR/USD", "EUR", "USD", fx()), "EURUSD"),
        (row(Venue::Dukascopy, "EUR/USD", "EUR", "USD", fx()), "EURUSD"),
    ];
    // named as the datahub's write stores them (`vike_catalog::spelled`)
    let kept = vike_catalog::spelled(table.iter().map(|(row, _)| row.clone()).collect());
    for (kept_row, symbol) in &table {
        let account = vike_secrets::account_row(1, kept_row.venue.word(), Demo, None, true);
        assert_eq!(
            stated_symbol(&account, symbol, &kept),
            Ok(symbol.to_string()),
            "{}",
            kept_row.venue
        );
    }
    assert_eq!(
        table.len() + 1,
        vike_model::VENUES.len(),
        "every roster venue but polymarket has a row"
    );
    let polymarket = vike_secrets::account_row(1, "polymarket", Demo, None, true);
    let why = stated_symbol(&polymarket, "1234567890123456789012", &[]).expect_err("account-wide");
    assert!(why.contains("account-wide"), "{why}");
}

/// **`--max-exposure` reads exactly what the column's CHECK admits, plus the word `none`.**
/// `none` clears (any case); a finite figure `> 0` is kept; zero, a negative, `NaN`, an infinity,
/// an empty token and a word are refused — and the refusal names `none` so the operator can see
/// how to clear one on purpose.
#[test]
fn the_max_exposure_flag_reads_a_positive_figure_or_none_and_nothing_else() {
    for word in ["none", "NONE", " None "] {
        assert_eq!(parse_max_exposure(word), Ok(None), "{word:?} clears the ceiling");
    }
    let five_k = parse_max_exposure("5000").expect("a positive figure is accepted");
    assert_eq!(five_k.map(vike_secrets::AccountRowMaxExposure::get), Some(5000.0));
    for bad in ["0", "-1", "NaN", "inf", "", "lots"] {
        let e = parse_max_exposure(bad).expect_err(bad);
        assert!(e.contains("`none`"), "the refusal must say how to clear one: {e}");
        assert!(e.contains("Nothing was written"), "{e}");
    }
    assert!(max_exposure_missing_message().contains("`none`"));
}

/// **`--leverage` reads exactly what the column's CHECK admits (1 to 1000), plus the word `none`**
/// (decision 0181): a blank token never clears, and every refusal says nothing was written.
#[test]
fn the_leverage_flag_reads_a_figure_from_one_to_a_thousand_or_none_and_nothing_else() {
    for word in ["none", "NONE", " None "] {
        assert_eq!(parse_leverage(word), Ok(None), "{word:?} clears the leverage");
    }
    for (word, figure) in [("1", 1.0), ("10", 10.0), (" 2.5 ", 2.5), ("1000", 1000.0)] {
        let parsed = parse_leverage(word).expect(word);
        assert_eq!(parsed.map(vike_secrets::AccountLeverage::get), Some(figure), "{word:?}");
    }
    for bad in ["0", "0.5", "-1", "1000.5", "NaN", "inf", "", "lots"] {
        let e = parse_leverage(bad).expect_err(bad);
        assert!(e.contains("`none`") && e.contains("Nothing was written"), "{e}");
    }
    assert!(leverage_missing_message().contains("`none`"));
}

/// **`--margin-mode` reads `Cash`, `Cross` and `none` and nothing else** (decision 0338; the type's one spelling,
/// owner 2026-12-21): `Isolated` in any case and an unknown word, a lower-case `cash` included, are refused by
/// their ids, the unknown word never quoted back; a blank token never clears; the flag parses on
/// `set-margin-mode` and is refused on any other `secrets` verb by id.
#[test]
fn the_margin_mode_flag_reads_cash_cross_or_none_and_refuses_isolated_by_id() {
    use crate::refusals::{RefusalCliAccountPlane, RefusalCliAccountPlaneId};
    use vike_model::MarginMode;
    for word in ["none", "NONE", " None "] {
        assert_eq!(parse_margin_mode(word), Ok(None), "{word:?} clears it");
    }
    for (word, mode) in
        [("Cash", MarginMode::Cash), (" Cash ", MarginMode::Cash), ("Cross", MarginMode::Cross)]
    {
        assert_eq!(parse_margin_mode(word), Ok(Some(mode)), "{word:?}");
    }
    for word in ["Isolated", "isolated", "ISOLATED"] {
        let refused = parse_margin_mode(word).expect_err(word);
        assert_eq!(refused.id(), RefusalCliAccountPlaneId::MarginModeIsolated, "{word:?}");
    }
    for bad in ["", "cash", "CASH", "cross", "margin", "SECRETISH", "portfolio"] {
        let refused = parse_margin_mode(bad).expect_err(bad);
        assert_eq!(refused, RefusalCliAccountPlane::MarginModeUnknown, "{bad:?}");
        let words = refused.rendered();
        assert!(!words.contains("SECRETISH") && words.contains("Nothing was written"), "{words}");
        assert!(words.contains("cli.account.margin_mode.unknown"), "the id is shown: {words}");
    }
    assert_eq!(margin_mode_text(None), "none");
    assert_eq!(margin_mode_text(Some(MarginMode::Cash)), "Cash");
    assert_eq!(margin_mode_text(Some(MarginMode::Cross)), "Cross");

    fn parse_of(argv: &[&str]) -> Result<Args, args::Stop> {
        parse_account(argv.iter().map(|s| (*s).to_string()))
    }
    let args =
        parse_of(&["set-margin-mode", "--id", "7", "--margin-mode", "Cash"]).expect("parses");
    assert_eq!(args.account_action.as_deref(), Some("set-margin-mode"));
    assert_eq!(args.margin_mode.as_deref(), Some("Cash"));
    assert!(parse_of(&["set-margin-mode", "Cash"]).is_err(), "the mode is a flag, not a word");
    let elsewhere = parse(["ls", "--margin-mode", "Cash"].iter().map(|s| (*s).to_string()))
        .expect_err("no `secrets` verb takes it");
    assert!(elsewhere.contains("cli.account.margin_mode.other_action"), "{elsewhere}");
}

/// **The lifecycle replies say the TRUTH about arming**: a running tradehub starts a non-paper
/// active row within a second, `live` is called real money, the two-active-tiers stop is named, and the
/// deactivate verb is the way out. A `paper` row is said to arm nothing real. None of them may
/// point at the deleted per-venue ceiling.
#[test]
fn the_arming_consequence_names_the_tier_the_conflict_and_the_way_out() {
    let live = arming_consequence("binance", vike_model::AccountTier::Live, "7");
    assert!(live.contains("ARMS") && live.contains("REAL MONEY"), "{live}");
    assert!(live.contains("NEITHER"), "the TierConflict stop must be named: {live}");
    assert!(live.contains("account deactivate --id 7"), "{live}");
    assert!(live.contains("within a second") && !live.contains("next restart"), "{live}");
    let demo = arming_consequence("bybit", vike_model::AccountTier::Demo, "N");
    assert!(demo.contains("ARMS") && !demo.contains("REAL MONEY"), "{demo}");
    let paper = arming_consequence("okx", vike_model::AccountTier::Paper, "3");
    assert!(paper.contains("paper simulator") && !paper.contains("ARMS"), "{paper}");
    assert!(
        !live.contains("ANY label"),
        "an account-scoped venue keeps the per-label rule: {live}"
    );
}

/// **A `live` row that states a leverage on a venue that POSTS it is said to write the REAL account** (review
/// r2, finding 3): `activate` and `set-leverage` print these lines for such a row, and `set-tier` prints
/// that the move CLEARS the figure (the store's rule, `AccountEdit::SetTier`). Below `live` there is nothing
/// to say; a default binance row also says it STARTS a second real-money engine; a labelled one and a venue
/// without a lane twin do not; and only a venue that POSTS the figure counts as stating one that matters.
#[test]
fn a_live_row_that_states_a_posted_leverage_is_said_to_write_the_real_account() {
    use vike_model::AccountTier::{Demo, Live};
    assert!(live_leverage_lines("binance", true, Demo).is_empty(), "nothing real below live");
    let default = live_leverage_lines("binance", true, Live);
    assert_eq!(default.len(), 2, "{default:?}");
    assert!(default[0].contains("REAL (mainnet) binance account"), "{}", default[0]);
    assert!(
        default[1].contains("binance#PERP")
            && default[1].contains("`lane_twin_symbol`")
            && default[1].contains("share this account's exposure ceiling"),
        "{}",
        default[1]
    );
    // A labelled live row and a venue closed at live say the figure is IGNORED, never "written to the real account".
    for (venue, label_is_none) in [("binance", false), ("bybit", true), ("okx", false)] {
        let lines = live_leverage_lines(venue, label_is_none, Live);
        assert_eq!(lines.len(), 1, "{venue}: {lines:?}");
        assert!(
            lines[0].contains("IGNORED") && !lines[0].contains("REAL (mainnet)"),
            "{venue}: {}",
            lines[0]
        );
    }

    let row = |venue: &str, figure: f64| vike_secrets::AccountRow {
        id: 7,
        venue: venue.to_string(),
        tier: Live,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: vike_secrets::AccountLeverage::new(figure),
        symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    };
    assert!(states_posted_leverage(&row("binance", 5.0)));
    assert!(!states_posted_leverage(&row("binance", 0.0)), "0 is no figure: nothing stated");
    assert!(!states_posted_leverage(&row("hyperliquid", 5.0)), "capped, not posted");
}

/// **The ibkr scope is named at the write** (decision 0140, item 1): one session per box, so an
/// ACTIVE ibkr row at another tier under ANY label holds every ibkr account NOT RUNNING. The write
/// is still not refused — the sentence is the whole of it.
#[test]
fn the_arming_consequence_names_the_ibkr_scope() {
    for tier in [vike_model::AccountTier::Demo, vike_model::AccountTier::Live] {
        let msg = arming_consequence("ibkr", tier, "4");
        assert!(msg.contains("ARMS") && msg.contains("account deactivate --id 4"), "{msg}");
        assert!(
            msg.contains(
                "another ACTIVE ibkr row at another tier, under ANY label, holds every \
                          ibkr account NOT RUNNING"
            ),
            "{msg}"
        );
        let money = if tier == vike_model::AccountTier::Live { " — REAL MONEY" } else { "" };
        assert_eq!(
            msg,
            format!(
                "⚠ this ARMS the account: an ACTIVE ibkr row at tier `{tier}` trades {tier} with \
                 its own credentials{money}. ibkr rides ONE session per box: another ACTIVE ibkr \
                 row at another tier, under ANY label, holds every ibkr account NOT RUNNING until \
                 one is deactivated. A RUNNING tradehub starts it within a second, on any venue, \
                 with no restart (decision 0169); if it refuses the start, `vike-trader trade account \
                 restart` asks again. To keep it from running: `vike-trader account deactivate --id 4`."
            ),
            "the venue-scoped rule, not the per-label one"
        );
    }
}

/// **The venue's own word for our `demo` rides beside the tier where the operator picks it**
/// (decision 0156 item 8): `demo (ibkr: paper account)`, from `vike_venues::venue_demo_word`. Only
/// `demo` carries it — `paper` is vike's simulator and `live` is mainnet on every venue — and a
/// venue with no demo environment (polymarket) prints the tier alone.
#[test]
fn the_tier_carries_the_venues_own_word_for_demo() {
    use super::account::columns::tier_with_venue_word;
    use vike_model::AccountTier::{Demo, Live, Paper};
    assert_eq!(tier_with_venue_word("ibkr", Demo), "demo (ibkr: paper account)");
    assert_eq!(tier_with_venue_word("hyperliquid", Demo), "demo (hyperliquid: testnet)");
    assert_eq!(tier_with_venue_word("oanda", Demo), "demo (oanda: practice)");
    assert_eq!(tier_with_venue_word("ibkr", Paper), "paper");
    assert_eq!(tier_with_venue_word("ibkr", Live), "live");
    assert_eq!(tier_with_venue_word("polymarket", Demo), "demo", "no demo of its own");
    for venue in vike_model::VENUES {
        let shown = tier_with_venue_word(venue, Demo);
        assert!(shown.starts_with("demo"), "the tier's own word stays first: {shown}");
    }
}

/// **`--tier paper` on a venue whose own word for our `demo` says "paper" is WARNED, not refused**
/// (decision 0156 item 8): our `paper` is the local simulator, and the venue's paper account is
/// `--tier demo`. Derived from the table, so every such venue is covered, not a hand list.
#[test]
fn paper_on_a_venue_that_calls_its_demo_paper_is_warned() {
    use super::account::columns::paper_tier_warning;
    use vike_model::AccountTier::{Demo, Live, Paper};
    let ibkr = paper_tier_warning("ibkr", Paper).expect("ibkr calls its demo a paper account");
    assert!(ibkr.contains("LOCAL simulator") && ibkr.contains("--tier demo"), "{ibkr}");
    assert!(ibkr.contains("\"paper account\""), "names the venue's own word: {ibkr}");
    for venue in vike_model::VENUES {
        let says_paper = vike_venues::venue_demo_word(venue).is_some_and(|w| w.contains("paper"));
        assert_eq!(paper_tier_warning(venue, Paper).is_some(), says_paper, "{venue}");
        assert!(paper_tier_warning(venue, Demo).is_none(), "{venue}: only `paper` is warned");
        assert!(paper_tier_warning(venue, Live).is_none(), "{venue}: only `paper` is warned");
    }
    assert!(paper_tier_warning("binance", Paper).is_none(), "binance's demo is not 'paper'");
}
