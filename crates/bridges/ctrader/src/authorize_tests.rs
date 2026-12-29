//! The OAuth sign-in's offline rules: the command line, the code parsers (the listener's request
//! line and `--paste`'s one line), the account resolution, the retired variables and the texts that
//! must carry no secret. No socket, no store, no venue.

use super::*;
use std::path::PathBuf;

/// The name the source-build bin runs the tool as; the multicall's is `vike-backend
/// ctrader-authorize`, and nothing below depends on which.
const BIN: &str = "ctrader_authorize";

#[test]
fn extracts_code_from_redirect_request_line() {
    let line = "GET /?code=abc123&scope=trading HTTP/1.1\r\n";
    assert_eq!(extract_code_from_request_line(line), Some("abc123".to_string()));
}

#[test]
fn no_code_when_bare_hit() {
    let line = "GET / HTTP/1.1\r\n";
    assert_eq!(extract_code_from_request_line(line), None);
}

#[test]
fn no_code_when_only_other_params() {
    let line = "GET /?scope=trading HTTP/1.1\r\n";
    assert_eq!(extract_code_from_request_line(line), None);
}

#[test]
fn percent_decode_common_escapes() {
    assert_eq!(percent_decode("abc%2Fdef%2Bghi%3D"), "abc/def+ghi=");
    assert_eq!(percent_decode("plain"), "plain");
    assert_eq!(percent_decode("a+b"), "a b");
}

#[test]
fn percent_decode_truncated_escape_passes_through() {
    // A trailing '%' or '%X' with no valid hex pair is passed through literally rather than
    // panicking or erroring — a malformed capture is not this catcher's problem to solve.
    assert_eq!(percent_decode("abc%2"), "abc%2");
    assert_eq!(percent_decode("abc%"), "abc%");
}

#[test]
fn extracts_and_decodes_percent_encoded_code() {
    let line = "GET /?code=abc%2Fdef%3D%3D&scope=trading HTTP/1.1\r\n";
    assert_eq!(extract_code_from_request_line(line), Some("abc/def==".to_string()));
}

/// `--paste`: the whole redirected address, its query alone, or the bare code each give the code,
/// percent-decoded, with the line's surrounding whitespace and a `#fragment` dropped.
#[test]
fn a_pasted_address_query_or_bare_code_gives_the_code() {
    for (line, code) in [
        ("http://localhost:5033/?code=abc123&scope=trading\n", "abc123"),
        ("  http://localhost:5033/?scope=trading&code=abc%2Fdef%3D%3D#top \r\n", "abc/def=="),
        ("https://example.test/cb?code=xyz", "xyz"),
        ("/?code=xyz", "xyz"),
        ("code=xyz&scope=trading", "xyz"),
        ("scope=trading&code=xyz", "xyz"),
        ("abc123\n", "abc123"),
        ("abc%2Fdef==", "abc/def=="),
    ] {
        assert_eq!(code_from_pasted_line(line), Ok(code.to_string()), "{line:?}");
    }
}

/// `--paste` refuses an empty line and a line that carries no code — and the refusal's words quote
/// nothing of the line (a typo'd code is still a credential).
#[test]
fn an_empty_or_codeless_pasted_line_is_refused_without_echoing_it() {
    for line in ["", "\n", "   \r\n"] {
        assert_eq!(code_from_pasted_line(line), Err(PasteMiss::Empty), "{line:?}");
    }
    for line in [
        "http://localhost:5033/",
        "http://localhost:5033/?error=access_denied&secretish=hunter2",
        "http://localhost:5033/?code=&scope=trading",
        "http://localhost:5033/?scope=trading#code=hunter2",
        "code=",
        "error=access_denied",
        "hunter2 hunter2",
        "localhost:5033",
        "state=hunter2&scope=trading",
    ] {
        assert_eq!(code_from_pasted_line(line), Err(PasteMiss::NoCode), "{line:?}");
    }
    for miss in [PasteMiss::Empty, PasteMiss::NoCode] {
        let words = miss.words();
        // secret-absent: the refusal is a fixed text, it quotes no pasted value
        assert!(!words.contains("hunter2"), "{words}");
        assert!(words.contains("Nothing was written"), "{words}");
    }
}

