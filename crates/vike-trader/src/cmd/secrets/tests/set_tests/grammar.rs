//! `set`'s grammar: the three addresses, the two value forms, and every argv value refused unechoed.

use super::*;

// --- The grammar ----------------------------------------------------------------------------------

/// The two ACCEPTED value forms parse, and the FIELD is the one positional.
#[test]
fn the_two_value_forms_parse() {
    let a = parse_of(&["set", "--id", "7", "API_KEY"]).unwrap();
    assert_eq!(a.sub, Sub::Set);
    assert_eq!(a.account, Some(7));
    assert_eq!(a.key.as_deref(), Some("API_KEY"));
    assert_eq!(a.from_env, None);

    let b = parse_of(&["set", "--id", "7", "API_KEY", "--from-env", "SRC"]).unwrap();
    assert_eq!(b.from_env.as_deref(), Some("SRC"));
    // …and the flags may lead, so a flags-first habit keeps working.
    let c = parse_of(&["set", "--from-env=SRC", "--id=7", "API_KEY"]).unwrap();
    assert_eq!(c.key.as_deref(), Some("API_KEY"));
    assert_eq!(c.account, Some(7));
    assert_eq!(c.from_env.as_deref(), Some("SRC"));
}

/// **`set`'s three addresses** — an account row by id, the one active account of a venue (and
/// label), and a deployment NAME with neither.
#[test]
fn set_parses_its_three_addresses() {
    let by_id = parse_of(&["set", "--id", "12", "API_SECRET"]).unwrap();
    assert_eq!((by_id.account, by_id.venue.as_deref()), (Some(12), None));

    let by_venue = parse_of(&["set", "--venue", "binance", "API_KEY"]).unwrap();
    assert_eq!((by_venue.account, by_venue.venue.as_deref()), (None, Some("binance")));
    assert_eq!(by_venue.label, None);

    let labelled = parse_of(&["set", "--venue", "dukascopy", "--label", "SWISS", "LOGIN"]).unwrap();
    assert_eq!(labelled.label.as_deref(), Some("SWISS"));
    assert_eq!(labelled.key.as_deref(), Some("LOGIN"));

    let tardis = concat!("TARDIS", "_API_KEY");
    let name = parse_of(&["set", tardis]).unwrap();
    assert_eq!((name.account, name.venue.as_deref()), (None, None));
    assert_eq!(name.key.as_deref(), Some(tardis));
}

/// **The two ACCOUNT addresses are exclusive, a label needs its venue, and the retired
/// `--id` names `--id` on every verb** — each refused by the parser, which is the only place
/// that sees both flags were typed.
#[test]
fn the_account_addresses_are_exclusive_and_a_label_needs_a_venue() {
    let both = parse_of(&["set", "--id", "7", "--venue", "binance", "API_KEY"]).unwrap_err();
    assert!(both.contains("--id ID OR --venue VENUE"), "{both}");
    let orphan = parse_of(&["set", "--label", "ALT", "API_KEY"]).unwrap_err();
    assert!(orphan.contains("needs --venue VENUE"), "{orphan}");
    let retired = crate::refusals::RefusalCliRetiredSpelling::SecretsSetAccountFlag.rendered();
    for argv in [&["ls", "--account", "7"][..], &["set", "--account", "7", "API_KEY"][..]] {
        let err = parse_of(argv).unwrap_err();
        assert!(err.contains(&retired), "{argv:?}: {err}");
    }
    let err = parse_account(["rename", "--account", "7"].into_iter().map(str::to_string));
    assert!(err.unwrap_err().contains(&retired));
    // `--venue` and `--label` now belong to `set` too, and are still refused off every verb they
    // mean nothing on, naming `set` among their owners.
    assert!(parse_of(&["ls", "--venue", "binance"]).unwrap_err().contains("`secrets set`"));
    assert!(parse_of(&["ls", "--label", "ALT"]).unwrap_err().contains("`secrets set --venue`"));
    // `--no-label` stays the account verbs': `set --venue V FIELD` with no `--label` already IS
    // the unlabelled account.
    assert!(parse_of(&["set", "--venue", "binance", "--no-label", "API_KEY"]).is_err());
}

/// **A VALUE IN ARGV IS REFUSED, in both spellings, and the refusal quotes NOTHING.**
///
/// The last assertion is the load-bearing one: a message that echoed the rejected token would
/// write the credential into the scrollback of the session this refusal exists to keep it out
/// of — the refusal doing the exact damage it was built to prevent.
#[test]
fn a_value_in_argv_is_refused_without_echoing_it() {
    for argv in [
        &["set", "--id", "7", "API_KEY", "sk-live-do-not-print"][..],
        &["set", "--id", "7", "API_KEY=sk-live-do-not-print"][..],
        &["set", concat!("TARDIS", "_API_KEY"), "sk-live-do-not-print"][..],
    ] {
        let err = parse_of(argv).expect_err("a value in argv must be refused");
        assert!(err.contains("may not be given on the command line"), "{err}");
        assert!(err.contains("--from-env"), "the refusal must show both accepted forms: {err}");
        assert!(err.contains("stdin"), "{err}");
        // secret-absent: the credential value the test planted is never echoed
        assert!(!err.contains("sk-live-do-not-print"), "the refusal ECHOED the value: {err}");
    }
}

