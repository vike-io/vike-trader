//! The tool, smoke and unstarted-code variables (decision 0095, spec PR 5) and the HALT
//! sentinel's path override (decision 0099).

use super::*;

// --- tools, smokes and code nothing starts (decision 0095) ------------------------------------

/// Decision 0095, spec PR 5: the tool, smoke and unstarted-code variables refuse too, each saying
/// what replaced it — a command-line flag, a credential-store row, a smoke's constant, or a
/// parameter of code no composition root starts. None prints a `config set` line: the five poller
/// flags keep their `flags.*` rows, but nothing reads those rows, so pointing at one would
/// confirm something false.
#[test]
fn the_pr5_variables_refuse_and_say_what_replaced_them() {
    let nothing_starts = "nothing starts the code it configured (no composition root spawns it, \
                          and its entry point takes the value as a parameter now), so the \
                          variable was already changing nothing — D4 of decision 0095";
    let app_pair = |field: &str| {
        format!(
            "the cTrader sign-in (`vike-backend ctrader-authorize`) reads the app pair from the \
             credential store, the rows every cTrader mount reads; `vike-trader secrets set \
             --venue ctrader {field}` writes it there (the value on stdin) — run that after the \
             unset below, because vike-trader refuses to start while the variable is set"
        )
    };
    for (var, why) in [
        (
            "CTRADER_REDIRECT_URI",
            "the cTrader sign-in (`vike-backend ctrader-authorize`) takes it on its command line: \
             pass --redirect-uri <URI>"
                .to_string(),
        ),
        (
            "CTRADER_SCOPE",
            "the cTrader sign-in (`vike-backend ctrader-authorize`) takes it on its command line: \
             pass --scope <SCOPE>"
                .to_string(),
        ),
        (
            "CTRADER_TOKEN_FILE",
            "the cTrader sign-in (`vike-backend ctrader-authorize`) writes no token file any more: \
             the grant goes into the credential store only"
                .to_string(),
        ),
        ("CTRADER_CLIENT_ID", app_pair("CLIENT_ID")),
        ("CTRADER_CLIENT_SECRET", app_pair("CLIENT_SECRET")),
        (
            "POLY_EGRESS_PROBE_URL",
            "the egress guard takes its probe URL as a parameter; the polymarket smokes pass \
             vike_polymarket::DEFAULT_EGRESS_PROBE"
                .to_string(),
        ),
        (
            "POLY_EXPECT_EGRESS_COUNTRY",
            "the egress guard takes the expected country as a parameter; the order-placing \
             polymarket smokes pass vike_polymarket::DUBLIN_EGRESS_COUNTRY, the read-only ones \
             none"
                .to_string(),
        ),
        ("POLY_CHAIN_WATCH", nothing_starts.to_string()),
        ("POLY_CHAIN_RPC_URL", nothing_starts.to_string()),
        ("POLY_CHAIN_MAX_SPAN", nothing_starts.to_string()),
        ("POLY_CHAIN_PROXY", nothing_starts.to_string()),
        ("POLY_AUTO_REDEEM", nothing_starts.to_string()),
        (
            "POLY_REDEEM_HALT",
            "nothing starts the auto-redeem poller it halted (no composition root spawns it, and \
             `AutoRedeemPoller::spawn` takes `halted` as a parameter now), so the variable was \
             already changing nothing — D4 of decision 0095. The poller's RUNTIME kill switch is \
             unchanged and is not a variable: the halt FILE its caller hands \
             `AutoRedeemPoller::spawn`, checked every tick"
                .to_string(),
        ),
        ("POLY_HEARTBEAT", nothing_starts.to_string()),
        ("VIKE_PM_RESOLVE", nothing_starts.to_string()),
        ("VIKE_HL_OUTCOME", nothing_starts.to_string()),
        ("VIKE_RECORD_DVOL_CADENCE_MS", nothing_starts.to_string()),
    ] {
        let err = refuse_removed_env(&env(&[(var, "x")])).unwrap_err();
        // The whole refusal: no settings row is printed, and a row with no key AND no file names
        // no file — the `None if file.is_empty()` arm keeps the credential-file sentence out, and
        // the `why` carries the whole answer.
        assert_eq!(
            err,
            format!(
                "{var} is set, but {var} is NO LONGER READ — removed in decision 0095 (venues \
                 read no environment), because {why}.\nthen unset {var}.\n"
            ),
            "{var} has no settings row and names no file"
        );
    }
}

