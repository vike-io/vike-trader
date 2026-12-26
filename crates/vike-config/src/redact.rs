//! **Which SETTINGS names may not have their value printed** — the excused half of the one classifier.
//!
//! The rule table and its STRICT predicate are `vike-venues`' (`crates/vike-venues/src/secret_names.rs`'s
//! `SECRET_RULES` and `matches_secret_rule`, down from this file on 2026-11-25 so the fixture sanitizer
//! below the bridges could ask it too; its module doc carries the argument). This module keeps what is
//! about settings:
//!
//! - [`is_secret`] / [`is_secret_key`] are the strict predicate MINUS the few non-credentials
//!   [`NOT_SECRET`] excuses by exact name. Use them where wrongly masking a real knob breaks the
//!   operator: `config show` and [`crate::boot`] (a settings value), [`crate::write`]'s credential
//!   fence (a settings key) and the tradehub's settings-write audit. [`is_secret`] takes an
//!   environment-variable / registry name; [`is_secret_key`] takes a dotted settings key and asks
//!   about its leaf. Where over-masking is harmless and a miss leaks (`vike-support`'s support bundle,
//!   whose environment dump is sent to support, and the MCP agent transcript, on by default since
//!   decision 0306) the strict predicate is asked directly.
//!
//! Every exemption is therefore a name the strict predicate STILL masks
//! (`every_excused_name_is_still_masked_by_the_strict_predicate`), so a surface on the strict side
//! masks everything it ever did.
//!
//! A second copy of a SECURITY table is the one kind of duplication this tree cannot afford, and there
//! WERE two: this crate's suffix table and the incident bundle's substring list disagreed in both
//! directions (`FXCM_DEMO_USER` printed verbatim in a bundle, `ACME_LIVE_PK` not caught here). The
//! table is their UNION, and the monotonicity tests in `redact_tests.rs` carry both old lists
//! verbatim: the strict predicate must mask every name either one masked, and [`is_secret`] every
//! such name except the [`NOT_SECRET`] ones, which the tests name explicitly.
//!
//! The test that matters is still `vike-trader`'s: `no_settings_row_leaks` runs these shapes over the
//! REAL `vike_config::settings::SETTINGS` registry. `redact_tests.rs` adds the other half: the exact
//! set of registry names that classify as secret is pinned to a list, so a new setting whose name
//! happens to contain a needle fails loudly and is decided on purpose.
//!
//! …and the two WORDS a redacted row prints ([`SET`] / [`UNSET`]) live here for the same reason the
//! excuses do. They are the vocabulary of that decision, not a second table — an operator comparing
//! a `config show` row against a daemon's boot block is reading one fact, and two surfaces that
//! spelled it differently would make the same value look like two.

use vike_venues::secret_names::matches_secret_rule;

/// **The one place a SETTINGS name is excused**, by EXACT name (lower case, compared
/// case-insensitively), each with the reason its value is not a credential. These are names a
/// `SECRET_RULES` substring row swallows although their value is a flag, a count or a path; masking
/// them would print `<set>` for `VIKE_NO_LIVE_KEYS` in `config show` and REFUSE `config set
/// flags.allow_withdraw_keys` at the credential fence.
///
/// Spelled in lower case on purpose: the literal sweep in `vike-ops` reads an env-shaped
/// SHOUTING_CASE string in a `src/` file as a READ of that variable by this crate.
///
/// The excuses apply to [`is_secret`] / [`is_secret_key`] ONLY. The strict predicate ignores
/// this table, so the incident bundle's environment dump still masks every one of these names.
/// Adding a row unmasks a name on the `config show` / write-fence side, so it needs a reason a
/// reviewer can check against the registry or the `Flags` field. `redact_tests.rs` holds four
/// properties: each row is a name the registry declares or a settings key's leaf; each row would
/// otherwise be swallowed by a rule (a stale excuse fails); no row is a name this crate's former
/// suffix list masked; and the strict predicate still masks every row.
pub const NOT_SECRET: &[(&str, &str)] = &[
    (
        "vike_allow_withdraw_keys",
        "a boolean: a refused (removed) variable of the `flags.allow_withdraw_keys` row",
    ),
    ("allow_withdraw_keys", "the leaf of the `flags.allow_withdraw_keys` settings key: a boolean"),
    (
        "vike_datahub_chart_seed",
        "a boolean: a refused (removed) variable of the `flags.datahub_chart_seed` row",
    ),
    (
        "datahub_chart_seed",
        "the leaf of the `flags.datahub_chart_seed` settings key: a boolean (seed the chart with history, not an RNG or wallet seed)",
    ),
    (
        "vike_no_live_keys",
        "a boolean fence (`true` withholds the live accounts' credentials), not a credential",
    ),
    (
        "vike_credential_scope",
        "a refused (removed) variable; its value is never read, only its presence refused",
    ),
    ("vike_hold_tokens", "a test-only count of tokens to hold, not an auth token"),
    ("ctrader_token_file", "a refused (removed) variable naming a token FILE path"),
    ("poly_ws_tokens_per_socket", "a refused (removed) count of subscribed asset ids per socket"),
];

/// What a redacted row prints instead of its value: "a store or a file holds a non-empty value for
/// this". Everything else — unset, empty, or falling through to the documented default — is
/// [`UNSET`], because a secret's compile-time default is always "absent" (absent credentials ARE
/// the live gate).
pub const SET: &str = "<set>";
/// The other half of [`SET`]: nothing supplied a value.
pub const UNSET: &str = "<unset>";

/// What a redacted row prints in the DEFAULT column when the row somehow declares a non-empty
/// default. No row does today (every credential row's default is `""`), but a hardcoded credential
/// must not become printable by someone editing the table. Moved down with [`SET`]/[`UNSET`] (from
/// `crates/vike-trader/src/cmd/config.rs`, which still imports it for its env half) the day
/// [`crate::show`] joined the disclosure surfaces — same one-vocabulary argument as the other two
/// words.
pub const REDACTED: &str = "<redacted>";

/// Whether a NAME holds a credential, so its value must be masked: the strict predicate
/// (`vike_venues::secret_names::matches_secret_rule`) minus the few names [`NOT_SECRET`] excuses. By
/// name shape first, so a venue added tomorrow is masked by construction, and by the venue tables'
/// flag for what no shape can see. Case-insensitive; the argument is a whole environment-variable or
/// registry name (a dotted settings key goes through [`is_secret_key`], which takes its leaf).
pub fn is_secret(name: &str) -> bool {
    matches_secret_rule(name) && !is_excused(name)
}

/// Whether [`NOT_SECRET`] excuses this exact name.
fn is_excused(name: &str) -> bool {
    NOT_SECRET.iter().any(|(excused, _)| excused.eq_ignore_ascii_case(name))
}

/// [`is_secret`], applied to a dotted TOML key's LEAF segment: `config.log_dir` -> `log_dir`.
///
/// No settings field is credential-shaped today — credentials live in the store, not in these
/// files — so this is pure insurance, and both surfaces assert that emptiness rather than assuming
/// it. It is worth having anyway: these are settings DISCLOSURE surfaces, a `bot_token` field is
/// one PR away, and "remember to redact it" is not a mechanism. [`is_secret`] folds the case, so a
/// snake_case TOML key meets the environment's SHOUTING_CASE table without a conversion here.
pub fn is_secret_key(key: &str) -> bool {
    let leaf = key.rsplit('.').next().unwrap_or(key);
    is_secret(leaf)
}

#[path = "redact_tests.rs"]
#[cfg(test)]
mod redact_tests;
