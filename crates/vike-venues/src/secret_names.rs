//! **Which NAMES hold a credential** — the workspace's ONE rule table, [`SECRET_RULES`], and its strict
//! predicate, [`matches_secret_rule`]: the name matches a row, or a venue table flags it secret.
//!
//! **Why it lives here.** It sat in `vike-config` (`crates/vike-config/src/redact.rs`) until the fixture
//! sanitizer (`crates/vike-bridge-core/src/capture.rs`'s `capture_frame`) kept a second, wider list of its
//! own, which is the one duplication this tree cannot afford: a venue added to one list and not the other
//! prints a live key. The sanitizer cannot ask `vike-config` (no bridge links it, decision 0095's
//! amendment of 2026-11-22, and every bridge is built on `vike-bridge-core`), so the rule came down to
//! the lowest crate both sides already name: this one, whose credential tables the flag reads
//! ([`crate::credential_schema::VENUE_KEY_SCHEMAS`], [`crate::credential_keys::PLATFORM_KEYS`],
//! [`crate::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID`]). What stays in `vike-config` is the
//! SETTINGS half: the excused entry points (`is_secret`, `is_secret_key`, minus its `NOT_SECRET`
//! names) and the words a redacted row prints.
//!
//! **Strict.** Nothing is excused here. Use it where over-masking is harmless and a miss leaks:
//! `vike-tradehub-core`'s incident-bundle environment dump, a fixture shipped to the public mirror.
//!
//! **A name is read in two spellings, and a row matching EITHER masks it.** The name upper-cased as it
//! stands (the only reading before 2026-11-25, so nothing it masked is lost), and its WORDS: split on
//! every character that is not a letter or digit and on a lower-to-upper case step, joined by `_`
//! (`words`). The second is how a header, a wire key or a flag spells the same name: `X-BAPI-SIGN`,
//! `OK-ACCESS-SIGN`, `listenKey`, `ibkrPw`, `--pw`.
//!
//! **A change only ever WIDENS it.** `crates/vike-config/src/redact_tests.rs` carries the two lists
//! this table replaced verbatim and holds both predicates to them, and pins the exact set of registry
//! names it calls secret.

/// How a [`RedactRule`]'s needle is matched against an UPPERCASED name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// The needle appears ANYWHERE in the name (`ACME_TOKEN_FILE`, `WALLET_SEED_PHRASE`). The
    /// widest shape, so a needle takes it only when a credential genuinely hides in the middle.
    Anywhere,
    /// The name ENDS with the needle (`ACME_DEMO_USER`) or IS the needle minus its leading
    /// underscore (a setting named exactly `USER`). Narrower than [`Shape::Anywhere`] on purpose:
    /// `USERPROFILE`, `SUDO_USER_HOME`, `LOGIN_URL`, `DESIGN` and `SIGN_QTY` are not credentials.
    SuffixOrBare,
    /// The name IS the needle and nothing else.
    Whole,
}

/// One row of [`SECRET_RULES`]: a needle, how it is matched, and why it is there.
#[derive(Debug, Clone, Copy)]
pub struct RedactRule {
    /// How [`RedactRule::needle`] is matched.
    pub shape: Shape,
    /// SHOUTING_CASE text. A [`Shape::SuffixOrBare`] needle starts with `_`.
    pub needle: &'static str,
    /// The credential this row exists for, with a real example. A row with no example has no
    /// business in a security table.
    pub why: &'static str,
}

impl RedactRule {
    /// Whether this rule matches `upper`, a name that is ALREADY uppercased.
    pub fn matches(&self, upper: &str) -> bool {
        match self.shape {
            Shape::Anywhere => upper.contains(self.needle),
            Shape::SuffixOrBare => upper.ends_with(self.needle) || upper == &self.needle[1..],
            Shape::Whole => upper == self.needle,
        }
    }
}

