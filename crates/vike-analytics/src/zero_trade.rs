//! `zero_trade` — the zero / near-zero-trade cause analyzer (a LEAN `FlatEquityCurveAnalysis`
//! analog). A PURE report-side composition over diagnostic counters the engine ALREADY
//! accumulates on [`TradingRecord`]; it adds NO counting to any fill lane.
//!
//! When a run closes zero trades AND its equity curve never moved off the starting cash, the bare
//! metrics table ("total_return 0%, sharpe NaN, max_drawdown 0%, …") says nothing about WHY. This
//! module turns the signals that lane already recorded — the gate-drop channel
//! (`vike_simulator::OrderBrokerSimulator::dropped`: `RiskGate` / cash-gate / volume-cap / latency refusals),
//! the stale-price wait deferrals ([`TradingRecordSimulator::stale_deferrals`]), the session-gate skips
//! ([`TradingRecordSimulator::session_deferrals`]), the strategy's warm-up requirement
//! ([`TradingRecordSimulator::warmup`]), and the raw step count ([`TradingRecord::equity_curve`] length)
//! — into a RANKED list of probable causes with actionable messages.
//!
//! OFF / inert by construction: [`ZeroTradeReport::analyze`] returns `None` for any run that
//! closed a trade OR moved equity, so a [`crate::results::TradingResults`] composed for a normal run carries
//! no diagnosis and is byte-identical to before this module existed. The analyzer only ever fires
//! on the all-zero / flat case — which is why an open-and-hold position (0 CLOSED trades but a real,
//! marked position) is deliberately NOT flagged: its equity curve moved.
//!
//! FEATURE-FREE like [`crate::results`] and `vike_backtest::search::objective`: the composition needs only
//! `serde` + `indexmap` + [`crate::record`], which is why it now lives in this vike-model-only
//! crate rather than inside vike-backtest's harness — the DataFusion-free leaf
//! crates that reuse `TradingResults` inherit the diagnosis for free.
//!
//! **No words of a refusal are made here** (decision 0078's amendment of 2026-12-13): a drop's reason is its
//! catalog id and figures (`vike_model::OrderDrop::reason`), [`group_denials`] groups by the id with the figures
//! masked, and a screen puts each row into words through `vike-errors-table`, which this crate does not link.

use serde::{Deserialize, Serialize};

use indexmap::IndexMap;
use vike_errors::{ErrorId, KeptError, KeptParam};
use vike_model::OrderDrop;

use crate::record::{TradingRecord, TradingRecordSimulator};

/// **Which cause a [`ZeroTradeCause`] is** ([`ZeroTradeCause::code`]): the stable machine tag of each cause
/// [`rank_causes`] emits. The serde form is the word (`kebab-case`), the six a `report.json` held as free text
/// before this type: `"no-data"` (no bar or tick was processed), `"warmup-shortfall"` (the warm-up outlasted the
/// data), `"orders-denied"` (every order was refused by a gate), `"stale-price"` (market orders waited for a fresh
/// print), `"session-closed"` (fills skipped, the venue was closed) and `"no-orders"` (the catch-all: nothing
/// blocked an order). A word outside the six is a decode error, never rewritten into one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ZeroTradeCauseCode {
    NoData,
    WarmupShortfall,
    OrdersDenied,
    StalePrice,
    SessionClosed,
    NoOrders,
}

/// One diagnosed probable cause of a zero-trade / flat-equity run. Its position inside
/// [`ZeroTradeReport::causes`] IS the ranking (most-probable first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ZeroTradeCause {
    /// Which of the six causes this is, written as its kebab-case word ([`ZeroTradeCauseCode`]).
    pub code: ZeroTradeCauseCode,
    /// One-line human headline.
    pub headline: String,
    /// Actionable detail — what to check or change.
    pub detail: String,
}

/// The ranked diagnosis of a zero-trade / flat-equity run. `causes` is NEVER empty (a catch-all
/// `"no-orders"` cause is emitted when nothing more specific applies) and is ordered
/// most-probable-first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ZeroTradeReport {
    pub causes: Vec<ZeroTradeCause>,
}

