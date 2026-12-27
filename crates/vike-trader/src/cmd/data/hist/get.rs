//! `vike-trader data history get SPEC (--days N | --from/--to) [--limit N] [--format table|json|jsonl]`
//! — BOUNDED ROWS TO STDOUT, the surface design's §8.2
//! (`docs/superpowers/specs/2026-09-20-cli-data-surface-design.md`).
//!
//! # The hole this fills
//!
//! Every competitor CLI has a row reader — `alpaca data bars`, `quantrocket history get`,
//! `gctcli gethistoriccandles`, `freqtrade list-data`. vike had none: `export` writes Parquet to a
//! LOCAL file through an engine spawn, so **there was no way to get rows out of a REMOTE store at
//! all**, in any quantity, in any format. Every other read verb in [`crate::cmd::data`] answers
//! about a store — `ls` its catalog, `gaps` its holes, `coverage` its cross-kind join, `gate` its
//! readiness. None of them shows you a PRICE.
//!
//! # ⚠ §8.2's TWO RULES ARE THE DESIGN, and both are enforced here
//!
//! **1. It refuses an unbounded request BY NAME.** A window is REQUIRED — [`Window`], built by
//! [`parse_window`], which refuses the no-window line rather than defaulting to the whole series.
//! And a default row ceiling applies, [`ROW_CEILING`], which [`parse_limit`] lets `--limit` LOWER
//! and refuses to let it exceed. **Hitting the ceiling is REPORTED, never truncated in silence** —
//! [`ceiling_note`], on every rendering.
//!
//! **2. The compute-to-data rule** — *"never pulls a raw UPSTREAM data slice across the wire"*,
//! which is why `crate::cmd::data::hist::health` refuses to run row-level checks. §8.2 answers it:
//! **printing is not compute**. This verb folds nothing, derives nothing and judges nothing; it
//! renders what the store already holds. What it must not become is a bulk extractor —
//! `data history export` is that verb, and §11's P4 puts the server-side extraction arm THERE
//! *"precisely so that a large pull never crosses this socket"*.
//!
//! # ⚠ The residual, stated because it is the interesting half
//!
//! **The WINDOW bounds what crosses the wire; the LIMIT bounds what reaches stdout.** They are not
//! the same guard, and this verb keeps them apart on purpose: it sends `Request::LoadBars` with NO
//! row `limit`, so the whole window arrives here and [`ROW_CEILING`] is applied to the `Vec` in
//! this process. ⚠ This paragraph said the request "carries a range and no row count", which has
//! been false since the wire's scan limit landed (`vike_datahub_client::FEATURE_SCAN_LIMIT`): the
//! field exists, and not sending it is a choice — the owner's, as Q4 of
//! `docs/superpowers/specs/2026-10-01-loadbars-bounded-read-design.md`.
//!
//! That choice pays for one thing, and it is worth having: because the whole window arrives, **the
//! ceiling note can say exactly how many rows were withheld** rather than "there may be more". A
//! server-side limit would have had to guess.
//!
//! A window too big for ONE reply is the server's to refuse, and it now does so BY NAME: a window
//! holding more bars than `vike_datahub::server`'s `LOAD_BARS_CEILING` — the most one 64 MiB frame
//! can carry, about half a million — is refused before the rest of it is read, and the error names
//! the ceiling and the remedy. So is a window under that ceiling whose bars, wider than the
//! ceiling's per-bar floor, still pass the frame (the server's byte cap, `fit_to_frame`). It used to
//! be read whole and then fail at the frame, which reached this verb as a dropped connection. A
//! narrower window is the fix either way.
//!
//! # ⚠ IT READS BARS, and that is a bound rather than a first instalment
//!
//! The spec is `VENUE:SYMBOL:INTERVAL` — `crate::cmd::data`'s [`super::check_spec`], the same three
//! mandatory parts `fetch` and `export` demand, because an interval is exactly what a BAR series
//! has and no tick-shaped kind does. There is no `--kind`: a quote row, a trade print and a book
//! level are three more row shapes, three more RPCs and three more renderings, and §7's own tree
//! spells this verb without one. `--kind` is therefore refused BY NAME in
//! `crate::cmd::data::hist::parse::get`'s `parse` (the `Sub::Get` arm) — and an ACCOUNT kind named there is refused with §9.3.2's
//! shared sentence FIRST, because "this plane does not serve your fills" is a fact about the plane
//! and outranks a fact about this verb's shape.
//!
//! One spec reads no bars: `VENUE:SYMBOL:funding`. Since decision 0328 the funding rate is no bar (`Bar` carries
//! prices only), so that spec answers the `kind=perp_metrics` settlements (`ScanPerpMetrics`, one row per `ts`:
//! `funding_rate`, `mark`, `premium`, `open_interest`), in `export`'s roster ([`Row`]).
//!
//! # The output forms, and why `jsonl` lands HERE
//!
//! [`Render`] is `table` | `json` | `jsonl`, and the third one is the point.
//! `crate::cmd::data`'s `UNBUILT_FORMATS` refused `jsonl` on every verb of this plane with the
//! reason *"no verb this axis reaches emits rows"* — **this is that verb**, so the refusal one
//! module up now names it as the place `jsonl` is served rather than as a phase to wait for
//! (`crate::cmd::data::ROW_VERB`, one spelling, rendered by both planes' refusals). The catalog
//! verbs still emit a CATALOG and still refuse `jsonl`, unchanged.
//!
//! ⚠ **The DEFAULT is `table` whatever stdout is**, which is the opposite of
//! `crate::cmd::data::realtime`'s `watch`. That verb follows the DESTINATION because §8.3 says so
//! for a STREAM; this one follows the PLANE, like `realtime status` — `data history ls`,
//! `data catalog ls` and `data source ls` all render `table` into a pipe, and a verb that broke
//! ranks would be the one place in `data` where `| less` answered in JSON.
//!
//! ⚠ **Under `jsonl`, STDOUT CARRIES ROWS AND NOTHING ELSE.** The counts, the ceiling note and the
//! empty note go to STDERR, so `| jq` reads a clean stream and `> rows.jsonl` is data rather than a
//! transcript of this binary's opinions — `realtime`'s rule for `watch`, applied for its reason.