/// **THE table.** Name shapes whose VALUE must never be printed.
///
/// The first group is the union of `vike-config`'s former suffix list and `vike-tradehub-core`'s
/// former incident-bundle substring list (a substring match, kept as one: a needle that hid a
/// credential in the MIDDLE of a name there still does); the second is what only the suffix list
/// caught (identifiers a venue logs in with, matched as a suffix because a substring would swallow
/// `USERPROFILE`); the third is bare names, which a row that needs a leading underscore (`_KEY`,
/// `_PK`) cannot match. Each group ends with the rows the support bundle's privacy review found
/// missing (2026-11-25), headers and wire keys among them.
///
/// Over-redaction is the safe direction and is treated as free: a knob wrongly reported as `<set>`
/// costs one grep, while a leaked key costs a key rotation. The price of the substring rows is
/// that a plainly non-secret name containing a needle is swallowed too; `vike-config`'s `NOT_SECRET`
/// excuses a settings name and `capture.rs`'s `KEPT_KEYS` a wire key, each by exact name with a reason.
///
/// ⚠ An [`Shape::Anywhere`] needle's bare word must be masked too (`crates/vike-config/src/write_tests.rs`
/// refuses `preferences.<word>` for every row), which is why `PWD` (the shell's working directory, in
/// every environment dump) has no row: `MYSQL_PWD` is the price. ⚠ No row masks the bare word
/// `session` either: it is this tree's prose ("Tools served in this session: …" in every MCP scope
/// refusal, a market's trading session), and the excused entry point redacts a whole transcript
/// detail that assigns it. A session's credential is caught by its own word (`SESSIONID`,
/// `SESSION_ID`, `COOKIE`, `TOKEN`); `BW_SESSION` is the price.
pub const SECRET_RULES: &[RedactRule] = &[
    // ---- anywhere in the name -------------------------------------------------------------
    RedactRule {
        shape: Shape::Anywhere,
        needle: "SECRET",
        why: "`ACME_API_SECRET`, `CTRADER_CLIENT_SECRET` (OAuth2), polymarket's L2 `POLY_LIVE_SECRET`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "PASSWORD",
        why: "`DUKASCOPY_PASSWORD`, `IBKR_LIVE_PASSWORD`",
    },
    RedactRule { shape: Shape::Anywhere, needle: "PASSWD", why: "the unix spelling, `DB_PASSWD`" },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "PASSPHRASE",
        why: "`ACME_API_PASSPHRASE`, `POLY_PASSPHRASE` (the L2 trio's third leg), `VIKE_SECRETS_PASSPHRASE`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "TOKEN",
        why: "`VIKE_TELEGRAM_BOT_TOKEN`, `GITHUB_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`; also the bare `TOKEN`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "PRIVATE",
        why: "`HYPERLIQUID_LIVE_PRIVATE_KEY`, `ACME_PRIVATE_KEY_PATH`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "PRIVKEY",
        why: "the short spelling of a private key, `ACME_PRIVKEY`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "MNEMONIC",
        why: "a wallet recovery phrase, `ACME_WALLET_MNEMONIC`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "SEED",
        why: "a wallet seed phrase, `ACME_WALLET_SEED`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "SIGNATURE",
        why: "`POLY_SIGNATURE`, a pre-signed authorization blob",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "CREDENTIAL",
        why: "`GOOGLE_APPLICATION_CREDENTIALS`, `ACME_CREDENTIALS`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "APIKEY",
        why: "the run-together spelling, `ACME_APIKEY`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "API_KEY",
        why: "`ANTHROPIC_API_KEY`, `DATABENTO_API_KEY`, `ACME_API_KEY_ID`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "_KEY",
        why: "`VIKE_GATEWAYHUB_TRADE_KEY`, a daemon's HMAC hub key that grants remote ORDER PLACEMENT, \
               and an old row of a retired person key (`VIKE_TRADEHUB_CONTROL_KEY`, decision 0288) \
               still sitting in a store: the single worst leak in the table",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "_PK",
        why: "polymarket's private key, `POLY_LIVE_PK`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "WALLET",
        why: "wallet key material or its file, `ACME_WALLET_FILE` (an address sits in the same name \
              family; over-redaction is free)",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "AUTHORIZATION",
        why: "the HTTP `Authorization` and `Proxy-Authorization` headers (`Bearer …`, `Basic …`)",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "COOKIE",
        why: "the `Cookie` and `Set-Cookie` headers, `ACME_SESSION_COOKIE`: a web session in the \
              clear",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "SESSIONID",
        why: "a session cookie's id, a bearer credential: `JSESSIONID`, `sessionId`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "SESSION_ID",
        why: "the snake spelling of `sessionId`, `acme_session_id`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "LISTENKEY",
        why: "binance's and aster's user-stream `listenKey` spelled in one word (`listenkey`); the \
              camel and snake spellings already end in a `_KEY` word",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "WEBHOOK",
        why: "`DISCORD_WEBHOOK`, `SLACK_WEBHOOK_URL`: a webhook URL carries its token in the path",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "JWT",
        why: "a JSON web token, `ACME_JWT`, `jwt`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "BEARER",
        why: "a bearer credential named for its scheme, `ACME_BEARER`",
    },
    RedactRule {
        shape: Shape::Anywhere,
        needle: "EMAIL",
        why: "a login half and the human's own address: deribit's account `email`, `ACME_EMAIL`",
    },
    // ---- a suffix, or the whole name ------------------------------------------------------
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_USER",
        why: "venue LOGIN identifiers, `FXCM_DEMO_USER`; the same class as `_LOGIN`",
    },
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_LOGIN",
        why: "`DUKASCOPY_LOGIN`; bare `LOGIN` too",
    },
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_USERNAME",
        why: "the IB Gateway's login, `IBKR_DEMO_USERNAME`, and deribit's account `username`: a login \
              is sensitive (the `_USER` class); the bare `USERNAME` (the OS login) goes with it",
    },
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_IDENTIFIER",
        why: "IG's login field `IDENTIFIER`, the `_USER` class",
    },
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_PW",
        why: "IBC's `--pw=` and `ibkrPw`: the password's shortest spelling",
    },
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_PASS",
        why: "`SMTP_PASS`, `RCLONE_CONFIG_ACME_PASS`, a bare `pass`; a suffix, so `BYPASS` and \
              `PASSTHROUGH` stay",
    },
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_SIGN",
        why: "an HMAC request signature: bybit's `X-BAPI-SIGN`, okx's `OK-ACCESS-SIGN`, a `sign=` query \
              value; a suffix, so `DESIGN`, `SIGNAL` and `SIGN_QTY` stay",
    },
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_DSN",
        why: "`SENTRY_DSN` holds its key and a database DSN its password",
    },
    RedactRule {
        shape: Shape::SuffixOrBare,
        needle: "_PAT",
        why: "a personal access token, `GITHUB_PAT`; a suffix, so `KEYRING_PATH` stays",
    },
    // ---- the whole name -------------------------------------------------------------------
    RedactRule {
        shape: Shape::Whole,
        needle: "KEY",
        why: "a setting spelled exactly `key`: the `_KEY` row above needs the underscore, and \
               `key`/`setting_key` arguments are the MCP transcript's credential-shaped case",
    },
    RedactRule {
        shape: Shape::Whole,
        needle: "PK",
        why: "a setting spelled exactly `pk`, the private-key shorthand whose `_PK` row above needs \
               the underscore. Neither old table masked it (that was a gap, not a decision: \
               WIDENING only); whole-name only, so `PKG` and `PKG_CONFIG_PATH` stay unmasked",
    },
    RedactRule {
        shape: Shape::Whole,
        needle: "CST",
        why: "IG's `CST` session header, which with `X-SECURITY-TOKEN` is the logged-in session",
    },
];