/// The already-accumulated signals [`rank_causes`] ranks — extracted from a [`TradingRecord`] by
/// [`ZeroTradeReport::analyze`], or built directly in a test. Nothing here is NEWLY counted: every
/// field mirrors a counter the fill lane recorded during the run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ZeroTradeInputs {
    /// Equity-curve steps = bars/ticks processed. `0` = the data slice was empty.
    pub steps: usize,
    /// Market / market-close orders the stale-price wait gate deferred
    /// ([`TradingRecordSimulator::stale_deferrals`]).
    pub stale_deferrals: u64,
    /// Fills the session gate skipped because the venue was closed
    /// ([`TradingRecordSimulator::session_deferrals`]).
    pub session_deferrals: u64,
    /// Gate-dropped orders aggregated by reason, first-seen order preserved (from
    /// [`TradingRecordSimulator::dropped`] via [`aggregate_denials`]): each row a group's label and its count. Only
    /// the counts are read here.
    pub denials: Vec<(String, u64)>,
    /// The warm-up requirement the run GATED on, in bars/ticks ([`TradingRecordSimulator::warmup`]);
    /// `0` = none. The EFFECTIVE number rather than `Strategy::warmup()` alone — an event engine
    /// gates on `max(configured floor, strategy.warmup())` — so the shortfall below is diagnosed
    /// against whichever side asked for the longer warm-up.
    pub warmup: usize,
}

/// Aggregate the raw gate-drop channel ([`TradingRecordSimulator::dropped`]) into `reason -> count`,
/// FIRST-SEEN order preserved (`IndexMap`, the repo's order-stable map — the same rule the engine's
/// own `dropped` push order follows), a reason counted by its id with its figures masked (decision 0078's
/// amendments of 2026-11-19 and 2026-12-13): "it has 0, this sells 0.0629" and "it has 0, this sells 0.0631" are
/// one reason. [`group_denials`] with no times; its details are dropped.
pub fn aggregate_denials(dropped: &[OrderDrop]) -> Vec<(String, u64)> {
    group_denials(dropped.iter().map(|drop| (drop, 1, None))).0
}

/// What a number becomes in a denial's reason template ([`denial_template`]); a `#` of the reason's own text is
/// written twice there.
pub const DENIAL_NUMBER: &str = "#";

/// How many denials of a group [`group_denials`] keeps as its [`DenialDetail::examples`].
pub const DENIAL_EXAMPLES: usize = 3;

/// **A denial's reason with its numbers lifted out** (the owner's yes of 2026-11-19, decision 0078's amendment), what
/// a text param of a typed reason and an older build's whole reason are grouped by ([`group_denials`]):
/// `reason` with every number replaced by [`DENIAL_NUMBER`], and each number's own text in order, so the words stay
/// the same and the quantities each sentence embedded become fields. A number is a run of ASCII digits with an
/// optional fraction and exponent, signed when its `-` follows no word character, that STANDS APART from its
/// neighbours: a letter, a digit, `_`, `#` or a `.` joined to a digit on either side keeps it in the words, so the
/// `27` of `BTC-27MAR26`, a version's `1.2.3` and an order tag's `long#3` stay.
///
/// ⚠ **A `#` of the reason's own text is written `##`** (an order tag, `long#3 is busy: …`, reads `long##3 is busy:
/// …`). Since no number next to a `#` is lifted, a lone `#` is always a number and `##` always the reason's own `#`,
/// so the template reads back without doubt: [`denial_sentence`] with the numbers in order gives `reason` again.
pub fn denial_template(reason: &str) -> (String, Vec<String>) {
    let b = reason.as_bytes();
    let word = |i: usize| b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'#';
    // The reason's own text, its `#` doubled.
    let words = |template: &mut String, text: &str| {
        template.push_str(&text.replace(DENIAL_NUMBER, "##"));
    };
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    // Joined to what is before `i`, or to what is from `i` on.
    let joined_before =
        |i: usize| i > 0 && (word(i - 1) || (b[i - 1] == b'.' && i > 1 && digit(i - 2)));
    let joined_after = |i: usize| i < b.len() && (word(i) || (b[i] == b'.' && digit(i + 1)));
    let digits_from = |mut i: usize| {
        while digit(i) {
            i += 1;
        }
        i
    };
    let (mut template, mut numbers, mut kept, mut i) = (String::new(), Vec::new(), 0, 0);
    while i < b.len() {
        let body = if b[i] == b'-' { i + 1 } else { i };
        if digit(body) && !joined_before(i) {
            let mut end = digits_from(body);
            if b.get(end) == Some(&b'.') && digit(end + 1) {
                end = digits_from(end + 1);
            }
            if matches!(b.get(end), Some(b'e' | b'E')) {
                let sign = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
                if digit(end + 1 + sign) {
                    end = digits_from(end + 1 + sign);
                }
            }
            if !joined_after(end) {
                words(&mut template, &reason[kept..i]);
                template.push_str(DENIAL_NUMBER);
                numbers.push(reason[i..end].to_string());
                (kept, i) = (end, end);
                continue;
            }
        }
        i += 1;
    }
    words(&mut template, &reason[kept..]);
    (template, numbers)
}

