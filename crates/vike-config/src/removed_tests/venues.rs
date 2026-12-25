//! The venue variables decision 0095 retired: the mainnet switches, the Polymarket rows and the
//! venue lines' grammar, an empty value that used to MEAN something, and the venue toggles.

use super::*;

/// Decisions 0095 and 0119: each retired switch refuses, says the account's own tier is the
/// network now, and names the account verb that goes live ON PURPOSE — never a settings key, since
/// no `config set` line arms an account any more.
#[test]
fn a_retired_mainnet_switch_refuses_naming_the_account_tier() {
    for venue in ["binance", "bybit", "okx", "hyperliquid"] {
        let var = format!("{}_MAINNET", venue.to_ascii_uppercase());
        let err = refuse_removed_env(&env(&[(&var, "1")])).unwrap_err();
        assert!(err.contains(&var) && err.contains("NO LONGER READ"), "{err}");
        assert!(err.contains("decision 0119"), "{err}");
        assert!(err.contains("MAINNET on purpose"), "{err}");
        assert!(
            err.contains(
                "set the account's tier: vike-trader account set-tier --id <N> --tier live"
            ),
            "{err}"
        );
        assert!(err.contains(&format!("then unset {var}")), "{err}");
        // The whole refusal: no settings key arms an account, and a dropped row echoes nothing.
        assert_eq!(
            err,
            format!(
                "{var} is set, but {var} is NO LONGER READ — removed in decision 0119 (the \
                 account's tier is the network), because an account's own tier chooses its \
                 network now — a `live` account trades MAINNET with the venue's LIVE keys, a \
                 `demo` account the demo network. To trade MAINNET on purpose, set the account's \
                 tier: vike-trader account set-tier --id <N> --tier live (`vike-trader account \
                 ls` lists the ids).\nthen unset {var}.\n"
            )
        );
    }
}

/// Review Focus 5, the refusal half: a proxy URL may carry `user:password@`, so its refusal names
/// the variable and the stdin line and never the value.
#[test]
fn a_set_socks_proxy_refuses_without_printing_its_value() {
    let err =
        refuse_removed_env(&env(&[("POLY_SOCKS_PROXY", "socks5h://u:hunter2@<host>:1080")]))
            .unwrap_err();
    assert!(err.contains("POLY_SOCKS_PROXY is NO LONGER READ"), "{err}");
    assert!(err.contains("vike-trader config set venue.polymarket.socks_proxy -"), "{err}");
    // secret-absent: the planted proxy URL (its password and host) never reaches the refusal
    assert!(!err.contains("hunter2") && !err.contains("<host>"), "the value leaked: {err}");
}

/// Decision 0095: every retired Polymarket variable refuses with the paste-ready line its OLD
/// reader's value maps to.
#[test]
fn every_retired_polymarket_variable_refuses_with_its_new_home() {
    for (var, raw, line) in [
        ("POLY_EXEC", "1", "vike-trader config set flags.poly_exec true"),
        ("POLY_RECONCILE", "1  # recon", "vike-trader config set flags.poly_reconcile true"),
        (
            "POLY_PROXY_ENABLED",
            "false",
            "vike-trader config set venue.polymarket.proxy_enabled false",
        ),
        ("POLY_PROXY_ENABLED", "yes", "vike-trader config set venue.polymarket.proxy_enabled true"),
        (
            "POLY_PROXY_HOST",
            "<host>  # tunnel",
            "vike-trader config set venue.polymarket.proxy_host <host>",
        ),
        ("POLY_PROXY_PORT", "11080", "vike-trader config set venue.polymarket.proxy_port 11080"),
        (
            "POLY_WS_PROXY_ENABLED",
            "off",
            "vike-trader config set venue.polymarket.ws_proxy_enabled false",
        ),
        ("POLY_RATE_GATE", "1", "vike-trader config set venue.polymarket.rate_gate 1"),
        (
            "POLY_PRESUBMIT_REGISTER",
            "0",
            "vike-trader config set venue.polymarket.presubmit_register 0",
        ),
        (
            "POLY_EXEC_MARKETS",
            "0xaa 0xbb,0xcc  # updown",
            "vike-trader config set venue.polymarket.exec_markets 0xaa,0xbb,0xcc",
        ),
        (
            "POLY_WS_TOKENS_PER_SOCKET",
            "200",
            "vike-trader config set venue.polymarket.ws_tokens_per_socket 200",
        ),
    ] {
        let err = refuse_removed_env(&env(&[(var, raw)])).unwrap_err();
        assert!(err.contains(&format!("{var} is NO LONGER READ")), "{err}");
        assert!(err.contains(line), "{var}={raw}: expected `{line}` in:\n{err}");
        assert!(err.contains(&format!("then unset {var}")), "{err}");
    }
}

