use super::*;

use vike_model::secret::Secret;

fn masked(text: &str) -> String {
    mask_text(text, false)
}

/// A value assigned to a secret-shaped name is masked in every spelling a log, a profile, a JSON
/// document or a shell line carries; the name stays, so support sees WHICH secret was there.
#[test]
fn a_secret_value_is_masked_in_every_assignment_spelling() {
    for (text, want) in [
        ("ACME_LIVE_API_SECRET=abc123", "ACME_LIVE_API_SECRET=<redacted>"),
        ("api_key: abc123 and more", "api_key: <redacted> and more"),
        (r#"{"api_key":"abc123","venue":"bybit"}"#, r#"{"api_key":"<redacted>","venue":"bybit"}"#),
        (r#"{"seed": 42}"#, r#"{"seed": "<redacted>"}"#),
        (r#"api_secret = "abc 123""#, r#"api_secret = "<redacted>""#),
        ("passphrase='abc'", "passphrase='<redacted>'"),
        (
            r#""message":"set \"api_key\":\"abc123\" ok""#,
            r#""message":"set \"api_key\":\"<redacted>\" ok""#,
        ),
        (
            "GET /x?symbol=BTC&signature=deadbeef&ts=1",
            "GET /x?symbol=BTC&signature=<redacted>&ts=1",
        ),
        ("acme.live.api_key = \"abc\"", "acme.live.api_key = \"<redacted>\""),
        ("x-api-key: abc123", "x-api-key: <redacted>"),
        (
            r#""quoted \" inside":1, "token":"a\"b""#,
            r#""quoted \" inside":1, "token":"<redacted>""#,
        ),
    ] {
        assert_eq!(masked(text), want, "{text}");
    }
}

/// A name the strict rule does not call secret keeps its value, and so does a comparison or a path.
#[test]
fn an_open_name_a_comparison_and_a_path_keep_their_text() {
    for text in [
        r#"{"timestamp":"2026-11-25T19:00:00.123Z","level":"INFO","target":"vike_core::fold"}"#,
        "venue=bybit symbol=BTCUSDT qty=0.5",
        "if token == other { }",
        "vike_venues::secret_names::matches_secret_rule",
        "api_key=<redacted>",
        r"C:\Program Files\vike",
    ] {
        assert_eq!(masked(text), text);
    }
}

/// The shapes a secret has whatever its name are masked always, addresses kept or not; prose that
/// only looks like one keeps its words.
#[test]
fn a_secret_shape_is_masked_with_or_without_addresses() {
    let key = format!("0x{}", "ab12".repeat(16));
    for (text, want) in [
        (
            "https://discord.com/api/webhooks/123456789012345678/AbC-dEf_123".to_string(),
            "https://discord.com/api/webhooks/<redacted>".to_string(),
        ),
        (
            "https://api.telegram.org/bot1234567:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw/sendMessage"
                .to_string(),
            "https://api.telegram.org/bot<redacted>/sendMessage".to_string(),
        ),
        ("header Bearer abc.DEF-123".to_string(), "header Bearer <redacted>".to_string()),
        ("basic dXNlcjpwYXNz=".to_string(), "basic <redacted>".to_string()),
        (
            "tok eyJhbGciOi.eyJzdWIiOiIx.c2lnbmF0dXJl end".to_string(),
            "tok <redacted> end".to_string(),
        ),
        (format!("pk {key}."), "pk <redacted>.".to_string()),
        (
            "rpc https://x.quiknode.pro/a1b2c3d4e5f6a7b8c9d0e1f2a3b4/ ok".to_string(),
            "rpc https://x.quiknode.pro/<redacted>/ ok".to_string(),
        ),
        ("mail ann.lee+x@mail.example.co.uk now".to_string(), "mail <email> now".to_string()),
    ] {
        assert_eq!(mask_text(&text, false), want, "{text}");
        assert_eq!(mask_text(&text, true), want, "{text}: masked with addresses kept too");
    }
    for prose in [
        "Basic setup done",
        "a Bearer of news",
        "order https://api.example.com/v1/orders/123456789012345678901234567890",
        "tx 0x12ab",
    ] {
        assert_eq!(mask_text(prose, true), prose);
    }
}

/// The address misses the review found: a one-label host, a `user@host`, an address after `name:`,
/// a wallet, an account number, the user in a path; and what must stay: a log slot, a version.
#[test]
fn identities_are_masked_unless_kept_and_slots_and_versions_are_not() {
    let wallet = format!("0x{}", "cd34".repeat(10));
    for (text, want) in [
        ("dial mybox:7001 now".to_string(), "dial <address>:7001 now".to_string()),
        ("backend connect alex@mybox".to_string(), "backend connect <address>".to_string()),
        ("ssh ops@203.0.113.7".to_string(), "ssh <address>".to_string()),
        ("addr:203.0.113.7".to_string(), "addr:<address>".to_string()),
        (format!("signer {wallet}"), "signer <address>".to_string()),
        (
            "account DU1234567 and U7654321".to_string(),
            "account <account> and <account>".to_string(),
        ),
        ("/home/alex/vike/x".to_string(), "/home/<user>/vike/x".to_string()),
        (r"C:\Users\the operator\vike".to_string(), r"C:\Users\<user>\vike".to_string()),
        (r#""C:\\Users\\the operator\\vike""#.to_string(), r#""C:\\Users\\<user>\\vike""#.to_string()),
    ] {
        assert_eq!(mask_text(&text, false), want, "{text}");
        assert_eq!(mask_text(&text, true), text, "{text}: kept with --keep-addresses");
    }
    for text in ["logs/vike-trader@2.2026-11-25", "zip@0.6.6", "attempt:3", "localhost:7001"] {
        assert_eq!(mask_text(text, false), text);
    }
}

/// The door's credential values are masked wherever they appear, percent-encoded too; a value under
/// the shortest length is not (it would mask ordinary words); the machine's host and user names from
/// the environment handed in are masked as words.
#[test]
fn credential_values_and_the_machines_names_are_masked_wherever_they_appear() {
    let values = [Secret::new("s3cr3t/value+x".to_string()), Secret::new("short".to_string())];
    let env = [
        ("HOSTNAME".to_string(), "boxname".to_string()),
        ("USERNAME".to_string(), "someone".to_string()),
    ];
    let masker = Masker::new(&values, &env, &[], false);
    assert_eq!(
        masker.mask("got s3cr3t/value+x and s3cr3t%2Fvalue%2Bx, short stays"),
        "got *** and ***, short stays"
    );
    assert_eq!(
        masker.mask("boxname ran as someone, boxnames"),
        "<address> ran as <user>, boxnames"
    );
    let kept = Masker::new(&values, &env, &[], true);
    assert_eq!(kept.mask("boxname s3cr3t/value+x"), "boxname ***");
}

/// A stored value is masked inside a JSON string too, where its `"` and `\` are escaped.
#[test]
fn a_credential_value_is_masked_in_its_json_escaped_form() {
    let masker = Masker::new(&[Secret::new(r#"pa"ss\word12"#.to_string())], &[], &[], false);
    assert_eq!(
        masker.mask(r#"{"message":"login pa\"ss\\word12 ok"}"#),
        r#"{"message":"login *** ok"}"#
    );
}

/// A machine name that is `vike`, shorter than four characters, or a part of a `vike-…` program name
/// never rewrites vike's own words or a log file's name; elsewhere it is masked, and a user's name in a
/// home path is masked whatever it is.
#[test]
fn a_machine_name_never_rewrites_vikes_own_words() {
    let env = [
        ("USER".to_string(), "vike".to_string()),
        ("HOSTNAME".to_string(), "tradehub".to_string()),
        ("LOGNAME".to_string(), "ops".to_string()),
    ];
    let masker = Masker::new(&[], &env, &[], false);
    assert_eq!(
        masker.mask("vike's own processes: logs/vike-tradehub.2026-11-25 ran on tradehub as ops"),
        "vike's own processes: logs/vike-tradehub.2026-11-25 ran on <address> as ops"
    );
    assert_eq!(masker.mask("/home/vike/x and /home/ops/y"), "/home/<user>/x and /home/<user>/y");
}

/// A host whose own name opens with `vike-` is masked as a token, alone (a journald line's host column)
/// and opening a longer one; vike's program words keep their text.
#[test]
fn a_host_named_vike_something_is_masked_and_vikes_programs_are_not() {
    let env = [("HOSTNAME".to_string(), "vike-xyz".to_string())];
    let masker = Masker::new(&[], &env, &[], false);
    assert_eq!(
        masker.mask(
            "2026-11-26T10:00:00+0000 vike-xyz vike-tradehub[7]: up on vike-xyz-redis, vike-xyzw"
        ),
        "2026-11-26T10:00:00+0000 <address> vike-tradehub[7]: up on <address>-redis, vike-xyzw"
    );
}

/// The venue account ids the door read are masked as words, unless the user keeps addresses.
#[test]
fn a_venue_account_id_is_masked_as_a_word() {
    let ids = ["DEMO2cGyrc".to_string(), "123".to_string()];
    let masker = Masker::new(&[], &[], &ids, false);
    assert_eq!(masker.mask("Ready DEMO2cGyrc, book 123"), "Ready <account>, book 123");
    let kept = Masker::new(&[], &[], &ids, true);
    assert_eq!(kept.mask("Ready DEMO2cGyrc, book 123"), "Ready DEMO2cGyrc, book 123");
}

/// The user and password of a URL are masked, whatever the scheme; the host stays (it has no port).
#[test]
fn a_urls_user_and_password_are_masked() {
    assert_eq!(
        masked("proxy http://bob:hunter2@proxy.example.com/x and wss://u@h.example.org"),
        "proxy http://<redacted>@proxy.example.com/x and wss://<redacted>@h.example.org"
    );
    assert_eq!(masked("https://api.example.com/v1"), "https://api.example.com/v1");
}

/// Every address but a loopback or an unspecified one is masked; a port stays.
#[test]
fn addresses_are_masked_and_loopback_is_kept() {
    for (text, want) in [
        ("from 203.0.113.7 to <host>:7001.", "from <address> to <address>:7001."),
        (r#""advertise_addr":"198.51.100.20:7001""#, r#""advertise_addr":"<address>:7001""#),
        ("peer [2001:db8::7]:443 and 2001:db8:0:0:0:0:0:1", "peer [<address>]:443 and <address>"),
        ("::ffff:203.0.113.9 fe80::1%eth0", "<address> <address>%eth0"),
        ("dial api.example.com:8443 now", "dial <address>:8443 now"),
        ("127.0.0.1:7001 0.0.0.0:7002 ::1 [::]:80", "127.0.0.1:7001 0.0.0.0:7002 ::1 [::]:80"),
        ("::ffff:127.0.0.1", "::ffff:127.0.0.1"),
    ] {
        assert_eq!(masked(text), want, "{text}");
    }
}

/// What only LOOKS like an address keeps its text: a time, a version, a Rust path, a hash, a source
/// location, a log file's name, a decimal.
#[test]
fn what_only_looks_like_an_address_is_kept() {
    for text in [
        "at 19:00:00.123 and 2026-11-25T19:00:00Z",
        "v1.2.3.4 and 0.1.103",
        "Shape::Anywhere Bad::Add",
        "deadbeef cafe.babe",
        "panicked at crates/vike-x/src/lib.rs:42:5 and profile.toml:3:7",
        "logs/vike-tradehub.2026-11-25: 3 KiB",
        "1.5:30 ratio",
        "localhost:7001",
    ] {
        assert_eq!(masked(text), text);
    }
}

/// `--keep-addresses` keeps every address and still masks every secret.
#[test]
fn keep_addresses_keeps_addresses_and_still_masks_secrets() {
    let text = "203.0.113.7:7001 api.example.com:443 TOKEN=abc https://u:p@203.0.113.7/";
    assert_eq!(
        mask_text(text, true),
        "203.0.113.7:7001 api.example.com:443 TOKEN=<redacted> https://<redacted>@203.0.113.7/"
    );
}

/// A masked text masked again is the same text.
#[test]
fn masking_twice_is_masking_once() {
    let text = r#"{"api_key":"abc","peer":"203.0.113.7:7001"} https://u:p@h.example.com:1/ x.example.org:9"#;
    let once = masked(text);
    assert_eq!(masked(&once), once);
    assert!(
        !once.contains("abc") && !once.contains("203.0.113.7") && !once.contains("u:p"),
        "{once}"
    );
}

/// The names `is_secret` EXCUSES are masked here: the bundle is the strict side.
#[test]
fn a_name_config_show_excuses_is_masked_in_a_bundle() {
    let excused = ["VIKE", "HOLD", "TOKENS"].join("_");
    assert!(!vike_config::redact::is_secret(&excused), "premise: config show excuses {excused}");
    assert_eq!(masked(&format!("{excused}=3")), format!("{excused}=<redacted>"));
}