/// **`POLY_REDEEM_HALT` names the kill switch that stays.** Unsetting the variable releases nothing
/// (nothing starts the poller it halted), and the poller's runtime switch is not a variable: it is
/// the halt FILE its caller hands `AutoRedeemPoller::spawn`, checked every tick. A refusal that
/// told an operator to unset a kill switch and stopped there would read as "your halt is gone".
#[test]
fn the_redeem_halt_refusal_names_the_halt_file_that_stays() {
    for value in ["1", ""] {
        let err = refuse_removed_env(&env(&[("POLY_REDEEM_HALT", value)])).unwrap_err();
        assert!(err.contains("halt FILE"), "{value:?}: {err}");
        assert!(err.contains("AutoRedeemPoller::spawn"), "{value:?}: {err}");
    }
}

/// **The app pair's two refusals read in ONE order.** Each ends with the shared tail "then unset
/// …", so the `why` may not also say "unset first, then write" — an operator reading both would
/// be told to unset twice, in two positions. The store write is said to come AFTER that unset.
#[test]
fn the_app_pair_refusal_orders_its_steps_once() {
    let pair = [("CTRADER_CLIENT_ID", "CLIENT_ID"), ("CTRADER_CLIENT_SECRET", "CLIENT_SECRET")];
    for (var, field) in pair {
        let err = refuse_removed_env(&env(&[(var, "x")])).unwrap_err();
        assert_eq!(err.matches("unset").count(), 2, "{var}: {err}");
        assert!(err.contains("after the unset below"), "{var}: {err}");
        // The app pair is cTrader's VENUE-wide field, written by the venue (decision 0156 item 6).
        let write = format!("vike-trader secrets set --venue ctrader {field}");
        assert!(err.contains(&write), "{var}: {err}");
    }
}

/// A secret-bearing retired variable is refused without printing its value.
#[test]
fn a_retired_secret_bearing_variable_is_never_echoed() {
    for var in ["CTRADER_CLIENT_SECRET", "POLY_CHAIN_RPC_URL"] {
        let err = refuse_removed_env(&env(&[(var, "hunter2-value")])).unwrap_err();
        assert!(err.contains(&format!("{var} is NO LONGER READ")), "{err}");
        // secret-absent: the planted secret value never reaches the refusal
        assert!(!err.contains("hunter2-value"), "{var}: {err}");
    }
}