/// **…including a value that BEGINS WITH A DASH**, which is the input class the two spellings
/// above could not reach and which the generic `unknown option '{other}'` arm ECHOED verbatim.
///
/// base64url alphabets contain `-`, so a real credential starting with one is ordinary rather
/// than contrived, and stderr is the stream CI logs and every service manager captures. The
/// refusal was writing the secret into the record it exists to keep it out of.
#[test]
fn a_dash_leading_value_is_refused_without_echoing_it_either() {
    for argv in [
        &["set", "--id", "7", "API_KEY", "-sk-live-do-not-print"][..],
        &["set", "--id", "7", "API_KEY", "-sk=live-do-not-print"][..],
        // …and with no FIELD yet parsed, where it must NOT be taken as the field: that path
        // reaches a refusal that names the field it was given — the same echo, one step on.
        &["set", "-sk-live-do-not-print"][..],
    ] {
        let err = parse_of(argv).expect_err("a dash-leading value must be refused");
        assert!(
            // secret-absent: the dash-leading credential value the test planted is never echoed
            !err.contains("sk-live-do-not-print") && !err.contains("live-do-not-print"),
            "the refusal ECHOED the value: {err}"
        );
        assert!(err.contains("may not be given on the command line"), "{err}");
    }
}

/// **A mistyped LONG FLAG is refused without being quoted back either**, and the refusal points
/// at the usage the caller prints beneath it.
///
/// The first fix here exempted a leading `--` so a `--form-env` slip could be named. A PEM
/// key begins `-----BEGIN`, which starts with `--`, and was echoed in full — so any rule that
/// reads the token's own SHAPE is guessing about the secret's alphabet. The cost is this: on
/// `set`, a flag typo reads as a value refusal.
#[test]
fn a_mistyped_flag_is_refused_without_being_quoted_back() {
    let err = parse_of(&["set", "--id", "7", "API_KEY", "--form-env", "X"]).unwrap_err();
    assert_eq!(
        err,
        args::Stop::message("vike-trader secrets", ARGV_VALUE_REFUSAL),
        "even a flag typo is not quoted back: the whole message is the value refusal"
    );
    assert!(err.contains("if you meant a FLAG"), "…but the operator is pointed at them: {err}");

    // The other subcommands are UNCHANGED: they have no secret in argv to protect, so a typo
    // there is still named, which is the more useful answer.
    assert!(parse_of(&["ls", "--jsonn"]).unwrap_err().contains("--jsonn"));
}

/// **`--file` is refused on the WRITER** — and, since the credential FILE store was removed
/// (2026-10-07), on every reader too: there is no credential file left to inspect. It once let
/// `set KEY --file <any existing file>` append a live credential to whatever the operator named.
#[test]
fn the_file_flag_is_refused_on_set_and_on_the_readers() {
    for sub in [&["set", "--id", "7", "API_KEY"][..], &["ls"][..], &["path"][..]] {
        let mut argv = sub.to_vec();
        argv.extend(["--file", "/tmp/anything"]);
        let err = parse_of(&argv).unwrap_err();
        assert!(err.contains("--file was removed"), "{argv:?}: {err}");
        assert!(err.contains("VIKE_SETTINGS_DIR"), "the refusal must name the way through: {err}");
    }
}

/// `set` with no FIELD or NAME is a usage error that shows both value forms — the operator who
/// typed it is exactly the one who does not yet know how the value gets in.
#[test]
fn set_without_a_target_names_both_value_forms() {
    let err = parse_of(&["set"]).unwrap_err();
    assert!(err.contains("needs a FIELD"), "{err}");
    assert!(err.contains("--id ID"), "{err}");
    assert!(err.contains("--from-env") && err.contains("stdin"), "{err}");
}

/// A positional on a READING subcommand is still `unknown option`, unchanged — the non-flag arm
/// is gated on `set` alone.
#[test]
fn a_positional_on_a_reading_subcommand_is_unchanged() {
    for sub in ["ls", "path"] {
        let err = parse_of(&[sub, "stray"]).unwrap_err();
        assert!(err.contains("unknown option"), "{sub}: {err}");
    }
    assert!(parse_of(&["ls", "--from-env", "X"]).unwrap_err().contains("--from-env"));
}

#[test]
fn usage_documents_the_writer_and_both_of_its_value_forms() {
    for needle in [
        "set --id ID FIELD",
        "set --venue VENUE [--label LABEL] FIELD",
        "set NAME",
        "--from-env",
        "stdin",
        "secrets init",
        "account add",
    ] {
        assert!(usage().contains(needle), "USAGE must mention {needle}");
    }
    // ⚠ The USAGE text must not teach the shape it refuses. `set FIELD VALUE` appearing here as
    // an example is how somebody learns to type it.
    assert!(!usage().contains("set KEY VALUE"), "USAGE must not show the argv form");
    assert!(!usage().contains("FIELD VALUE"), "USAGE must not show the argv form");
    // ⚠ …and it no longer says a credential write creates an account (decision 0156 item 6).
    assert!(!usage().contains("mints"), "no credential write mints an account");
    assert!(!usage().contains("side effect"), "no account is a side effect of a write");
}