use serde_json::{Value, json};
use vike_model::time::epoch_ms_to_utc_timestamp;
// ⚠ `MS_PER_DAY` is IMPORTED rather than declared, for `super::gate`'s stated reason: it is
// `crates/vike-model/src/time/mod.rs`'s constant, re-exported at that crate's root, and a local copy
// here would be a second declaration of a number the workspace already owns.
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_marketdata::{Bar, PerpMetric};
use vike_model::{MS_PER_DAY, parse_date_label, time::epoch_ms_to_utc_date};

use super::{Args, col, export, get};
use crate::cmd::data::shared::connect;
use crate::exit::CommandResult;

/// The default number of rows this verb will print, and the ceiling `--limit` may not exceed.
///
/// ⚠ **ONE number, not a default AND a maximum.** §8.2: *"a default row ceiling that `--limit` may
/// lower and may not silently exceed"* — so the default IS the ceiling, a second knob would be a
/// second thing to keep in step, and `--limit 50000` is refused BY NAME rather than clamped. A
/// silent clamp is precisely the "truncated in silence" that rule forbids, one level up: the
/// operator would believe they had asked for fifty thousand rows and received all of them.
///
/// The value is a peek rather than an extraction: a thousand rows is more than a person reads and
/// about what `| jq` stays pleasant over, and anything larger is `data history export`'s job — which
/// is where §11's server-side extraction arm belongs *"precisely so that a large pull never crosses
/// this socket"*.
pub(super) const ROW_CEILING: usize = 1000;

// ─── the SPEC ────────────────────────────────────────────────────────────────────────────────────

/// The bar series to read: one venue, one symbol, one interval.
///
/// ⚠ **All three parts are REQUIRED and the shape check is `crate::cmd::data`'s
/// [`super::check_spec`], not a second grammar.** `gate` needed its own parser because its spec is
/// a SELECTOR over what a store already holds — an optional interval, a `VENUE:@GROUP` alternative.
/// This one is an ADDRESS handed straight to `load_bars`, which takes a venue, a symbol and an
/// interval and has no other shape to express; a two-part spec here could only ever be sent as a
/// series that cannot exist. Same three parts as `fetch` and `export`, same message when they are
/// wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spec {
    pub(super) venue: String,
    pub(super) symbol: String,
    pub(super) interval: String,
}

impl Spec {
    /// The spec as the operator would have typed it — rebuilt from the parsed parts rather than
    /// echoed from the raw string, so a header line and a `--json` document cannot disagree about a
    /// trimmed part. [`super::gate::Spec::text`]'s reason, one verb over.
    pub(super) fn text(&self) -> String {
        format!("{}:{}:{}", self.venue, self.symbol, self.interval)
    }
}