/// A value that configured nothing but the default has no line to paste — the refusal says so
/// rather than printing a command `config set` would refuse.
#[test]
fn a_retired_value_that_only_named_the_default_writes_nothing() {
    let err = refuse_removed_env(&env(&[("POLY_EXEC_MARKETS", "# none yet")])).unwrap_err();
    assert!(err.contains("nothing to write"), "{err}");
    assert_eq!(
        err,
        "POLY_EXEC_MARKETS=# none yet is set, but POLY_EXEC_MARKETS is NO LONGER READ — removed in \
         decision 0095 (venues read no environment), because no environment variable configures \
         a venue any more (decision 0095): this setting is a row in the settings database, and a \
         variable that still looked set would silently configure nothing.\nIts value configured \
         only the default, so there is nothing to write for \
         `venue.polymarket.exec_markets`.\n\nthen unset POLY_EXEC_MARKETS.\n",
        "no line is printed for the default"
    );
}

/// Every printed `venue.*` line is one `vike-trader config set` accepts: for a representative value, the
/// value the refusal prints passes the target field's own grammar.
#[test]
fn every_venue_line_passes_its_fields_grammar() {
    for r in REMOVED_ENV {
        let Some(key) = r.key else { continue };
        let Some(rest) = key.strip_prefix("venue.") else { continue };
        if r.value == ValueMap::Stdin {
            continue;
        }
        let (venue, field) = rest.split_once('.').expect("venue.<venue>.<field>");
        let field = vike_venues::venue_fields::VenueFieldName::normalised(field);
        let grammar =
            vike_venues::venue_fields::venue_field(venue, &field).expect("declared").grammar;
        // A kill switch prints a line only for the `0` it acted on.
        let raw = if matches!(r.value, ValueMap::KillSwitchEach { .. }) { "0" } else { "1" };
        let err = refuse_removed_env(&env(&[(r.var, raw)])).unwrap_err();
        let prefix = format!("vike-trader config set {key} ");
        let value = err
            .lines()
            .find_map(|l| l.trim().strip_prefix(prefix.as_str()))
            .unwrap_or_else(|| panic!("{}: no paste-ready line in:\n{err}", r.var));
        grammar.check(value).unwrap_or_else(|e| panic!("{}: `{value}` — {e}", r.var));
    }
}

// --- an EMPTY value that used to MEAN something (decision 0095's review) ---------------------------
//
// The rule above — a blank line configured nothing, so it starts normally — is true of every row but
// two. The deleted Polymarket resolver read `POLY_SOCKS_PROXY=` as "connect direct" and
// `POLY_WS_PROXY_ENABLED=` as "send the WebSocket lanes direct"; a unit carrying either is an operator
// who chose to bypass the tunnel, and a build that ignored the blank line would silently dial the
// built-in SOCKS proxy instead.

/// An empty (or whitespace-only) `POLY_SOCKS_PROXY` is REFUSED, and the message says what the blank
/// line used to do and gives the exact row that says the same — not a line `config set` would reject.
#[test]
fn an_empty_socks_proxy_is_refused_because_empty_meant_direct() {
    for blank in ["", "   ", "\t"] {
        let err = refuse_removed_env(&env(&[("POLY_SOCKS_PROXY", blank)])).unwrap_err();
        assert!(err.contains("POLY_SOCKS_PROXY is set to an EMPTY value"), "{blank:?}: {err}");
        assert!(err.contains("POLY_SOCKS_PROXY is NO LONGER READ"), "{blank:?}: {err}");
        assert!(err.contains("connect DIRECT on both lanes"), "what the blank line meant: {err}");
        assert!(err.contains("with no error anywhere"), "the silent fallback is named: {err}");
        assert!(
            err.contains("printf direct | vike-trader config set venue.polymarket.socks_proxy -"),
            "the replacement is the `direct` sentinel on STDIN (the field is a secret): {err}"
        );
        assert!(err.contains("then unset POLY_SOCKS_PROXY"), "{err}");
    }
}

