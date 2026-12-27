//! `command_line_text`: what the log file may say about a command line, and what it may not.

use super::command_line_text;

fn line(verb: &str, tail: &[&str]) -> String {
    let tail: Vec<String> = tail.iter().map(|t| (*t).to_string()).collect();
    command_line_text(verb, &tail)
}

/// An ordinary command line is recorded as typed: it is what a support bundle is for.
#[test]
fn an_ordinary_line_is_kept_whole() {
    let tail = ["history", "export", "binance:BTCUSDT", "--kind", "quote", "--addr", "<host>:7"];
    assert_eq!(
        line("data", &tail),
        "data history export binance:BTCUSDT --kind quote --addr <host>:7"
    );
}

/// A secret-shaped NAME keeps itself and loses its value, whether the value follows it, rides an
/// `=`, or the name is a dotted key whose leaf is the secret.
#[test]
fn a_secret_name_loses_its_value_in_every_spelling() {
    assert_eq!(
        line("config", &["set", "config.bot_token", "hunter2"]),
        "config set config.bot_token <redacted>"
    );
    assert_eq!(line("data", &["--api-key=hunter2", "x"]), "data --api-key=<redacted> x");
    assert_eq!(line("data", &["--api-key", "hunter2", "x"]), "data --api-key <redacted> x");
    assert_eq!(
        line("trade", &["BINANCE_API_SECRET=hunter2"]),
        "trade BINANCE_API_SECRET=<redacted>"
    );
}

/// A URL loses its user and password, under a name no rule matches (`config set`'s socks proxy,
/// whose refusal promises the value "is not repeated here"); the host stays.
#[test]
fn a_url_loses_its_user_info() {
    let tail = ["set", "venue.polymarket.socks_proxy", "socks5h://user:hunter2@198.51.100.7:1080"];
    assert_eq!(
        line("config", &tail),
        "config set venue.polymarket.socks_proxy socks5h://<redacted>@198.51.100.7:1080"
    );
    assert_eq!(line("data", &["--proxy=http://u:p@h/x@y"]), "data --proxy=http://<redacted>@h/x@y");
    assert_eq!(
        line("data", &["http://h/a@b"]),
        "data http://h/a@b",
        "an `@` in the path is no user"
    );
}

/// On the credential verbs only the sub-verb word survives: a value pasted where a NAME belongs
/// has nothing in front of it for the rule to see.
#[test]
fn the_credential_verbs_keep_only_their_sub_verb() {
    assert_eq!(
        line("secrets", &["set", "VIKE_ALERT_WEBHOOK_URL", "hunter2"]),
        "secrets set <redacted> <redacted>"
    );
    assert_eq!(line("secrets", &["hunter2"]), "secrets <redacted>");
    assert_eq!(line("secrets", &[]), "secrets");
}