/// Parse the positional spec, or refuse it with the sentence `fetch` and `export` already give.
pub(super) fn parse_spec(raw: &str) -> Result<Spec, String> {
    super::check_spec(raw)?;
    // Present by construction: `check_spec` has just held this to three non-empty parts.
    let parts: Vec<&str> = raw.split(':').map(str::trim).collect();
    Ok(Spec {
        venue: parts[0].to_string(),
        symbol: parts[1].to_string(),
        interval: parts[2].to_string(),
    })
}

// ─── the WINDOW ──────────────────────────────────────────────────────────────────────────────────

/// The bound §8.2 requires, in the two forms an operator writes it.
///
/// ⚠ **A THIRD window type in this plane, and the divergence from both siblings is the reason.**
/// `crate::cmd::data`'s `Window` carries STRINGS because a `fetch`'s bounds used to be forwarded to
/// a child that parsed them, and it refuses `--from` without `--to` because a fetch with half a
/// window would decide how much of a venue rate limit to spend. Its `ExportRange` carries strings
/// too and requires NEITHER bound. This one is resolved to epoch-ms HERE — nothing is forwarded,
/// the comparison is the store's — and it requires AT LEAST ONE bound: §7.0's own worked example is
/// `data history get binance:BTCUSDT:1h --from 2026-09-01 --limit 100`, a single `--from`.
///
/// ⚠ **A single bound is a HALF-OPEN window, and the ceiling is what makes that safe.** `--to`
/// alone leaves the start unbounded, which reads like the unbounded request §8.2 refuses — and it
/// would be, if the window were the only guard. It is not: [`ROW_CEILING`] bounds stdout whatever
/// the window says, and refusing a bound the store itself accepts would be a rule with nothing
/// behind it. What IS refused is naming no window at all, because that is an operator who has not
/// decided rather than one who has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Window {
    /// `--days N`, counting back from now. Resolved against the clock at EXECUTE time, so the
    /// parser stays pure — `crate::cmd::data`'s `parse` reads no clock and does no I/O.
    Days(i64),
    /// `--from`/`--to`, already epoch-ms. At least one is `Some` by construction.
    Range { start: Option<i64>, end: Option<i64> },
}

impl Window {
    /// The two bounds of the range `load_bars` takes, given the clock reading the CALLER made.
    ///
    /// `now` is a parameter rather than a read, which is what makes every case below testable
    /// against a fixed instant instead of against whenever the suite happened to run.
    pub(super) fn bounds(self, now: i64) -> (Option<i64>, Option<i64>) {
        match self {
            Window::Days(d) => (Some(now - d.saturating_mul(MS_PER_DAY)), Some(now)),
            Window::Range { start, end } => (start, end),
        }
    }
}