/// **The sentence a reason template and its numbers came from** ([`denial_template`]'s inverse): each lone `#` the
/// next of `numbers`, each `##` the reason's own `#`. A template with more `#`s than numbers keeps the rest as `#`.
pub fn denial_sentence(template: &str, numbers: &[String]) -> String {
    let mut out = String::with_capacity(template.len());
    let (mut numbers, mut rest) = (numbers.iter(), template);
    while let Some(at) = rest.find(DENIAL_NUMBER) {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match rest.strip_prefix(DENIAL_NUMBER) {
            Some(after) => {
                out.push_str(DENIAL_NUMBER);
                rest = after;
            }
            None => out.push_str(numbers.next().map_or(DENIAL_NUMBER, String::as_str)),
        }
    }
    out.push_str(rest);
    out
}

/// **The sentence a screen shows for one denial row** ([`group_denials`]' `(label, count)` and its
/// [`DenialDetail`]): its first example's refusal in `words` (the screen's renderer, `vike_errors_table::words_of`,
/// which this crate does not link); in a row an older build wrote, the label with that example's numbers put back
/// ([`denial_sentence`]), and with no example at all (an older server's summary) the label with `…` in each hole. A
/// refusal `words` cannot render (a newer build's id) shows the label, its id's number.
pub fn denial_row_sentence(
    label: &str,
    detail: Option<&DenialDetail>,
    words: impl Fn(&KeptError) -> Option<String>,
) -> String {
    match detail.and_then(|detail| detail.examples.first()) {
        Some(DenialExample { says: Some(says), .. }) => {
            words(says).unwrap_or_else(|| label.to_string())
        }
        Some(first) => denial_sentence(label, &first.numbers),
        None => denial_sentence(label, &vec!["…".to_string(); label.len()]),
    }
}

/// **A denial row's reason as the report's text table prints it** (its honesty block): the group's words with the
/// numbers lifted out ([`denial_template`]), the label an older build wrote, byte for byte. A typed row says its first
/// example's refusal through `words` (the binary's renderer, `vike_errors_table::words_of`, which this crate does not
/// link) and lifts its numbers out; a row an older build wrote IS that label; a refusal `words` cannot render (or no
/// renderer: `|_| None`) shows the label, its id's number.
pub fn denial_row_reason(
    label: &str,
    detail: Option<&DenialDetail>,
    words: impl Fn(&KeptError) -> Option<String>,
) -> String {
    let says = detail.and_then(|detail| detail.examples.first()).and_then(|e| e.says.as_ref());
    match says.and_then(words) {
        Some(sentence) => denial_template(&sentence).0,
        None => label.to_string(),
    }
}

/// The times and examples of one group of a run's denials ([`group_denials`]): beside its `(reason, count)` row,
/// which keeps the words and the count where every reader of a denial list already finds them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct DenialDetail {
    /// When the group's first denial was refused: the step's time, epoch ms. `None` when the record holds no times
    /// (a decoded wire record, a vector kernel's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_ms: Option<i64>,
    /// When its last one was refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_ms: Option<i64>,
    /// Its first [`DENIAL_EXAMPLES`] denials whose numbers or symbol differ, in the order they were refused.
    pub examples: Vec<DenialExample>,
}