/// **An empty `POLY_REDEEM_HALT` refuses too: its old readers tested PRESENCE.** The poller's
/// kill switch and `Flags::apply_env` both halted on the variable existing at all, so
/// `POLY_REDEEM_HALT=` halted exactly as `=1` did. A build that skipped the blank line would drop
/// a halt with no error anywhere — the day something starts the poller, it would run. The
/// refusal says what the blank meant and prints no row, because nothing reads one.
#[test]
fn an_empty_redeem_halt_is_refused_because_presence_halted() {
    for blank in ["", "  "] {
        let err = refuse_removed_env(&env(&[("POLY_REDEEM_HALT", blank)])).unwrap_err();
        assert!(err.contains("POLY_REDEEM_HALT is set to an EMPTY value"), "{blank:?}: {err}");
        assert!(err.contains("POLY_REDEEM_HALT is NO LONGER READ"), "{err}");
        assert!(err.contains("HALTED the auto-redeem poller"), "what the blank meant: {err}");
        assert!(err.contains("nothing starts"), "{err}");
        assert!(err.contains("then unset POLY_REDEEM_HALT"), "{err}");
        assert_eq!(
            err,
            "POLY_REDEEM_HALT is set to an EMPTY value, but POLY_REDEEM_HALT is NO LONGER READ — \
             removed in decision 0095 (venues read no environment), because nothing starts the \
             auto-redeem poller it halted (no composition root spawns it, and \
             `AutoRedeemPoller::spawn` takes `halted` as a parameter now), so the variable was \
             already changing nothing — D4 of decision 0095. The poller's RUNTIME kill switch is \
             unchanged and is not a variable: the halt FILE its caller hands \
             `AutoRedeemPoller::spawn`, checked every tick.\nAn empty value was NOT \"unset\" for \
             this variable: its old reader took it to mean HALTED the auto-redeem poller — both \
             of its readers tested PRESENCE, so `POLY_REDEEM_HALT=` halted exactly as `=1` did. \
             No setting takes its place, so there is nothing to write.\n\nthen unset \
             POLY_REDEEM_HALT.\n",
            "there is no row to write"
        );
    }
}

// --- the HALT sentinel's path override (decision 0099) ----------------------------------------

/// Decision 0099: `VIKE_HALT_FILE` refuses startup, and the refusal says where the one sentinel
/// is. A build that merely stopped reading it would send an operator who still has it in a unit to
/// `touch` the path they wrote there — a file nothing watches, which is a dead kill switch that
/// reads exactly like an armed one.
#[test]
fn a_set_halt_file_refuses_startup_and_names_the_one_sentinel() {
    let err =
        refuse_removed_env(&env(&[("VIKE_HALT_FILE", "/srv/vike/elsewhere/HALT")])).unwrap_err();
    assert!(err.contains("VIKE_HALT_FILE is NO LONGER READ"), "{err}");
    assert!(err.contains("<project>/settings/state/HALT"), "the file to touch now: {err}");
    assert!(err.contains("nothing watches"), "why a stale value is a dead switch: {err}");
    assert!(err.contains("then unset VIKE_HALT_FILE"), "{err}");
    // A row with no key to paste does not echo its value (`only_rows_with_a_key_to_paste_echo_their_value`),
    // and no settings home takes its place: the sentinel's location is not configurable at all.
    assert_eq!(
        err,
        "VIKE_HALT_FILE is set, but VIKE_HALT_FILE is NO LONGER READ — removed in decision 0099 \
         (the HALT sentinel's path is data), because the kill switch's FILE is unchanged but its \
         location is no longer a setting: it is always `<project>/settings/state/HALT`, in the \
         state directory the daemon booted with (`VIKE_SETTINGS_DIR` moves it together with the \
         settings), and the daemon logs the path it resolved at startup (`HALT sentinel path \
         resolved`). A value left in a unit would send an operator to `touch` a path nothing \
         watches — a dead kill switch that reads exactly like an armed one — so it refuses to \
         start instead of being ignored.\nthen unset VIKE_HALT_FILE.\n",
        "no value echoed, no row printed, no file named as a home"
    );
}

/// The old resolver took a blank value as UNSET and fell through to `<project>/settings/state/HALT`
/// (its `resolve_halt_path` trimmed the value and filtered the empty string), so a blank line says
/// nothing the default does not — it starts, and the roster of blank-refusing rows is unchanged
/// (`every_other_row_still_treats_an_empty_value_as_unset` holds that roster).
#[test]
fn a_blank_halt_file_starts_normally_because_blank_was_unset() {
    let row = REMOVED_ENV
        .iter()
        .find(|r| r.var == "VIKE_HALT_FILE")
        .expect("VIKE_HALT_FILE is a retired variable");
    assert_eq!(row.when_empty, None);
    for blank in ["", "  ", "\t"] {
        assert_eq!(refuse_removed_env(&env(&[("VIKE_HALT_FILE", blank)])), Ok(()), "{blank:?}");
    }
}