/// Build the window from the three flags, or refuse the line.
///
/// `parse_label` is `crate::cmd::data`'s own bound parser passed in, so this function stays pure and
/// this crate still owns exactly one timestamp grammar.
///
/// # Errors
///
/// No window at all (§8.2's named refusal); `--days` mixed with an explicit bound (two ways to say
/// one thing — `window_from`'s rule, kept); a non-positive or unreadable `--days`; a bound this side
/// cannot read; and an INVERTED range, refused rather than swapped for `membership_window`'s reason
/// — a range whose ends are the wrong way round has two readable meanings and picking one discards
/// half of what the operator typed.
pub(super) fn parse_window(
    days: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Window, String> {
    if days.is_some() && (from.is_some() || to.is_some()) {
        return Err("--days and --from/--to are two ways to say the same thing — pass one. \
                    `--days N` counts back from now; `--from`/`--to` name the dates."
            .to_string());
    }
    if let Some(d) = days {
        let n: i64 = d
            .trim()
            .parse()
            .map_err(|_| format!("--days {d:?} is not a whole number of days (e.g. --days 7)"))?;
        if n <= 0 {
            return Err(format!(
                "--days {n} covers no time at all, so the read would return nothing and say the \
                 store was empty. Name the window you want to look at"
            ));
        }
        // The multiply is checked at the same rung `gate::parse_require_days` checks its own: a
        // release build WRAPS, and a wrapped start bound is a window pointing into the far future
        // that quietly returns nothing.
        if n.checked_mul(MS_PER_DAY).is_none() {
            return Err(format!(
                "--days {n} does not fit: that many days is more milliseconds than a 64-bit count \
                 holds, so the start bound cannot be computed. The largest that can be asked for \
                 is {} days",
                i64::MAX / MS_PER_DAY
            ));
        }
        return Ok(Window::Days(n));
    }
    let start = bound("--from", from)?;
    let end = bound("--to", to)?;
    match (start, end) {
        (None, None) => {
            Err("get needs a window: --days N, or --from/--to (epoch-ms or YYYY-MM-DD), either of \
             which stands alone. An unbounded read of a datahub's store is what `data history export` \
             is for — this verb prints a bounded peek, and refusing to guess the bound is the \
             whole of the cost guard."
                .to_string())
        }
        (Some(f), Some(t)) if f > t => Err(format!(
            "--from ({}) is AFTER --to ({}) — an inverted window holds nothing, so the answer \
             would be an empty listing that reads exactly like an empty store. Pass them the \
             other way round.",
            epoch_ms_to_utc_date(f),
            epoch_ms_to_utc_date(t)
        )),
        _ => Ok(Window::Range { start, end }),
    }
}

/// One `--from`/`--to` bound, parsed HERE because nothing is forwarded — the same rule, and the
/// same function ([`parse_date_label`]), `crate::cmd::data`'s `membership_window` and
/// `fetch_window_ms` already follow.
fn bound(flag: &str, raw: Option<&str>) -> Result<Option<i64>, String> {
    let Some(raw) = raw else { return Ok(None) };
    parse_date_label(raw).map(Some).map_err(|e| {
        format!(
            "{flag} {raw:?} is not a timestamp this side can read ({e}). `get` bounds the READ \
             rather than forwarding the text, so the bound is parsed here: epoch-ms, or YYYY-MM-DD"
        )
    })
}

// ─── the CEILING ─────────────────────────────────────────────────────────────────────────────────

/// Resolve `--limit`, or refuse it — §8.2's *"may LOWER and may not silently exceed"*.
pub(super) fn parse_limit(raw: Option<&str>) -> Result<usize, String> {
    let Some(raw) = raw else { return Ok(ROW_CEILING) };
    let n: usize = raw
        .trim()
        .parse()
        .map_err(|_| format!("--limit {raw:?} is not a whole number of rows (e.g. --limit 100)"))?;
    if n == 0 {
        return Err(
            "--limit 0 asks for no rows at all, which is a read that cannot tell you anything and \
             reads exactly like an empty store. Omit the flag for the default, or name the number \
             of rows you want to see"
                .to_string(),
        );
    }
    if n > ROW_CEILING {
        return Err(format!(
            "--limit {n} is above this verb's ceiling of {ROW_CEILING} rows, and the ceiling is \
             not clamped silently — you would believe you had received {n}. `get` prints a \
             BOUNDED peek; `vike-trader data history export SPEC --out FILE` writes the whole slice, \
             which is the verb bulk extraction belongs to"
        ));
    }
    Ok(n)
}

/// What was withheld, said out loud — §8.2's *"hitting the ceiling is reported, never truncated in
/// silence"*.
///
/// `None` when nothing was withheld; a note that fires on every run stops being read.
///
/// ⚠ It names the EXACT count rather than "there may be more", and that is only possible because
/// the whole window crosses the wire — the residual this module's doc states, paying for something.
pub(super) fn ceiling_note(returned: usize, limit: usize, defaulted: bool) -> Option<String> {
    let withheld = returned.checked_sub(limit).filter(|n| *n > 0)?;
    let how = if defaulted {
        format!("the default ceiling of {limit} rows")
    } else {
        format!("the --limit {limit} you named")
    };
    Some(format!(
        "note: {withheld} more rows are in this window and are NOT shown — the answer was cut to \
         {how}. Narrow the window, raise --limit (up to {ROW_CEILING}), or write the whole slice \
         with `vike-trader data history export`."
    ))
}

/// What an EMPTY answer means, and — the half that matters — what it does not.
///
/// ⚠ **Two different facts arrive as the same empty `Vec` and this verb cannot tell them apart.**
/// `load_bars` answers with no rows both for a series the store has never held and for a series it
/// holds nothing of in THIS window, and nothing on the wire distinguishes them. Printing "no rows"
/// alone would let an operator read a typo'd symbol as a gap in their data — so the note states
/// both readings and names the verb that answers the first.
pub(super) fn empty_note(spec: &Spec) -> String {
    format!(
        "no bars for {} in that window. That is ONE of two facts and this verb cannot tell them \
         apart: the series is not in this store, or it holds nothing between those bounds. \
         `vike-trader data history ls --venue {} --name {}` answers the first.",
        spec.text(),
        spec.venue,
        spec.symbol
    )
}

// ─── the RENDERINGS ──────────────────────────────────────────────────────────────────────────────

/// HOW the rows are rendered.
///
/// A type of this verb's own rather than `crate::cmd::data`'s `Format`, for
/// `crate::cmd::data::realtime`'s stated reason: that axis is the CATALOG verbs' (`ls`, `catalog`,
/// `source`), it is right to refuse `jsonl` there, and widening it would make `data catalog ls
/// --format jsonl` valid for a verb that emits no rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Render {
    /// Aligned columns and the notes, for a person. The DEFAULT — see the module doc for why this
    /// verb follows the PLANE rather than the destination.
    Table,
    /// ONE JSON document: the request, the resolved window, the counts and the rows.
    Json,
    /// ONE JSON object per ROW, newline-separated. The pipeline form, and the reason this verb is
    /// where `jsonl` lands at all.
    Jsonl,
}

