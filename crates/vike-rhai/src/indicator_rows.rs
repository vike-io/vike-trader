//! The indicators a Rhai strategy can call, as rows: the BUILT-IN catalog and the user's own installed
//! files. `crates/vike-trader/src/cmd/indicators.rs`'s `run` answers a human, and the backtesthub's
//! `StrategyCatalog` answers MCP's `list_indicators` (and a Studio) with the rows of the server that runs
//! the strategy; both call [`bound_metas`] and [`user_rows`] and render [`detail_row`] and
//! [`user_detail_row`], so the two surfaces cannot disagree about what is callable — which is the only
//! property that matters here, because the cost of being wrong is silent. It lives in the Rhai host, not
//! in a door's crate, because the backtesthub answers it and links no door.
//!
//! Every row is a name `crate::RHAI_INDICATORS` carries, or one reachable through a per-line
//! accessor, joined onto its `vike_indicators::registry()` metadata. Printing a registry name the
//! host does NOT bind is the defect: rhai resolves a function name when the line RUNS, so a script
//! naming an unbound indicator compiles, raises on every bar, and self-disables.

use serde_json::{Value, json};
use vike_indicators::IndicatorMeta;

/// THE derivation: every `vike_indicators::registry()` entry whose name the Rhai host binds, in
/// registry order (curated, stable — not alphabetical, so related indicators stay together).
///
/// Filtered by `crate::RHAI_INDICATORS` rather than reproducing it, so this listing follows
/// the binding automatically. `the_listing_is_exactly_the_host_bound_set` asserts BOTH directions,
/// including the one a filter hides: a bound name with no registry entry would silently vanish
/// from every roster while remaining callable.
pub fn bound_metas() -> Vec<&'static IndicatorMeta> {
    vike_indicators::registry()
        .iter()
        .filter(|m| {
            // Reachable under its BARE name, OR through at least one per-line accessor. The second
            // arm is what keeps `bollinger` in this listing: its bare name is refused (line 0 is the
            // upper band), but `bollinger_mid(20)` is callable, and a roster that omitted it would
            // tell a user that a band indicator is unreachable when it is not.
            crate::RHAI_INDICATORS.contains(&m.name) || !crate::line_accessors(m.name).is_empty()
        })
        .collect()
}

/// The category name a row reports — the `vike_indicators::Category` variant, which is also what
/// `--category` and the MCP tool's `category` argument match against. ONE spelling, so the filter
/// argument is always a value the listing itself printed.
pub fn category_name(m: &IndicatorMeta) -> String {
    format!("{:?}", m.category)
}

/// One indicator in FULL, as the machine row shared by `--json` and the MCP tool.
///
/// `params` and `outputs` are the indicator's OWN registry surface;
/// `crates/vike-rhai/src/engine/builtin.rs`'s `register_indicators` is the authority for the call shape
/// built over them (today: one form per argument count, from zero up to the parameter count, the
/// omitted ones taking the defaults printed here). Without them a caller choosing a two-parameter
/// indicator cannot know it HAS a second parameter, let alone what leaving it out means — which is
/// the class of silent wrongness this tool's narrowing was introduced to prevent.
pub fn detail_row(m: &IndicatorMeta) -> Value {
    let params: Vec<Value> = m
        .params
        .iter()
        .map(|p| json!({ "name": p.name, "default": p.default, "min": p.min, "max": p.max }))
        .collect();
    let outputs: Vec<&str> = m.outputs.iter().map(|o| o.name).collect();
    // The spelling a script actually types for each line. Absent for a single-output indicator,
    // whose bare name IS its one line; present for every multi-output one, where the bare name is
    // usually refused and the accessor is the only way in.
    let accessors: Vec<Value> = crate::line_accessors(m.name)
        .into_iter()
        .map(|(line, call)| json!({ "line": line, "call": call }))
        .collect();
    json!({
        "name": m.name,
        "pretty": m.pretty,
        "category": category_name(m),
        "params": params,
        "outputs": outputs,
        "accessors": accessors,
        // Whether the BARE name resolves. `false` with a non-empty `accessors` is the band-indicator
        // shape: reachable, but only line by line. Without this flag a consumer reading `outputs`
        // would have no way to tell `bollinger(20)` from `macd(12, 26, 9)`.
        "bare_call": crate::RHAI_INDICATORS.contains(&m.name),
    })
}