/// **Nothing derived from a token's characters is printed** (the owner's ruling of 2026-10-31):
/// not a head, not a tail, not a prefix of either value. The line says a grant arrived and its
/// lifetime. (The old `redact` printed `AT_123...CDEF`.)
#[test]
fn the_received_line_prints_nothing_derived_from_the_tokens() {
    let token = Token {
        access_token: "AT_1234567890ABCDEF".to_string(),
        refresh_token: "RT_ZYXWVUTSRQPONMLK".to_string(),
        expires_in: 2_628_000,
    };
    let line = grant_received_line(&token);
    assert!(line.contains("expiresIn=2628000s"), "{line}");
    for secret in [&token.access_token, &token.refresh_token] {
        let chars: Vec<char> = secret.chars().collect();
        // Every window of three characters of either token: head, tail and middle alike.
        for window in chars.windows(3) {
            let piece: String = window.iter().collect();
            assert!(!line.contains(&piece), "the line carries `{piece}` of a token: {line}");
        }
    }
}

/// A refused store write leaves the grant NOWHERE (no file is written), so the refusal tells
/// the operator to run the browser flow again, names the account row, relays the writer's
/// reason, and points at no file.
#[test]
fn a_refused_grant_write_says_to_rerun_the_browser_flow_and_names_no_file() {
    let msg = grant_not_saved(BIN, 7, &"the settings database is locked");
    assert!(msg.contains("account row 7"), "{msg}");
    assert!(msg.contains("the settings database is locked"), "{msg}");
    assert!(msg.contains("NOT saved anywhere"), "{msg}");
    assert!(msg.contains("browser flow"), "{msg}");
    // The whole sentence: no `owner-only`, `token.json` or `--token-file` survives in it.
    assert_eq!(
        msg,
        "writing the grant to account row 7: the settings database is locked — the grant was \
         NOT saved anywhere (this tool writes no file): run ctrader_authorize again and repeat \
         the browser flow"
    );
    // The rerun it names is the command the operator ran.
    let shipped = grant_not_saved("vike-backend ctrader-authorize", 7, &"locked");
    assert!(shipped.contains("run vike-backend ctrader-authorize again"), "{shipped}");
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_string()).collect()
}

fn parse(a: &[&str]) -> Result<AuthorizeArgs, CliExit> {
    parse_args_from(BIN, &args(a))
}

/// Decision 0095: the flow's parameters are FLAGS, each with the default the variable had.
#[test]
fn the_flow_parameters_are_flags_with_the_old_defaults() {
    let d = parse(&["--account-id", "7"]).unwrap();
    assert_eq!((d.redirect_uri.as_str(), d.scope.as_str()), (DEFAULT_REDIRECT_URI, DEFAULT_SCOPE));
    assert!(!d.paste, "the listener is the default");
    let a = parse(&[
        "--redirect-uri",
        "http://localhost:9999/",
        "--scope",
        "accounts",
        "--account-id",
        "7",
    ])
    .unwrap();
    assert_eq!(a.redirect_uri, "http://localhost:9999/");
    assert_eq!(a.scope, "accounts");
}

/// `--paste` is a switch: it takes no value, and it changes nothing else of the parse.
#[test]
fn paste_is_a_switch_beside_the_account() {
    let p = parse(&["--paste", "--account-id", "7"]).unwrap();
    assert!(p.paste);
    assert_eq!(p.account, AccountTarget::Id(7));
    assert_eq!(p.redirect_uri, DEFAULT_REDIRECT_URI);
    let exit = parse(&["--paste=hunter2", "--account-id", "7"]).unwrap_err();
    assert_eq!((exit.code, exit.to_stdout), (2, false));
    // secret-absent: a value glued to the switch never comes back
    assert!(!exit.text.contains("hunter2"), "{}", exit.text);
    assert!(usage(BIN).contains("[--paste]"), "{}", usage(BIN));
}