/// The formats §8.2 names for this verb and this verb does not serve, with what each is waiting on
/// — the same choice `crate::cmd::data`'s `UNBUILT_FORMATS` makes, for the same reason: an operator
/// who typed one has read the design, and "unknown format" would send them to check their spelling.
/// ⚠ **The `csv` row's reason was FALSIFIED by `data history export --addr --format csv` and is
/// replaced rather than dropped.** It read *"a header row, a quoting rule and a null spelling are
/// three decisions nothing in this workspace has made yet"* — [`super::export`] makes all three
/// (`csv_header`, `csv_field`, `csv_line`, each arguing its own). So the value is no longer
/// unwritten anywhere; what is still true is that it is a FILE format and this verb PRINTS, which
/// is the same reason `parquet` has always given. The two rows now say one thing, and the verb that
/// writes both is named once ([`super::FILE_VERB`]).
const UNSERVED_RENDERS: &[(&str, &str)] = &[
    (
        "csv",
        "it is a FILE format rather than something to print — `--format jsonl | jq -r` builds one \
         to whatever shape a pipeline needs, and the verb that WRITES a csv file out of a store is",
    ),
    (
        "parquet",
        "it is a FILE format rather than something to print, and the verb that writes one is",
    ),
];

/// Parse a `--format` value for THIS verb, or refuse it with the reason that fits.
pub(super) fn parse_render(value: &str) -> Result<Render, String> {
    match value {
        "table" => Ok(Render::Table),
        "json" => Ok(Render::Json),
        "jsonl" => Ok(Render::Jsonl),
        "" => Err("--format was given an EMPTY value. Name `table` (the default), `json` (one \
                   document) or `jsonl` (one object per row)."
            .to_string()),
        other => {
            if let Some((_, why)) = UNSERVED_RENDERS.iter().find(|(name, _)| *name == other) {
                // ⚠ The verb is RENDERED from `super::FILE_VERB` rather than typed into each row,
                // which is why both rows' reasons now END on the word "is" — three copies of a
                // verb name is exactly the drift `super::ROW_VERB` exists to have prevented once.
                return Err(format!(
                    "`--format {other}` is not served by `get`: {why} {}. This verb renders \
                     `table` (the default), `json` and `jsonl`.",
                    super::FILE_VERB
                ));
            }
            Err(format!("unknown `--format {other}` (table | json | jsonl)"))
        }
    }
}

/// The rendering a line actually gets: what `--format` named, else what `--json` is shorthand for,
/// else the plane's default.
///
/// ⚠ The `--json` CONTRADICTIONS are not refused here — `crate::cmd::data`'s `parse` refuses both
/// of them above this call (`--format table` and `--format jsonl`), in the one place that spells
/// those sentences for every verb of the group. A second refusal here would be a second wording of
/// one rule. So `json_flag` reaching this function is only ever the SHORTHAND, never a
/// disagreement.
pub(super) fn render_for(format: Option<&str>, json_flag: bool) -> Result<Render, String> {
    match format {
        Some(raw) => parse_render(raw),
        None if json_flag => Ok(Render::Json),
        None => Ok(Render::Table),
    }
}

/// One bar as a JSON object — the row shape BOTH machine forms use.
///
/// ⚠ **The identity is repeated on every row, and that is deliberate.** `realtime watch` does the
/// opposite (its key goes to stderr once), because a live tape is one subscription per invocation.
/// A ROW form is meant to be concatenated: `get a … --format jsonl >> rows.jsonl` then `get b …`
/// produces a file whose rows are indistinguishable unless each carries its series. Three repeated
/// strings buy a self-describing stream.
///
/// ⚠ **`vike_marketdata::Bar` is NOT serialized wholesale**, though it derives `Serialize` and that
/// would be one line. Its `symbol` field is *"attached by the engine dispatch"* and a store read
/// leaves it `None`, so echoing the struct would put a null `symbol` on every row of a verb whose
/// document already names one — a field that means "not applicable here" wearing the spelling of
/// "unknown". A bar carries prices only (decision 0328), so every other field is always present.
pub(super) fn json_row(spec: &Spec, bar: &Bar) -> Value {
    json!({
        "venue": spec.venue,
        "symbol": spec.symbol,
        "interval": spec.interval,
        "timestamp": bar.timestamp,
        "timestamp_utc": epoch_ms_to_utc_timestamp(bar.timestamp),
        "open": bar.open,
        "high": bar.high,
        "low": bar.low,
        "close": bar.close,
        "volume": bar.volume,
    })
}