/// The same for `POLY_WS_PROXY_ENABLED=`: it forced the WebSocket lanes direct.
#[test]
fn an_empty_websocket_proxy_flag_is_refused_because_empty_forced_the_websocket_lanes_direct() {
    for blank in ["", "  "] {
        let err = refuse_removed_env(&env(&[("POLY_WS_PROXY_ENABLED", blank)])).unwrap_err();
        assert!(err.contains("POLY_WS_PROXY_ENABLED is set to an EMPTY value"), "{err}");
        assert!(err.contains("send the WebSocket lanes DIRECT"), "{err}");
        assert!(
            err.contains("vike-trader config set venue.polymarket.ws_proxy_enabled false"),
            "{err}"
        );
        assert!(err.contains("then unset POLY_WS_PROXY_ENABLED"), "{err}");
    }
}

/// One pass: an empty exception and an ordinary offender are reported together, and an ordinary row
/// that is EMPTY stays out of the report.
#[test]
fn an_empty_exception_is_reported_beside_the_ordinary_offenders() {
    let err = refuse_removed_env(&env(&[
        ("POLY_SOCKS_PROXY", ""),
        ("POLY_PROXY_HOST", "<host>"),
        ("POLY_RATE_GATE", ""),
    ]))
    .unwrap_err();
    assert!(err.contains("POLY_SOCKS_PROXY is set to an EMPTY value"), "{err}");
    assert!(err.contains("POLY_PROXY_HOST=<host> is set"), "{err}");
    // Two blocks, each ending in its "then unset": a blank ordinary row is not a belief.
    assert_eq!(err.matches("then unset ").count(), 2, "{err}");
}

/// **The roster of exceptions is pinned, and every other row still starts on a blank line.** A third
/// exception is a decision about what an old reader did with an empty value, so it must be made on
/// purpose — and a row that silently started refusing blanks would turn a stale empty line in a unit
/// file into an outage.
#[test]
fn every_other_row_still_treats_an_empty_value_as_unset() {
    for r in REMOVED_ENV {
        for blank in ["", "  ", "\t"] {
            let refused = refuse_removed_env(&env(&[(r.var, blank)])).is_err();
            assert_eq!(
                refused,
                r.when_empty.is_some(),
                "{}={blank:?}: refused-when-empty must be exactly `when_empty.is_some()`",
                r.var
            );
        }
    }
    let mut exceptions: Vec<&str> =
        REMOVED_ENV.iter().filter(|r| r.when_empty.is_some()).map(|r| r.var).collect();
    exceptions.sort_unstable();
    assert_eq!(
        exceptions,
        ["POLY_REDEEM_HALT", "POLY_SOCKS_PROXY", "POLY_WS_PROXY_ENABLED"],
        "the rows whose blank value meant something — see the module doc's \"What counts as set\""
    );
}

/// An empty meaning writes a value exactly when there is a row to write it to. A row with a key
/// and no value would be a refusal with no line; a row with a value and no key would print a value
/// with nowhere to put it.
#[test]
fn an_empty_meaning_writes_a_value_exactly_when_the_row_has_a_key() {
    for r in REMOVED_ENV {
        let Some(empty) = r.when_empty else { continue };
        assert_eq!(
            r.key.is_some(),
            !empty.write.is_empty(),
            "{}: `when_empty.write` must be set exactly when the row has a `key`",
            r.var
        );
    }
}