/// One denial of a group: the refusal itself ([`Self::says`]), or in a row an older build wrote, its numbers lifted
/// out of the reason ([`denial_template`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct DenialExample {
    /// The order's symbol.
    pub symbol: String,
    /// The size the gate refused; `None` when it was not finite, which JSON writes as `null` and cannot read
    /// back into an `f64`, so one such order would make the whole summary or report undecodable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    /// The numbers its reason embedded, in order: the group's reason with each lone [`DENIAL_NUMBER`] replaced by
    /// these and each `##` by `#` ([`denial_sentence`]) is the sentence the gate wrote. Empty beside [`Self::says`].
    pub numbers: Vec<String>,
    /// The refusal, its catalog id and figures (decision 0078's amendment of 2026-12-13): what a screen renders
    /// through `vike-errors-table`. The additive twin of [`Self::numbers`]: `None` in a row an older build wrote and
    /// in the row of a drop an older build wrote (`vike_model::OrderDrop::words`), whose words are the group's reason
    /// with [`Self::numbers`] put back; an older reader skips it and reads the group's label, the id's number.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::option::serialize"
    )]
    pub says: Option<KeptError>,
    /// When it was refused, epoch ms, when the record holds times.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
}

/// **A run's denials grouped by their refusal without its figures** (decision 0078's amendments of 2026-11-19 and
/// 2026-12-13): `drops` as `(drop, how many times, when)`, one `(label, count)` row a group in first-seen order and
/// each group's [`DenialDetail`] beside it, in the same order. The counts sum to the drops' (saturating), and every
/// drop is in exactly one group.
///
/// A group is a reason's id with its figures masked and each text's numbers lifted out (`DenialKey`), its label
/// the id's number in decimal (this crate holds no words; a screen renders the examples' [`DenialExample::says`]),
/// and its examples differ in their refusal or symbol. A drop an older build wrote groups by its words with the
/// numbers lifted out ([`denial_template`]), labelled by that template, its examples' numbers lifted out: the row an
/// older build made, byte for byte.
pub fn group_denials<'a>(
    drops: impl IntoIterator<Item = (&'a OrderDrop, u64, Option<i64>)>,
) -> (Vec<(String, u64)>, Vec<DenialDetail>) {
    let mut groups: IndexMap<DenialKey, (u64, DenialDetail)> = IndexMap::new();
    for (drop, times, at_ms) in drops {
        let (key, numbers, says) = match drop.words() {
            Some(words) => {
                let (template, numbers) = denial_template(words);
                (DenialKey::Words(template), numbers, None)
            }
            None => (DenialKey::of(&drop.reason), Vec::new(), Some(&drop.reason)),
        };
        let (count, detail) = groups.entry(key).or_default();
        *count = count.saturating_add(times);
        if let Some(at) = at_ms {
            detail.first_ms = Some(detail.first_ms.map_or(at, |first| first.min(at)));
            detail.last_ms = Some(detail.last_ms.map_or(at, |last| last.max(at)));
        }
        let seen = |e: &DenialExample| {
            e.numbers == numbers && e.says.as_ref() == says && e.symbol == drop.symbol
        };
        if detail.examples.len() < DENIAL_EXAMPLES && !detail.examples.iter().any(seen) {
            detail.examples.push(DenialExample {
                symbol: drop.symbol.to_string(),
                size: drop.size.is_finite().then_some(drop.size),
                numbers,
                says: says.cloned(),
                at_ms,
            });
        }
    }
    groups.into_iter().map(|(key, (count, detail))| ((key.label(), count), detail)).unzip()
}

/// What [`group_denials`] groups a drop by: a typed reason's id and its params, each figure masked and each text's
/// numbers lifted out ([`denial_template`]), so a refusal that differs only in its figures (or in a number inside a
/// symbol or a carried text) is one group, as its words with the numbers lifted out were; or an older build's words'
/// template.
#[derive(PartialEq, Eq, Hash)]
enum DenialKey {
    /// A text's template, or an older build's whole reason's.
    Words(String),
    /// A figure (`Int`, `Uint`, `Float`), masked.
    Figure,
    /// A typed reason or a carried one: its id and its params' keys in order.
    Said(ErrorId, Vec<DenialKey>),
    /// A list param: its items' keys in order and whether it was cut short.
    List(Vec<DenialKey>, bool),
}

impl DenialKey {
    /// `reason`'s key.
    fn of(reason: &KeptError) -> Self {
        DenialKey::Said(reason.id(), reason.params().iter().map(DenialKey::of_param).collect())
    }

