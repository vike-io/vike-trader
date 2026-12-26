use super::*;

// NOTE the fixtures use INVENTED prefixes (`ACME_*`) or lower case: `crates/vike-ops/tests/settings_secrets/settings_registry.rs`
// harvests every env-shaped SHOUTING_CASE literal with a known prefix in a `src/` file as a READ, so a realistic
// name is assembled at run time (`joined`).

/// A realistic name spelled so the literal sweep does not see it as a read.
fn joined(parts: &[&str]) -> String {
    parts.join("_")
}

#[test]
fn every_row_is_well_formed_and_unique() {
    for (i, rule) in SECRET_RULES.iter().enumerate() {
        assert_eq!(rule.needle, rule.needle.to_ascii_uppercase(), "{}: SHOUTING_CASE", rule.needle);
        assert!(rule.why.len() > 20, "{}: a row says what credential it is for", rule.needle);
        if rule.shape == Shape::SuffixOrBare {
            assert!(rule.needle.starts_with('_'), "{}: a suffix row starts with `_`", rule.needle);
        }
        for other in &SECRET_RULES[..i] {
            assert!(
                (other.needle, other.shape) != (rule.needle, rule.shape),
                "{} is listed twice",
                rule.needle
            );
        }
    }
}

/// Each shape matches where it says it does, and ONLY there.
#[test]
fn each_shape_matches_where_it_says() {
    for rule in SECRET_RULES {
        let n = rule.needle;
        match rule.shape {
            Shape::Anywhere => {
                for name in [format!("ACME_X{n}_Y"), format!("ACME{n}"), format!("{n}ACME")] {
                    assert!(matches_secret_rule(&name), "{name}: `{n}` matches anywhere");
                }
            }
            Shape::SuffixOrBare => {
                assert!(matches_secret_rule(&format!("ACME{n}")), "{n}: as a suffix");
                assert!(matches_secret_rule(&n[1..]), "{n}: as the bare name");
                for name in [format!("ACME{n}_HOME"), format!("ACME{}NAME", &n[1..])] {
                    assert!(
                        !matches_secret_rule(&name),
                        "{name}: `{n}` is a suffix, not a substring"
                    );
                }
            }
            Shape::Whole => {
                assert!(matches_secret_rule(n), "{n}: the whole name");
                assert!(
                    !matches_secret_rule(&format!("{n}RING")),
                    "{n}RING: `{n}` is the whole name only"
                );
            }
        }
    }
}

/// **A name is split into its words as a header, a wire key or a flag spells it.**
#[test]
fn a_name_reads_as_its_words() {
    for (name, expected) in [
        ("X-BAPI-SIGN", "X_BAPI_SIGN"),
        ("OK-ACCESS-SIGN", "OK_ACCESS_SIGN"),
        ("listenKey", "LISTEN_KEY"),
        ("acmePw", "ACME_PW"),
        ("--pw", "PW"),
        ("userID", "USER_ID"),
        ("demo1Login", "DEMO1_LOGIN"),
        ("config.bot_token", "CONFIG_BOT_TOKEN"),
        ("ACME_API_KEY", "ACME_API_KEY"),
        ("Set-Cookie:", "SET_COOKIE"),
    ] {
        assert_eq!(words(name), expected, "{name}");
    }
}

/// **The names the support bundle's privacy review found unmasked (2026-11-25)**, in the spellings they
/// arrive in: an argv flag, a header, a wire key, an environment name.
#[test]
fn the_names_the_privacy_review_found_are_masked() {
    let ibkr_demo_login = joined(&["IBKR", "DEMO", "USERNAME"]);
    let ibkr_live_login = joined(&["IBKR", "LIVE", "USERNAME"]);
    for name in [
        // IBC's gateway argv and the password's short spellings.
        "pw",
        "--pw",
        "ibkrPw",
        "ACME_PW",
        "pass",
        "--pass",
        "ACME_SMTP_PASS",
        "passwd",
        "password",
        // Headers and cookies.
        "Authorization",
        "Proxy-Authorization",
        "Cookie",
        "Set-Cookie",
        "sessionid",
        "sessionId",
        "JSESSIONID",
        "session_id",
        "ACME_SESSION_TOKEN",
        "cst",
        "jwt",
        "ACME_JWT",
        "bearer",
        // Request signatures (bybit, okx, bitget, a query parameter).
        "sign",
        "X-BAPI-SIGN",
        "OK-ACCESS-SIGN",
        "ACCESS-SIGN",
        "signature",
        // Binance's and aster's user stream.
        "listenKey",
        "listen_key",
        "listenkey",
        // Webhooks, DSNs, access tokens.
        "ACME_WEBHOOK",
        "acme_slack_webhook_url",
        "ACME_SENTRY_DSN",
        "ACME_GITHUB_PAT",
        // The login halves.
        ibkr_demo_login.as_str(),
        ibkr_live_login.as_str(),
        "username",
        "USERNAME",
        "IDENTIFIER",
        "email",
        "ACME_EMAIL_ADDRESS",
    ] {
        assert!(matches_secret_rule(name), "{name} must be masked");
    }
}

/// The lookalikes a new row must not swallow: each new suffix row's near misses, the shell's working
/// directory, the OS's own path names, and the bare word `session` (prose: "Tools served in this
/// session: …" is in every MCP scope refusal, which the transcript must keep; `SECRET_RULES`' doc).
#[test]
fn the_lookalikes_stay_unmasked() {
    for name in [
        "session",
        "design",
        "assignment",
        "signal",
        "signQty",
        "SIGN_QTY",
        "session_count",
        "TRADING_SESSION_HOURS",
        "sessions",
        "bypass",
        "passthrough",
        "compass",
        "PWD",
        "OLDPWD",
        "PATH",
        "KEYRING_PATH",
        "USERS",
        "positionIdx",
        "cstring",
        "ACME_ADDR",
    ] {
        assert!(!matches_secret_rule(name), "{name} must stay unmasked");
    }
    let user_profile = joined(&["USER"]) + "PROFILE";
    assert!(!matches_secret_rule(&user_profile), "{user_profile} is an OS path");
}

/// The words never cost the name as it stands: a mixed-case spelling the split reads as nonsense
/// (`AcMe_ApI_KeY` → `AC_ME_AP_I_KE_Y`) is still masked by its plain upper-casing.
#[test]
fn a_name_is_masked_in_either_spelling() {
    assert_eq!(words("AcMe_ApI_KeY"), "AC_ME_AP_I_KE_Y");
    assert!(matches_secret_rule("AcMe_ApI_KeY"));
    assert!(matches_secret_rule("AcMe_PaSsWoRd"));
    // …and a name only the split can see is masked by its words.
    assert!(!SECRET_RULES.iter().any(|r| r.matches("OK-ACCESS-SIGN")));
    assert!(matches_secret_rule("OK-ACCESS-SIGN"));
}