/// The value an empty-refusal tells the operator to write passes the target field's own grammar —
/// the empty twin of `every_venue_line_passes_its_fields_grammar`, which skips the secret row.
#[test]
fn every_empty_meaning_passes_its_fields_grammar() {
    for r in REMOVED_ENV {
        let Some(empty) = r.when_empty else { continue };
        // A key-less row writes nothing — see the test above.
        let Some(key) = r.key else { continue };
        let rest = key.strip_prefix("venue.").expect("a venue row");
        let (venue, field) = rest.split_once('.').expect("venue.<venue>.<field>");
        let field = vike_venues::venue_fields::VenueFieldName::normalised(field);
        let grammar =
            vike_venues::venue_fields::venue_field(venue, &field).expect("declared").grammar;
        grammar.check(empty.write).unwrap_or_else(|e| panic!("{}: `{}` — {e}", r.var, empty.write));
    }
}

// --- the venue toggles (decision 0095) -----------------------------------------------------------

/// Decision 0095: each retired venue toggle refuses startup and prints the line that writes its
/// row. The two flags carry `1` → `true` and anything else → `false` (their environment layer took
/// `1`/`0` only); an exact-`1` venue field carries `1` → `1` and anything else → `0`.
#[test]
fn a_retired_venue_toggle_refuses_with_its_config_set_line() {
    for (var, raw, line) in [
        ("HYPERLIQUID_HIP3", "1", "vike-trader config set flags.hyperliquid_hip3 true"),
        ("HYPERLIQUID_HIP3", "0", "vike-trader config set flags.hyperliquid_hip3 false"),
        ("VIKE_ALLOW_WITHDRAW_KEYS", "1", "vike-trader config set flags.allow_withdraw_keys true"),
        (
            "VIKE_BINANCE_TRADE_LITE_FILL",
            "1",
            "vike-trader config set venue.binance.trade_lite_fill 1",
        ),
        ("VIKE_BYBIT_FAST_EXEC", "true", "vike-trader config set venue.bybit.fast_exec 0"),
        ("VIKE_MARK_STREAMS_ASTER", "1", "vike-trader config set venue.aster.mark_streams 1"),
    ] {
        let err = refuse_removed_env(&env(&[(var, raw)])).unwrap_err();
        assert!(err.contains(&format!("{var} is NO LONGER READ")), "{err}");
        assert!(err.contains(line), "{var}={raw}: expected `{line}` in:\n{err}");
        assert!(err.contains(&format!("then unset {var}")), "{err}");
    }
}

/// The master mark-stream kill became one field per venue: its `0` prints one `… 0` line per
/// mark-stream venue, and any other value — which configured nothing but the defaults — prints
/// nothing to write.
#[test]
fn the_retired_mark_stream_master_prints_one_line_per_venue() {
    let err = refuse_removed_env(&env(&[("VIKE_MARK_STREAMS", "0")])).unwrap_err();
    for venue in ["binance", "bybit", "okx", "hyperliquid", "aster"] {
        let line = format!("vike-trader config set venue.{venue}.mark_streams 0");
        assert!(err.contains(&line), "{line}: {err}");
    }
    assert_eq!(err.matches("vike-trader config set").count(), 5, "one line per venue: {err}");
    let err = refuse_removed_env(&env(&[("VIKE_MARK_STREAMS", "1")])).unwrap_err();
    assert!(err.contains("nothing to write"), "{err}");
    assert_eq!(
        err,
        "VIKE_MARK_STREAMS=1 is set, but VIKE_MARK_STREAMS is NO LONGER READ — removed in \
         decision 0095 (venues read no environment), because no environment variable configures \
         a venue any more (decision 0095): this setting is a row in the settings database, \
         written with `config set` and recorded in the change journal.\nIts value configured \
         only the default, so there is nothing to write for `venue.binance.mark_streams`, \
         `venue.bybit.mark_streams`, `venue.okx.mark_streams`, `venue.hyperliquid.mark_streams`, \
         `venue.aster.mark_streams`.\n\nthen unset VIKE_MARK_STREAMS.\n",
        "no row line for a value that configured only the defaults"
    );
}