/// A row this verb prints: a bar, or, for a `VENUE:SYMBOL:funding` spec, a funding settlement (decision 0328: the
/// rate lives in `kind=perp_metrics` and `Bar` carries prices only, so a bar read of the label answers nothing).
pub(super) trait Row {
    /// The `--format json` document's key for its rows.
    const KEY: &'static str;
    /// The row as one JSON object, the `jsonl` line.
    fn json(&self, spec: &Spec) -> Value;
}

impl Row for Bar {
    const KEY: &'static str = "bars";
    fn json(&self, spec: &Spec) -> Value {
        json_row(spec, self)
    }
}

/// `export`'s roster (`super::export::funding_cells`), so the two verbs describe one settlement alike, as they do a bar.
impl Row for PerpMetric {
    const KEY: &'static str = "rows";
    fn json(&self, spec: &Spec) -> Value {
        let spec = export::Spec {
            venue: spec.venue.clone(),
            symbol: spec.symbol.clone(),
            interval: Some(spec.interval.clone()),
        };
        export::cells_json(&export::funding_cells(&spec, self))
    }
}

/// The `--format json` document.
///
/// ⚠ It carries `returned` BESIDE `shown`, which is the machine form of [`ceiling_note`]: a
/// consumer folding these rows has to be able to tell a complete answer from a cut one, and a bare
/// array cannot say which it is. `truncated` is derived from the two rather than being a third
/// independent field for them to disagree with.
///
/// ⚠ **[`empty_note`] has NO field counterpart in the counts, so it gets one of its own.** The
/// ceiling fact is fully carried by `returned`/`shown`/`truncated`; the EMPTY fact is not — a
/// document reading `returned: 0, shown: 0, bars: []` states one of two readings and cannot say
/// which, which is precisely the misreading that function exists to prevent. It shipped stated
/// nowhere under this rendering: not as a field, not on stderr, while the equally machine-facing
/// `jsonl` form put it on stderr. So `note` is present exactly when the answer is empty — a
/// sometimes-absent key, because a note that fires on every run stops being read.
pub(super) fn json_doc<T: Row>(
    subcommand: &str,
    addr: &str,
    spec: &Spec,
    bounds: (Option<i64>, Option<i64>),
    limit: usize,
    returned: usize,
    shown: &[T],
) -> String {
    let mut doc = json!({
        // ⚠ A PARAMETER, never a literal. `crate::cmd::data`'s four sibling renderers each typed
        // the verb name in, so the group split renamed `list` -> `ls` in the CLI while their
        // documents kept saying the old word — four copies of one fact, found by the rename rather
        // than by reading. The caller passes `Sub::as_str()`.
        "subcommand": subcommand,
        "addr": addr,
        "spec": {
            "text": spec.text(),
            "venue": spec.venue,
            "symbol": spec.symbol,
            "interval": spec.interval,
        },
        "window": {
            "from_ts": bounds.0,
            "to_ts": bounds.1,
            "from_date": bounds.0.map(epoch_ms_to_utc_date),
            "to_date": bounds.1.map(epoch_ms_to_utc_date),
        },
        "limit": limit,
        "returned": returned,
        "shown": shown.len(),
        "truncated": returned > shown.len(),
    });
    let fields = doc.as_object_mut().expect("the literal above is an object");
    fields.insert(T::KEY.to_string(), shown.iter().map(|r| r.json(spec)).collect());
    if returned == 0 {
        fields.insert("note".to_string(), json!(empty_note(spec)));
    }
    serde_json::to_string_pretty(&doc)
        .expect("a tree of strings, numbers, bools and nulls; serialization is total")
}

/// A price or a size, printed ROUND-TRIP EXACT rather than rounded to a column width.
///
/// ⚠ Rounding here would print a number the store does not hold, in a verb whose whole product is
/// the number. A wide value makes the column wide; that is the correct trade for a peek at data,
/// and it is the reading-side twin of the discipline
/// `crates/vike-bridge-core/tests/wire_quantizer_probe.rs` gates on the writing side — where one
/// ULP of rounding becomes a whole tick on the wire.
fn number(v: f64) -> String {
    format!("{v}")
}