/// One indicator as the COMPACT row: the two fields a roster needs to be navigable, and what MCP's
/// `list_indicators` answers by default (`crates/vike-mcp/src/backtest_tools.rs`'s `tool_list_indicators`
/// says why).
pub fn compact_row(m: &IndicatorMeta) -> Value {
    json!({ "name": m.name, "category": category_name(m) })
}

/// Narrow `rows` to one category, or say which ones exist: `Err` is every category `rows` has, sorted.
///
/// An unknown category is an ERROR that names the alternatives rather than an empty listing: an
/// empty answer to `--category momentumm` is indistinguishable from "this build binds nothing in
/// that family", and the second reading is the one that sends somebody hunting through a config.
/// The door words it (`vike_client::refusals::RefusalClientIndicatorList`, both doors').
pub fn filter_by_category(
    rows: &[&'static IndicatorMeta],
    category: &str,
) -> Result<Vec<&'static IndicatorMeta>, Vec<String>> {
    let wanted = category.trim();
    let hit: Vec<&'static IndicatorMeta> =
        rows.iter().copied().filter(|m| category_name(m).eq_ignore_ascii_case(wanted)).collect();
    if hit.is_empty() {
        let mut known: Vec<String> = rows.iter().map(|m| category_name(m)).collect();
        known.sort_unstable();
        known.dedup();
        return Err(known);
    }
    Ok(hit)
}

/// One bound indicator by exact name, or which of the two ways it misses: `Err(Some(why))` a real
/// registry indicator the host binds under no spelling (the host's own reason), `Err(None)` no
/// indicator of that name.
///
/// "Not in the registry at all" and "a real indicator this host does not bind" are different
/// mistakes with different repairs, and collapsing them into one message is how somebody spends an
/// afternoon on a typo. The door words both (`vike_client::refusals::RefusalClientIndicatorList`).
pub fn find_bound(name: &str) -> Result<&'static IndicatorMeta, Option<&'static str>> {
    let name = name.trim();
    if let Some(m) = bound_metas().into_iter().find(|m| m.name == name) {
        return Ok(m);
    }
    // So an advertising surface can say WHY a real indicator is missing instead of silently
    // omitting it. MCP's `list_indicators` says the same over the server's `held_back`.
    Err(vike_indicators::get(name).map(|_| held_reason(name)))
}

/// `name(param=default, …)` — the FULL call form, with the indicator's own defaults spelled out.
///
/// Spelling every parameter is what makes the listing worth reading: the host registers one form
/// per argument count, from zero (all defaults) up to the full list, so this row is simultaneously
/// the widest call and the answer to "what do the ones I leave out become".
pub fn call_form(m: &IndicatorMeta) -> String {
    let params: Vec<String> =
        m.params.iter().map(|p| format!("{}={}", p.name, fmt_number(p.default))).collect();
    format!("{}({})", m.name, params.join(", "))
}

/// A parameter default, without the trailing `.0` that makes a period look like a tolerance.
pub fn fmt_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{v:.0}") } else { format!("{v}") }
}