/// **The STRICT predicate**: does ANY row of [`SECRET_RULES`] match this name (as it stands or as its
/// `words`), or a venue table flag it secret (`flagged_secret`)? Case-insensitive, nothing excused.
///
/// For a surface where over-masking is harmless and a miss leaks a credential: `vike-tradehub-core`'s
/// incident bundle masks its environment dump through this, and `vike-bridge-core`'s fixture sanitizer
/// its wire keys. A surface where wrongly masking a real knob breaks the operator (`config show`, the
/// write fence) asks `vike_config::is_secret` instead; do not reach for this one there, and do not reach
/// for that one in a dump nobody can re-run.
pub fn matches_secret_rule(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let words = words(name);
    SECRET_RULES.iter().any(|rule| rule.matches(&upper) || rule.matches(&words))
        || flagged_secret(name)
}

/// The name's WORDS, upper-cased and joined by `_`: every character that is not an ASCII letter or digit
/// ends a word, and so does a lower-case letter or digit followed by an upper-case one. `X-BAPI-SIGN` →
/// `X_BAPI_SIGN`, `listenKey` → `LISTEN_KEY`, `ibkrPw` → `IBKR_PW`, `--pw` → `PW`. A SHOUTING_CASE
/// name reads as itself.
fn words(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut after_lower = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
            after_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && after_lower {
            out.push('_');
        }
        after_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        out.push(c.to_ascii_uppercase());
    }
    if out.ends_with('_') {
        out.pop();
    }
    out
}

/// Does a venue table flag this whole name secret, whatever it looks like? Derived, never restated: every
/// `secret` field of a venue's key schema ([`crate::credential_schema::VENUE_KEY_SCHEMAS`]), the hub keys
/// ([`crate::credential_keys::PLATFORM_KEYS`]) and every `secret` deployment name
/// ([`crate::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID`]), so a row added there is masked with no edit
/// here.
fn flagged_secret(name: &str) -> bool {
    use crate::credential_keys::{PLATFORM_KEYS, STORE_KEYS_OUTSIDE_THE_GRID};
    use crate::credential_schema::VENUE_KEY_SCHEMAS;
    let is = |known: &str| known.eq_ignore_ascii_case(name);
    VENUE_KEY_SCHEMAS.iter().flat_map(|s| s.fields).any(|f| f.secret && is(f.field))
        || PLATFORM_KEYS.iter().any(|k| is(k))
        || STORE_KEYS_OUTSIDE_THE_GRID.iter().any(|(k, _, secret)| *secret && is(k))
}

#[cfg(test)]
#[path = "secret_names_tests.rs"]
mod secret_names_tests;