    /// One param's key: a figure masked, a text's numbers lifted out, a carried error's or a list's items keyed alike.
    fn of_param(param: &KeptParam) -> Self {
        match param {
            KeptParam::Int(_) | KeptParam::Uint(_) | KeptParam::Float(_) => DenialKey::Figure,
            KeptParam::Text(text)
            | KeptParam::Symbol(text)
            | KeptParam::Account(text)
            | KeptParam::Mount(text)
            | KeptParam::Order(text) => DenialKey::Words(denial_template(text).0),
            // a venue's and an enum value's code: one word each, as its text was, so its own key
            KeptParam::Venue(code) => DenialKey::Words(format!("venue {code}")),
            KeptParam::Enum(vike_errors::EnumCode(ty, code)) => {
                DenialKey::Words(format!("enum {ty} {code}"))
            }
            KeptParam::Error(inner) => DenialKey::of(inner),
            KeptParam::List { items, more } => {
                DenialKey::List(items.iter().map(DenialKey::of_param).collect(), *more)
            }
        }
    }

    /// The group's row label: an older build's template, or a typed reason's id number in decimal.
    fn label(self) -> String {
        match self {
            DenialKey::Words(template) => template,
            DenialKey::Said(id, _) => id.0.to_string(),
            DenialKey::Figure | DenialKey::List(..) => DENIAL_NUMBER.to_string(),
        }
    }
}

/// Rank the probable causes of a zero-trade run, most-probable first. PURE: deterministic, no I/O,
/// TOTAL (always ≥ 1 cause). Ranking is by evidence weight — a near-certain structural explanation
/// (empty data, an unsatisfiable warm-up) outranks a "the strategy tried but was blocked" signal,
/// which outranks the catch-all. Ties keep the fixed push order below (denials, then stale, then
/// session), because `slice::sort_by` is stable.
pub fn rank_causes(inputs: &ZeroTradeInputs) -> Vec<ZeroTradeCause> {
    // (weight, cause) — a STABLE sort by weight desc then keeps the push order for ties.
    let mut scored: Vec<(u64, ZeroTradeCause)> = Vec::new();

    // --- structural certainties (sentinel weights so they always lead when present) ---
    if inputs.steps == 0 {
        scored.push((
            u64::MAX,
            ZeroTradeCause {
                code: ZeroTradeCauseCode::NoData,
                headline: "No market data was loaded for this run.".to_string(),
                detail: "0 bars/ticks were processed - the strategy never saw a single event. \
                         Check the profile's symbol, venue, and date range against what the hist \
                         store actually holds."
                    .to_string(),
            },
        ));
    } else if inputs.warmup >= inputs.steps {
        // `steps > 0` here, so this needs a real warm-up: `warmup >= steps` means the engine's
        // `i >= strategy.warmup()` dispatch gate never opened, so on_bar/on_tick ran ZERO times.
        // A strategy with the default `warmup() == 0` never trips this (`0 >= steps>0` is false).
        scored.push((
            u64::MAX - 1,
            ZeroTradeCause {
                code: ZeroTradeCauseCode::WarmupShortfall,
                headline: format!(
                    "Strategy warm-up ({} bars) exceeds the {} bar(s) loaded.",
                    inputs.warmup, inputs.steps
                ),
                detail: format!(
                    "The strategy stayed in warm-up for the whole run: it needs {} warm-up \
                     bars/ticks but only {} were available, so its on_bar/on_tick logic never ran. \
                     Widen the date range or reduce the indicator lookback.",
                    inputs.warmup, inputs.steps
                ),
            },
        ));
    }

    // --- "the strategy tried but was blocked" — ranked by how many orders/fills each blocked ---
    let denied: u64 = inputs.denials.iter().map(|(_, count)| *count).sum();
    if denied > 0 {
        scored.push((
            denied,
            ZeroTradeCause {
                code: ZeroTradeCauseCode::OrdersDenied,
                headline: format!("All {denied} submitted order(s) were rejected before filling."),
                // Each reason and its count are the report's refused rows (`honesty.denials`, a summary's
                // `refused`), which a screen puts into words: this crate renders none (the module doc).
                detail: "These are RiskGate / cash-gate / volume-cap / latency drops - the strategy \
                         submitted orders but none was admitted; the refused orders list each reason. \
                         Review the gate limits (margin, min-qty/notional, price collar, buying power) or \
                         the order sizes."
                    .to_string(),
            },
        ));
    }
    if inputs.stale_deferrals > 0 {
        scored.push((
            inputs.stale_deferrals,
            ZeroTradeCause {
                code: ZeroTradeCauseCode::StalePrice,
                headline: format!(
                    "{} market order(s) were deferred waiting for a fresh price print.",
                    inputs.stale_deferrals
                ),
                detail: "The stale-price wait gate (max_price_staleness_ms) held every market \
                         order because the tape never printed fresh data within the bound - the \
                         data may be forward-filled / zero-volume across this window."
                    .to_string(),
            },
        ));
    }
    if inputs.session_deferrals > 0 {
        scored.push((
            inputs.session_deferrals,
            ZeroTradeCause {
                code: ZeroTradeCauseCode::SessionClosed,
                headline: format!(
                    "{} fill(s) were skipped because the market was closed.",
                    inputs.session_deferrals
                ),
                detail: "The session gate refused fills for the whole window - the backtest range \
                         may fall entirely outside the venue's trading hours (weekend / holiday / \
                         after-hours)."
                    .to_string(),
            },
        ));
    }

    // Stable, highest weight first. Ties keep push order (denials, stale, session).
    scored.sort_by_key(|x| std::cmp::Reverse(x.0));
    let mut causes: Vec<ZeroTradeCause> = scored.into_iter().map(|(_, cause)| cause).collect();

    // Catch-all: nothing more specific fired, so the strategy simply never submitted.
    if causes.is_empty() {
        causes.push(ZeroTradeCause {
            code: ZeroTradeCauseCode::NoOrders,
            headline: "No order-blocking cause was detected.".to_string(),
            // Worded to stay accurate for the one case the result cannot disambiguate: an
            // open-and-hold position in a market that never moved is flat + zero-CLOSED-trades too,
            // and the result carries no fill counter to tell it apart from "never submitted".
            detail: format!(
                "Over {} bar(s)/tick(s) nothing was denied, deferred, or gated and no trade \
                 closed, so no gate explains the flat result. The strategy most likely never \
                 submitted an order - check its entry condition and that it reads the SAME symbol \
                 the data is tagged with.",
                inputs.steps
            ),
        });
    }

    causes
}