/// One column EVERY bar has: its header, and the cell it reads.
///
/// An alias rather than the tuple spelled at each site, because `clippy::type_complexity` refuses
/// the bare form — and the alias earns its place beyond silencing that: it is where the SHAPE of a
/// column is stated once for the roster below.
type CoreColumn = (&'static str, fn(&Bar) -> f64);

/// The five columns EVERY bar has.
///
/// Function pointers rather than a match per column, so the header roster and the cell roster are
/// one list and cannot go out of step — the failure a hand-aligned table makes silently, by
/// printing a `HIGH` header over the `low` value.
const CORE_COLUMNS: [CoreColumn; 5] = [
    ("OPEN", |b: &Bar| b.open),
    ("HIGH", |b: &Bar| b.high),
    ("LOW", |b: &Bar| b.low),
    ("CLOSE", |b: &Bar| b.close),
    ("VOLUME", |b: &Bar| b.volume),
];

/// The human table: a header, one line per bar, and nothing else. The NOTES are the caller's — see
/// [`ceiling_note`] and [`empty_note`] — because under `jsonl` they go to a different stream.
pub(super) fn table_lines(spec: &Spec, bars: &[Bar]) -> Vec<String> {
    // The cells first, then the widths, then the render — so every width is measured against the
    // exact string that will be printed rather than against a second formatting of the same value.
    let headers: Vec<&str> =
        std::iter::once("TS (UTC)").chain(CORE_COLUMNS.iter().map(|(h, _)| *h)).collect();
    let rows: Vec<Vec<String>> = bars
        .iter()
        .map(|b| {
            std::iter::once(epoch_ms_to_utc_timestamp(b.timestamp))
                .chain(CORE_COLUMNS.iter().map(|(_, get)| number(get(b))))
                .collect()
        })
        .collect();
    table(spec, &headers, &rows)
}

/// The funding settlements' table ([`Row`]'s `PerpMetric`): a metric no producer set is a blank cell, never `0`.
pub(super) fn funding_table_lines(spec: &Spec, rows: &[PerpMetric]) -> Vec<String> {
    let cell = |v: Option<f64>| v.map(number).unwrap_or_default();
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                epoch_ms_to_utc_timestamp(r.ts),
                cell(r.funding_rate),
                cell(r.mark),
                cell(r.premium),
                cell(r.open_interest),
            ]
        })
        .collect();
    table(spec, &["TS (UTC)", "FUNDING_RATE", "MARK", "PREMIUM", "OPEN_INTEREST"], &rows)
}

/// `headers` over `rows` (the first column a label, the rest numbers), under the series' title line.
fn table(spec: &Spec, headers: &[&str], rows: &[Vec<String>]) -> Vec<String> {
    let widths: Vec<usize> =
        headers.iter().enumerate().map(|(i, h)| col(h, rows.iter().map(|r| r[i].len()))).collect();

    // The timestamp is LEFT-aligned and every number RIGHT-aligned, the split `execute_list`'s
    // table already makes: a label reads down its left edge, a number down its decimal point.
    let render = |cells: &[String]| -> String {
        let mut line = format!("{:<w$}", cells[0], w = widths[0]);
        for (cell, w) in cells[1..].iter().zip(&widths[1..]) {
            line.push_str(&format!("  {cell:>w$}", w = *w));
        }
        line
    };
    let header: Vec<String> = headers.iter().map(|h| (*h).to_string()).collect();
    let mut out = vec![format!("{} — {} rows", spec.text(), rows.len()), render(&header)];
    for row in rows {
        out.push(render(row));
    }
    out
}