/// One installed USER indicator (`user_data/indicators/<name>.rhai`), as both doors list it: the name a
/// script calls, the `param(name, default)` knobs the file itself declares, and which SPELLINGS of it
/// resolve. A user indicator is callable by the same spelling as a built-in, so a door that listed only
/// [`bound_metas`] would call the author's own indicator not callable.
///
/// A struct rather than a bare `&str` so the human block and the machine row are built from ONE
/// value — and so the tests can drive both with a synthetic row instead of installing into the
/// process, which is a `OnceLock` shared by every test in a binary.
#[derive(Debug, Clone, PartialEq)]
pub struct UserRow {
    /// The name a script calls, the file's own.
    pub name: &'static str,
    /// The file's `param(name, default)` knobs, `(name, default)`, in declaration order.
    pub params: Vec<(&'static str, f64)>,
    /// The CALLABLE per-line spellings, `(line, function)`, in the file's declaration order —
    /// EMPTY for a single-output file, exactly as `crate::line_accessors` is for a
    /// single-output built-in.
    pub accessors: Vec<(String, String)>,
    /// Whether the BARE name resolves. `false` with a non-empty [`UserRow::accessors`] is the band
    /// shape: reachable, but only line by line.
    pub bare_call: bool,
}

/// THE derivation for the user's own indicators, `vike-trader indicators`' and MCP's `list_indicators`':
/// whatever a binary installed at startup (`crate::installed_user_indicators`), each joined to its
/// own declared knobs and to the spellings that actually resolve.
///
/// Empty when nothing was installed — which is both the fresh-install state and every case where
/// the program found no project.
///
/// ⚠ This reads PROCESS state, not a directory. `crate::load_and_install_user_indicators` did the I/O
/// once, at the composition root, before any verb or request ran; a listing that re-scanned the folder
/// could print an indicator this process never installed and therefore cannot call.
pub fn user_rows() -> Vec<UserRow> {
    crate::installed_user_indicators()
        .into_iter()
        .map(|name| UserRow {
            name,
            params: crate::installed_user_indicator_params(name),
            accessors: crate::installed_user_line_accessors(name),
            bare_call: crate::installed_user_bare_call(name),
        })
        .collect()
}

/// One user indicator as a machine row, `vike-trader indicators --json`'s `user_indicators` and MCP's.
///
/// ⚠ Deliberately NOT [`detail_row`]'s shape. There is no `category` (there is nothing to file it
/// under), no `pretty` label and no `outputs` list — spelling those as empty or null would tell a
/// consumer the fields exist and happen to be blank. What it carries instead is `source`: the
/// provenance that makes this a different kind of thing from a shipped built-in.
///
/// ⚠ `accessors` and `bare_call` ARE here, and carry [`detail_row`]'s meaning exactly, because a
/// user file declaring `fn outputs()` has the same two-families-of-name shape a multi-output
/// built-in does. Without them a consumer reading `name` would type a call that raises on every
/// bar. `outputs` stays absent because this row already determines it: the accessor lines ARE the
/// output lines, and an empty `accessors` means the one line is the file's own name.
pub fn user_detail_row(r: &UserRow) -> Value {
    user_row_json(r.name, r.params.iter().copied(), &r.accessors, r.bare_call)
}

/// [`user_detail_row`]'s row over its parts, for a set a run holds too (`crate::UserIndicators::detail_rows`), whose
/// names are not `'static` as an installed [`UserRow`]'s are.
pub(crate) fn user_row_json<'a>(
    name: &str,
    params: impl Iterator<Item = (&'a str, f64)>,
    accessors: &[(String, String)],
    bare_call: bool,
) -> Value {
    let params: Vec<Value> = params.map(|(n, d)| json!({ "name": n, "default": d })).collect();
    let accessors: Vec<Value> =
        accessors.iter().map(|(line, call)| json!({ "line": line, "call": call })).collect();
    json!({
        "name": name,
        "params": params,
        "accessors": accessors,
        "bare_call": bare_call,
        "source": "users/local/indicators",
    })
}

/// Every registry indicator [`bound_metas`] leaves out, `(name, why)` in registry order, each with the
/// reason [`find_bound`] gives: the half of the backtesthub's `StrategyCatalog` that says why a real
/// indicator is not callable.
pub fn held_back() -> Vec<(String, String)> {
    let bound = bound_metas();
    vike_indicators::registry()
        .iter()
        .filter(|m| !bound.iter().any(|b| b.name == m.name))
        .map(|m| (m.name.to_string(), held_reason(m.name).to_string()))
        .collect()
}

/// Why the host binds a registry indicator under no spelling: its OWN reason, never a paraphrase
/// (`crate::unbound_reason` is exported for exactly this). The fallback is unreachable while every
/// exclusion carries a reason, and is a sentence rather than a panic because a listing is not worth
/// aborting.
fn held_reason(name: &str) -> &'static str {
    crate::unbound_reason(name).unwrap_or("this build's Rhai host does not register it")
}