impl ZeroTradeReport {
    /// Diagnose a run that closed NO trades and whose equity never moved off the start. Returns
    /// `None` for any run that closed a trade (`n_trades > 0`) OR moved equity — so a
    /// [`crate::results::TradingResults`] composed for a normal run carries no diagnosis and is
    /// byte-identical to before this analyzer existed.
    ///
    /// The trigger is deliberately `n_trades == 0 AND flat equity`: an open-and-hold position moves
    /// the marked equity curve, so a buy-and-hold run (0 CLOSED trades but a real position) is NOT
    /// flagged — the analyzer fires only when nothing at all happened.
    pub fn analyze(result: &TradingRecord) -> Option<ZeroTradeReport> {
        // A curve kept by time holds closes: the path's own count and flatness are the sampler's.
        let (steps, flat) = match result.sampling {
            Some(sampling) => (sampling.events, sampling.flat),
            None => (result.equity_curve.len(), equity_is_flat(&result.equity_curve)),
        };
        if result.n_trades != 0 || !flat {
            return None;
        }
        // A record no simulator produced has none of the simulator's counters: every one reads zero.
        let none = TradingRecordSimulator::default();
        let simulator = result.simulator().unwrap_or(&none);
        let inputs = ZeroTradeInputs {
            steps,
            stale_deferrals: simulator.stale_deferrals,
            session_deferrals: simulator.session_deferrals,
            denials: aggregate_denials(&simulator.dropped),
            warmup: simulator.warmup,
        };
        Some(ZeroTradeReport { causes: rank_causes(&inputs) })
    }
}

/// A run's equity is "flat" when it never moved off its first value — the signature of a run in
/// which no fill ever changed the account. Empty (no data) counts as flat. Exact equality is
/// correct here: with no open position `equity_now() = cash` bit-for-bit every step, so a genuinely
/// idle run has a perfectly constant curve (no float drift to tolerance-away).
fn equity_is_flat(curve: &[f64]) -> bool {
    match curve.first() {
        None => true,
        Some(&first) => curve.iter().all(|&e| e == first),
    }
}

impl std::fmt::Display for ZeroTradeReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "no trades executed - probable cause(s), most likely first:")?;
        for (i, cause) in self.causes.iter().enumerate() {
            writeln!(f, "  [{}] {}", i + 1, cause.headline)?;
            writeln!(f, "      {}", cause.detail)?;
        }
        Ok(())
    }
}

#[path = "zero_trade_tests.rs"]
#[cfg(test)]
mod zero_trade_tests;