/// `data history get SPEC …` — read one bar series' rows over a bounded window and print them.
///
/// ⚠ **The ONE wire call is [`vike_datahub_client::DatahubClient::load_bars`]** (or
/// [`vike_datahub_client::DatahubClient::load_bars_sourced`] for a `--lane` lane). [`Scope::Read`]
/// because this reads: `crates/vike-datahub-client/src/proto/verbs.rs`'s `required_scope` puts
/// `LoadBars` beside `Inventory` and `SeriesGaps`, which is the same scope every other read verb
/// here asks for.
///
/// ⚠ **Which stream carries the NOTES depends on the rendering, and that is the contract rather
/// than a preference.** Under `jsonl`, stdout is rows and only rows — a `| jq` must not have to
/// strip our prose and a `> rows.jsonl` must be data — so the counts and the disclosures go to
/// stderr. Under `table` they are part of the answer a person is reading, and under `json` they
/// are FIELDS of the one document, which is why that form prints no note to either stream. Same
/// split `realtime`'s `watch` makes, for the same reason.
///
/// ⚠ **"FIELDS" covers BOTH disclosures, and it once covered only one.** The ceiling is
/// `returned` beside `shown`; the EMPTY reading is [`get::json_doc`]'s `note`, which that function
/// grew because nothing in the counts can say which of the two facts an empty answer is. Until it
/// did, a `--json` run over a typo'd symbol printed `returned: 0, bars: []` and exited 0 with
/// NOTHING on either stream, while the equally machine-facing `jsonl` arm below put the same note
/// on stderr — two machine forms disagreeing about whether the ambiguity is worth stating.
pub(super) fn execute_get(args: &Args, keys: Option<&HubKeys>) -> CommandResult<()> {
    let g = args.get.as_ref().expect("`parse` builds a GetArgs for every Sub::Get");
    // The clock is read HERE rather than in `parse`, which is pure — see [`GetArgs`].
    // `vike_model::now_ms` is the workspace's one sanctioned read and this crate already
    // makes several, so this adds no `crates/vike-ops/tests/architecture/clock_pin.rs` row.
    let bounds = g.window.bounds(vike_model::now_ms());
    let mut client = connect(&args.addr, args.hub_proxy, keys, Scope::Read)?;
    // A server-side `Response::Error` and a protocol desync both arrive as `Err(String)` and both
    // stay on the run-failure rung: once the connection is open, a failure is the request's and not
    // the connection's — the ladder the whole read half follows.
    let range = vike_data::TimestampRange { start: bounds.0, end: bounds.1 };
    if export::is_funding(Some(&g.spec.interval)) {
        // decision 0328: the rate lives in `kind=perp_metrics`, read as its settlements (one row per `ts`, each field
        // from the producer that set it); `parse` refused a `--lane` on it, a lane being a bar series' own.
        let rows = client.scan_perp_metrics(&g.spec.venue, &g.spec.symbol, range, None)?;
        let rows = vike_data::perp_metrics_log::funding_rows(&rows);
        print_rows(args, g, bounds, &rows, funding_table_lines);
        return Ok(());
    }
    let bars = match &g.source {
        Some(lane) => client.load_bars_sourced(
            &g.spec.venue,
            lane,
            &g.spec.symbol,
            &g.spec.interval,
            range,
            None,
        ),
        None => client.load_bars(&g.spec.venue, &g.spec.symbol, &g.spec.interval, range, None),
    }?;
    print_rows(args, g, bounds, &bars, table_lines);
    Ok(())
}

/// Print `rows`, the answer of [`execute_get`]'s one read, in the rendering `--format` chose, `table` drawing them.
fn print_rows<T: Row>(
    args: &Args,
    g: &super::GetArgs,
    bounds: (Option<i64>, Option<i64>),
    rows: &[T],
    table: fn(&Spec, &[T]) -> Vec<String>,
) {
    let returned = rows.len();
    // ⚠ §8.2's ceiling, applied HERE and STILL applied here now that the wire HAS a row cap
    // (`vike_datahub_client::FEATURE_SCAN_LIMIT`). Pushing it down would be the obvious move and
    // it is the wrong one: the cap's whole purpose is to bound a FRAME, so a capped read returns
    // a page and cannot say how many rows the store holds. `returned` is that real total, and it
    // is what lets the disclosure below name an exact number rather than "there may be more".
    // The residual the client-side ceiling leaves is in [`get`]'s module doc, unchanged.
    let shown = &rows[..returned.min(g.limit)];

    match g.render {
        get::Render::Json => {
            let doc = get::json_doc(
                // DERIVED from the verb, never re-typed — the correction `universe_json` carries.
                args.sub.as_str(),
                &args.addr,
                &g.spec,
                bounds,
                g.limit,
                returned,
                shown,
            );
            println!("{doc}");
        }
        get::Render::Jsonl => {
            for row in shown {
                println!("{}", row.json(&g.spec));
            }
            // STDERR, so stdout is the tape. Both notes, because a pipeline reader has exactly the
            // same two questions a person does: was this cut, and does empty mean absent.
            if returned == 0 {
                eprintln!("{}", get::empty_note(&g.spec));
            }
            if let Some(note) = get::ceiling_note(returned, g.limit, g.limit_defaulted) {
                eprintln!("{note}");
            }
        }
        get::Render::Table => {
            if returned == 0 {
                println!("{}", get::empty_note(&g.spec));
            } else {
                for line in table(&g.spec, shown) {
                    println!("{line}");
                }
            }
            if let Some(note) = get::ceiling_note(returned, g.limit, g.limit_defaulted) {
                println!("{note}");
            }
        }
    }
}

#[path = "get_tests.rs"]
#[cfg(test)]
mod get_tests;