/// The token file flag is GONE (the grant lives only in the credential store): `--token-file`
/// is an unknown flag now, refused as a usage error that names the flag and not its value.
#[test]
fn the_token_file_flag_is_gone() {
    let exit = parse(&["--token-file", "hunter2.json", "--account-id", "7"]).unwrap_err();
    assert_eq!((exit.code, exit.to_stdout), (2, false));
    assert!(exit.text.contains("--token-file"), "{}", exit.text);
    assert!(!exit.text.contains("hunter2"), "{}", exit.text);
    assert!(!usage(BIN).contains("token-file"), "{}", usage(BIN));
}

/// POSITIVE argv pins (decision 0155, written against the hand-rolled parser and kept through
/// the `clap` migration): each flag alone, both in any order, and a value is TRIMMED. Each
/// line now names an account too: decision 0156 item 6 made that required.
#[test]
fn every_flag_alone_and_in_any_order_is_accepted() {
    let only_scope = parse(&["--scope", "accounts", "--account-id", "7"]).unwrap();
    assert_eq!(only_scope.scope, "accounts");
    assert_eq!(only_scope.redirect_uri, DEFAULT_REDIRECT_URI);
    let only_uri =
        parse(&["--redirect-uri", "http://localhost:9999/cb", "--tier", "demo"]).unwrap();
    assert_eq!(only_uri.redirect_uri, "http://localhost:9999/cb");
    assert_eq!(only_uri.scope, DEFAULT_SCOPE);
    let reordered = parse(&[
        "--scope",
        "accounts",
        "--redirect-uri",
        "http://localhost:9999/",
        "--account-id",
        "7",
    ])
    .unwrap();
    assert_eq!(reordered.scope, "accounts");
    assert_eq!(reordered.redirect_uri, "http://localhost:9999/");
    // The value is trimmed (a stray space from a pasted line is not part of the path).
    let padded = parse(&["--scope", "  accounts  ", "--account-id", "7"]).unwrap();
    assert_eq!(padded.scope, "accounts");
}

/// Decision 0156 item 6: the grant belongs to ONE account, named by its id or by its
/// `(tier, label)` address — never both, never neither, and never a tier or label the account
/// table could not hold.
#[test]
fn the_account_is_named_exactly_one_way() {
    assert_eq!(parse(&["--account-id", "7"]).unwrap().account, AccountTarget::Id(7));
    assert_eq!(
        parse(&["--tier", "demo"]).unwrap().account,
        AccountTarget::Address { tier: AccountTier::Demo, label: AccountLabel::Default }
    );
    assert_eq!(
        parse(&["--tier", "live", "--label", "ALT"]).unwrap().account,
        AccountTarget::Address {
            tier: AccountTier::Live,
            label: AccountLabel::parse("ALT").expect("a legal label"),
        }
    );
    for (argv, needle) in [
        (&[][..], "name the account"),
        (&["--account-id", "7", "--tier", "demo"][..], "two ways"),
        (&["--label", "ALT"][..], "beside --tier"),
        (&["--account-id", "seven"][..], "--account-id"),
        (&["--tier", "sim"][..], "--tier"),
        (&["--tier", "demo", "--label", "alt"][..], "--label"),
    ] {
        let err = parse(argv).expect_err("refused").text;
        assert!(err.contains(needle), "{argv:?}: {err}");
        assert!(err.contains(&usage(BIN)), "{argv:?} must print the usage: {err}");
        assert!(err.starts_with(&format!("{BIN}: ")), "{argv:?} names the tool: {err}");
    }
}

fn row(id: i64, venue: &str, tier: AccountTier, label: Option<&str>) -> vike_secrets::AccountRow {
    vike_secrets::AccountRow {
        id,
        venue: venue.to_string(),
        tier,
        label: label.map(str::to_string),
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: None,
        margin_mode: None,
        facts: Default::default(),
    }
}

