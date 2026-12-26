//! Pure helpers of the support collector: the window's spelling, window selection, env redaction and UTC
//! stamps.

// ---- pure helpers (unit-tested) ----

/// A door's `--since`: a vike interval (`30s`, `15m`, `2h`, `1d`) and nothing else, so every door reads one
/// spelling. `0m`, `2`, `2 hours`, `2H` and `1.5h` are errors, not a zero-length window freezing an empty bundle.
///
/// # Errors
/// The words a usage error shows beside the flag.
pub fn parse_since(raw: &str) -> Result<std::time::Duration, String> {
    vike_marketdata::interval::bar_step_ms(raw)
        .map(|ms| std::time::Duration::from_millis(ms as u64))
        .ok_or_else(|| "use e.g. 30s, 15m, 2h, 1d".to_string())
}

/// Window-overlap selection: of `(label, mtime epoch-ms)` pairs, the labels whose mtime is AT OR
/// AFTER the cutoff `now_ms - since_ms` (inclusive; saturating, so a huge window cannot overflow).
///
/// Sound because the stores are append-only and time-ordered: a file whose LAST write precedes the
/// cutoff holds no record in the window, and one straddling it is kept (extra context is fine).
/// Generic: selects journal segments AND trace-log files.
pub fn select_overlapping<T: Clone>(items: &[(T, i64)], now_ms: i64, since_ms: i64) -> Vec<T> {
    let cutoff = now_ms.saturating_sub(since_ms);
    items.iter().filter(|(_, mtime)| *mtime >= cutoff).map(|(t, _)| t.clone()).collect()
}

/// Sort an environment dump by key and mask every secret-shaped value
/// ([`vike_venues::secret_names::matches_secret_rule`]) WHOLLY: `<set>` (`vike_config::redact::SET`), or
/// `<unset>` for an empty one, the words `config show` prints. No fingerprint: a tail of four characters
/// is a four-character secret whole, and two thirds of a six-character one. Which names are
/// secret-shaped is `vike-venues`' one rule table, shared with `config show` and the MCP
/// transcript: this module spells no list of its own. It calls the STRICT predicate, not
/// `is_secret`: that one excuses a few flag/count/path names so `config show` stays readable, but a
/// bundle is pasted into issues and over-masking a harmless knob costs nothing here. Pure over a
/// slice, so tests never touch the process env.
pub fn redact_env(vars: &[(String, String)]) -> Vec<(String, String)> {
    use vike_config::redact::{SET, UNSET};
    use vike_venues::secret_names::matches_secret_rule;
    let mut out: Vec<(String, String)> = vars
        .iter()
        .map(|(k, v)| match matches_secret_rule(k) {
            true if v.is_empty() => (k.clone(), UNSET.to_string()),
            true => (k.clone(), SET.to_string()),
            false => (k.clone(), v.clone()),
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Epoch-ms → `YYYYMMDDThhmmssZ`, the filesystem-safe bundle directory stamp. (The manifest's human
/// fields take the dashed millisecond form, `vike_model::time::epoch_ms_to_utc_timestamp_ms`.)
pub fn utc_stamp_compact(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = vike_model::time::utc_parts(ms);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}