/// **The master kill still wins when both mark-stream variables are set.** The deleted resolver
/// checked `VIKE_MARK_STREAMS=0` FIRST and returned OFF for every venue, an explicit
/// `VIKE_MARK_STREAMS_ASTER=1` included. The refusal prints one block per variable in
/// `REMOVED_ENV`'s order, so the aster row comes before the master's: pasted top to bottom, the
/// last `venue.aster.mark_streams` line written is the master's `0` — the answer the old resolver
/// gave.
#[test]
fn the_master_kill_still_wins_when_both_mark_stream_variables_are_set() {
    let err =
        refuse_removed_env(&env(&[("VIKE_MARK_STREAMS_ASTER", "1"), ("VIKE_MARK_STREAMS", "0")]))
            .unwrap_err();
    let aster: Vec<&str> = err
        .lines()
        .filter_map(|l| l.trim().strip_prefix("vike-trader config set venue.aster.mark_streams "))
        .collect();
    assert_eq!(aster, ["1", "0"], "the per-venue opt-in first, the master kill last:\n{err}");
}

/// **A commented master kill never killed anything, and the refusal says so.** The deleted
/// resolver compared the UNTRIMMED value with `0`, so `VIKE_MARK_STREAMS=0 # x` left every mark
/// stream at its charter default. The refusal shows the value as the process received it, names
/// those defaults, makes writing nothing the way to keep them, and prints the five `0` lines only
/// under "If you MEANT `0`".
#[test]
fn a_commented_master_kill_ran_the_defaults_and_its_rows_are_only_offered() {
    let err = refuse_removed_env(&env(&[("VIKE_MARK_STREAMS", "0 # x")])).unwrap_err();
    assert!(err.contains(r#"VIKE_MARK_STREAMS="0 # x" is set"#), "the value as received: {err}");
    assert!(err.contains(r#"did NOT act on "0 # x""#), "{err}");
    assert!(
        err.contains("(binance on, bybit on, okx on, hyperliquid on, aster off)"),
        "the defaults that ran: {err}"
    );
    assert!(err.contains("To keep that, write nothing."), "{err}");
    let (before, after) = err.split_once("If you MEANT `0`:").expect("the conditional block");
    assert!(!before.contains("vike-trader config set"), "no row line before the condition: {err}");
    assert_eq!(after.matches("vike-trader config set").count(), 5, "one per venue: {err}");
    assert!(err.contains("then unset VIKE_MARK_STREAMS"), "{err}");
}

/// **With its own variable also set, aster is not claimed by a commented master's defaults.** The
/// master never killed anything, so aster ran as `VIKE_MARK_STREAMS_ASTER` set it — ON here — and
/// the master's block names that variable for aster instead of its charter default.
#[test]
fn a_commented_master_names_asters_own_variable_when_it_is_set_too() {
    let err = refuse_removed_env(&env(&[
        ("VIKE_MARK_STREAMS", "0 # x"),
        ("VIKE_MARK_STREAMS_ASTER", "1"),
    ]))
    .unwrap_err();
    assert!(
        err.contains(
            "(binance on, bybit on, okx on, hyperliquid on, aster per `VIKE_MARK_STREAMS_ASTER`)"
        ),
        "aster ran ON from its own variable: {err}"
    );
    assert!(
        err.contains("Set it instead:\n\n    vike-trader config set venue.aster.mark_streams 1\n"),
        "aster's own block is the ordinary one: {err}"
    );
}

/// **A padded or commented `1` left an exact-match toggle at its default (OFF).** The old readers
/// of these three compared the UNTRIMMED value with `1`, so `" 1"` and `"1 # x"` never turned
/// anything on: the row that would is offered only under "If you MEANT `1`".
#[test]
fn a_padded_or_commented_one_left_an_exact_match_toggle_off() {
    for (var, raw, key) in [
        ("VIKE_BINANCE_TRADE_LITE_FILL", "1 # x", "venue.binance.trade_lite_fill"),
        ("VIKE_BINANCE_TRADE_LITE_FILL", " 1", "venue.binance.trade_lite_fill"),
        ("VIKE_BYBIT_FAST_EXEC", "1 # x", "venue.bybit.fast_exec"),
        ("VIKE_MARK_STREAMS_ASTER", "1 # x", "venue.aster.mark_streams"),
    ] {
        let err = refuse_removed_env(&env(&[(var, raw)])).unwrap_err();
        assert!(err.contains(&format!("{var}={raw:?} is set")), "the value as received: {err}");
        assert!(err.contains(&format!("did NOT act on {raw:?}")), "{err}");
        assert!(err.contains("the process that ran took the default (off)"), "{var}: {err}");
        assert!(err.contains("To keep that, write nothing."), "{err}");
        let (before, after) = err.split_once("If you MEANT `1`:").expect("the conditional block");
        assert!(
            !before.contains("vike-trader config set"),
            "no row line before the condition: {err}"
        );
        assert!(after.contains(&format!("vike-trader config set {key} 1")), "{err}");
        assert!(err.contains(&format!("then unset {var}")), "{err}");
    }
}

/// **An exact spelling keeps the ordinary message** — the value the old reader compared against,
/// or one whose first token is not `1`/`0` (it meant the default either way). A Polymarket
/// `ExactOne` row keeps its first-token mapping: those readers took the first token, so a
/// commented `1` DID act there.
#[test]
fn an_exact_spelling_keeps_the_ordinary_message() {
    for (var, raw, line) in [
        (
            "VIKE_BINANCE_TRADE_LITE_FILL",
            "0",
            "vike-trader config set venue.binance.trade_lite_fill 0",
        ),
        ("VIKE_BYBIT_FAST_EXEC", "1", "vike-trader config set venue.bybit.fast_exec 1"),
        ("VIKE_BYBIT_FAST_EXEC", "true", "vike-trader config set venue.bybit.fast_exec 0"),
        ("VIKE_MARK_STREAMS_ASTER", "0", "vike-trader config set venue.aster.mark_streams 0"),
        ("POLY_RATE_GATE", "1 # x", "vike-trader config set venue.polymarket.rate_gate 1"),
    ] {
        let err = refuse_removed_env(&env(&[(var, raw)])).unwrap_err();
        assert!(err.contains(&format!("{var}={raw} is set")), "{err}");
        assert!(err.contains(&format!("Set it instead:\n\n    {line}\n")), "{var}={raw}: {err}");
        // The ordinary block's tail, never the conditional "If you MEANT" one.
        assert!(
            err.ends_with(&format!("Set it instead:\n\n    {line}\n\nthen unset {var}.\n")),
            "{err}"
        );
    }
}

/// **A blank retired venue toggle starts normally — its old reader read a blank as unset.** Each
/// deleted reader, and what `VAR=` did there: `HYPERLIQUID_HIP3` and `VIKE_ALLOW_WITHDRAW_KEYS`
/// went through `Flags::apply_env`, whose `layers::get` skips an empty value, and their remaining
/// readers (the instrument loader's own read, the withdraw gate's process-environment sweep) took
/// only the exact `"1"`; `VIKE_BINANCE_TRADE_LITE_FILL` and `VIKE_BYBIT_FAST_EXEC` took only the
/// exact `"1"`; `VIKE_MARK_STREAMS` turned off only on the exact `"0"`, and
/// `VIKE_MARK_STREAMS_ASTER` read anything but `"1"`/`"0"` as its default. So a blank line never
/// said anything the default did not, and none of the six joins `when_empty`'s roster
/// (`every_other_row_still_treats_an_empty_value_as_unset` holds that roster).
#[test]
fn a_blank_retired_venue_toggle_starts_normally_because_blank_was_unset() {
    for var in [
        "HYPERLIQUID_HIP3",
        "VIKE_ALLOW_WITHDRAW_KEYS",
        "VIKE_BINANCE_TRADE_LITE_FILL",
        "VIKE_BYBIT_FAST_EXEC",
        "VIKE_MARK_STREAMS",
        "VIKE_MARK_STREAMS_ASTER",
    ] {
        let row = REMOVED_ENV.iter().find(|r| r.var == var).unwrap_or_else(|| panic!("{var}"));
        assert_eq!(row.when_empty, None, "{var}: a blank value meant nothing but the default");
        assert_eq!(refuse_removed_env(&env(&[(var, "")])), Ok(()), "{var}");
    }
}