/// The grant is written to an EXISTING ctrader row only: an id or an address resolves to its
/// row; no row, a row of another venue, an ambiguous address and a store with no `account`
/// table are each REFUSED — and a refusal for a missing account names how to create it.
#[test]
fn the_grant_targets_an_existing_ctrader_account_or_is_refused() {
    let accounts = vike_secrets::AccountRows::Known(vec![
        row(3, "binance", AccountTier::Demo, None),
        row(7, VENUE.word(), AccountTier::Demo, None),
        row(8, VENUE.word(), AccountTier::Live, Some("ALT")),
        row(9, VENUE.word(), AccountTier::Demo, Some("TWIN")),
        row(10, VENUE.word(), AccountTier::Demo, Some("TWIN")),
    ]);
    let demo = AccountTarget::Address { tier: AccountTier::Demo, label: AccountLabel::Default };
    let alt = AccountTarget::Address {
        tier: AccountTier::Live,
        label: AccountLabel::parse("ALT").expect("a legal label"),
    };
    assert_eq!(resolve_target(&accounts, &AccountTarget::Id(7)), Ok(7));
    assert_eq!(resolve_target(&accounts, &demo), Ok(7));
    assert_eq!(resolve_target(&accounts, &alt), Ok(8));

    let missing = resolve_target(&accounts, &AccountTarget::Id(99)).expect_err("no row 99");
    assert!(missing.contains("vike-trader account add --venue ctrader"), "{missing}");
    let other = resolve_target(&accounts, &AccountTarget::Id(3)).expect_err("a binance row");
    assert!(other.contains("binance"), "{other}");
    let unaddressed =
        AccountTarget::Address { tier: AccountTier::Live, label: AccountLabel::Default };
    let none = resolve_target(&accounts, &unaddressed).expect_err("no live unlabelled row");
    assert!(none.contains("vike-trader account add --venue ctrader"), "{none}");
    let twin = AccountTarget::Address {
        tier: AccountTier::Demo,
        label: AccountLabel::parse("TWIN").expect("a legal label"),
    };
    let two = resolve_target(&accounts, &twin).expect_err("two rows answer TWIN");
    assert!(two.contains("--account-id"), "{two}");

    let no_table =
        vike_secrets::AccountRows::Unanswerable(vike_secrets::AccountRowsUnknown::NoStore {
            db: PathBuf::from("/p/settings/db/vike.db"),
        });
    let err = resolve_target(&no_table, &AccountTarget::Id(7)).expect_err("no table");
    assert!(err.contains("vike-trader secrets init"), "{err}");
}

#[test]
fn a_flag_without_a_value_or_an_unknown_flag_is_refused() {
    assert!(parse(&["--scope"]).unwrap_err().text.contains("--scope"));
    assert!(parse(&["--nope"]).unwrap_err().text.contains("--nope"));
    let blank = parse(&["--redirect-uri", "  "]).unwrap_err();
    assert!(blank.text.contains("--redirect-uri"), "{}", blank.text);
    // Every one is a usage error: stderr, exit 2.
    for line in [&["--scope"][..], &["--nope"], &["--redirect-uri", "  "]] {
        let exit = parse(line).unwrap_err();
        assert_eq!((exit.code, exit.to_stdout), (2, false), "{line:?}");
    }
}

/// An unexpected argument is refused WITHOUT being printed: a secret pasted onto the command
/// line by mistake must not come back on the terminal. A flag-shaped one is named by its flag
/// alone, never by an `=value` it carries. (`hide_values`, decision 0155: no value of this
/// command line reaches a usage error, wherever it sits.)
#[test]
fn an_unexpected_argument_is_refused_without_echoing_it() {
    let err = parse(&["hunter2-pasted-secret"]).unwrap_err().text;
    // secret-absent: a pasted secret never comes back
    assert!(!err.contains("hunter2"), "{err}");
    assert!(err.contains("<hidden>"), "the positional is named as hidden: {err}");
    let err = parse(&["--client-secret=hunter2"]).unwrap_err().text;
    assert!(err.contains("--client-secret"), "the flag is named: {err}");
    // secret-absent: a pasted secret never comes back
    assert!(!err.contains("hunter2"), "its value is not: {err}");
    // A stray positional AFTER valid flags, a secret glued to a short flag, a secret in the
    // value of a flag that is itself refused, and a repeated flag carrying one.
    for line in [
        &["--scope", "accounts", "hunter2-pasted-secret"][..],
        &["-xhunter2"],
        &["--token-file", "hunter2", "--nope"],
        &["--scope", "hunter2", "--scope", "hunter2"],
        &["--scope", "hunter2", "hunter2"],
        &["--redirect-uri=hunter2", "hunter2-b"],
        &["--paste", "--account-id", "7", "hunter2-pasted-code"],
    ] {
        let err = parse(line).unwrap_err().text;
        // secret-absent: a pasted secret never comes back
        assert!(!err.contains("hunter2"), "{line:?} leaked: {err}");
    }
}

/// `-h`/`--help` and `-V`/`--version` exist (this tool had no help of its own flag before) and
/// print on stdout with exit 0, before any credential is read. The help names `--paste`.
#[test]
fn help_and_version_are_a_success_on_stdout() {
    for flag in ["-h", "--help"] {
        let exit = parse(&[flag]).unwrap_err();
        assert_eq!((exit.code, exit.to_stdout), (0, true), "{flag}");
        assert!(exit.text.contains("--redirect-uri"), "{}", exit.text);
        assert!(exit.text.contains("--paste"), "{}", exit.text);
        assert!(!exit.text.contains("--token-file"), "{}", exit.text);
    }
    let exit = parse(&["--version"]).unwrap_err();
    assert_eq!(exit.text, concat!("ctrader_authorize ", env!("CARGO_PKG_VERSION"), "\n"));
    // The usage line is the name the caller runs the tool as.
    let shipped =
        parse_args_from("vike-backend ctrader-authorize", &args(&["--help"])).unwrap_err();
    assert!(shipped.text.contains("vike-backend ctrader-authorize"), "{}", shipped.text);
}

/// Decision 0095 retired the five process variables this tool read. A leftover one is REFUSED
/// by name — it is neither read nor ignored in silence (a leftover `CTRADER_SCOPE=accounts`
/// would otherwise mint a `trading` grant, a leftover `CTRADER_TOKEN_FILE` promise a token file
/// that is never written) — and its value is never printed: one of them is a secret.
#[test]
fn a_retired_variable_refuses_by_name_and_never_echoes_its_value() {
    for (var, replacement) in [
        (concat!("CTRADER", "_REDIRECT_URI"), "--redirect-uri"),
        (concat!("CTRADER", "_SCOPE"), "--scope"),
        (concat!("CTRADER", "_TOKEN_FILE"), "writes no token file"),
        (concat!("CTRADER", "_CLIENT_ID"), "VENUE application field `CLIENT_ID`"),
        (concat!("CTRADER", "_CLIENT_SECRET"), "VENUE application field `CLIENT_SECRET`"),
    ] {
        let env: HashMap<String, String> = [(var.to_string(), "hunter2-value".to_string())].into();
        let err = refuse_retired_variables(&env).expect_err(var);
        assert!(err.contains(var), "{err}");
        assert!(err.contains(replacement), "{var}: {err}");
        // secret-absent: a retired variable's value (one is a secret) is never printed
        assert!(!err.contains("hunter2-value"), "{var}: {err}");
    }
    // Blank is unset — the booting roots' rule for the same five names — and a variable that
    // is not one of them is not this tool's business.
    let blank: HashMap<String, String> =
        [(concat!("CTRADER", "_SCOPE").to_string(), "  ".to_string())].into();
    assert_eq!(refuse_retired_variables(&blank), Ok(()));
    let other: HashMap<String, String> = [("UNRELATED".to_string(), "1".to_string())].into();
    assert_eq!(refuse_retired_variables(&other), Ok(()));
}

/// The Spotware app pair comes from the credential store as the VENUE's application fields —
/// never argv, never the env, and never an account's own field of the same name.
#[test]
fn the_app_pair_is_the_venues_fields() {
    let mut book = CredentialRegistry::new();
    book.insert_venue(VENUE.word(), CLIENT_ID, "id");
    book.insert_venue(VENUE.word(), CLIENT_SECRET, "secret");
    assert_eq!(app_pair(&book).unwrap(), ("id".to_string(), "secret".to_string()));

    let mut account_only = CredentialRegistry::new();
    account_only.insert_account(7, CLIENT_ID, "id");
    account_only.insert_account(7, CLIENT_SECRET, "secret");
    let err = app_pair(&account_only).expect_err("an account's field is not the venue's");
    assert!(err.contains("application field `CLIENT_ID`"), "{err}");
    assert!(app_pair(&CredentialRegistry::new()).is_err());
}
