//! The whole of what a Rhai study may CALL: one `rhai::Engine`, and every host function
//! registered onto it.
//!
//! Separated from `mod.rs` for the same reason `crates/vike-rhai/src/engine/host.rs` is separated
//! from its `strategy.rs`: the runner is about the LIFECYCLE (compile once, call `run`, recover a
//! typed fault), and this file is about the SURFACE. They change for different reasons, and the
//! surface is the half a reviewer has to read in full — because in this tier the registration list
//! IS the boundary, not a summary of one.
//!
//! # The three families
//!
//! * **`ctx.*`** — [`vike_user_research::StudyContext`]'s own read verbs, one Rhai method per Rust
//!   method, plus the fitting surface argued in [`super`]'s module doc. Nothing here reaches the
//!   store except through the handle the CALLER built.
//! * **the row types** — `Bar` / `TickQuote` / `TickTrade` / `L2BookUpdate` registered as custom
//!   types with property getters, so a small scan reads naturally (`b.close`), and [`column`],
//!   which is how a real one is read (see its doc for why a per-row loop is not the answer).
//! * **`StudyOutcome`** — the return value's two mutators, and its KNOWN PART as the Rust tier fills it
//!   (`StudyPoint`, `best`, `top`, `catalog_metric`, `note`: [`register_known_part`]), wrapped so a Rust
//!   `StudyError` becomes a Rhai runtime error instead of a value the script can ignore.
//!
//! # ⚠ Two names this file deliberately does NOT use
//!
//! `rhai::Engine::register_fn` REPLACES a previous registration of the same name and arity rather
//! than erroring — the hazard `crates/vike-rhai/src/engine/host.rs`'s `HOST_FN_NAMES` exists for. Two
//! bite here:
//!
//! * **`range`** is rhai's OWN two-argument iterator constructor (its `iter_basic` package), and
//!   `for i in range(0, n)` is the idiomatic spelling of a counted loop. Registering a
//!   [`TimestampRange`] constructor under that name would silently take it away from every study in the
//!   workspace, so the constructor is `ts_range` / `ts_range_all`.
//! * **`print` / `debug`** are left registered and REDIRECTED rather than removed
//!   ([`build_engine`]), because a study's diagnostics are worth keeping — but never on stdout: a
//!   root whose stdout is a protocol (`vike-mcp`) would be corrupted by a script's `print`.
//!
//! Every other name here is either a METHOD (dispatched on its receiver's type, so it cannot
//! shadow a free function) or one of `column` / `outcome` / `point` / `ts_range` / `ts_range_all`, none of
//! which rhai defines.

use std::sync::Arc;

use rhai::{Dynamic, EvalAltResult};
use vike_analytics::metric_catalog::MetricId;
use vike_data::refusals::RefusalData;
use vike_data::{TimestampRange, series_interval, series_origin};
use vike_marketdata::{Bar, L2BookLevel, L2BookUpdate, L2BookUpdateKind, TickQuote, TickTrade};
use vike_ml_prediction::{FitImportance, Predictor};
use vike_ml_training::{Capture, DEFAULT_POINT, GridPoint, TrainData};
use vike_model::StoreKindId;
use vike_model::host_build::moved_name::RENAMED_FIELDS_RHAI;
use vike_model::params::ParamValue;
use vike_user_research::{StudyContext, StudyError, StudyOutcome, StudyPoint};

use super::fault::{FaultLog, raise};

/// The operation ceiling one `run` call may spend.
///
/// ⚠ It is ~500x `crates/vike-rhai/src/engine/host.rs`'s strategy ceiling, and the difference is the
/// UNIT OF WORK rather than a relaxation of standards: a strategy hook is called once per bar and
/// must finish inside a bar, so 2M operations there is generous; a study is called ONCE for a
/// whole window, so the same number would refuse a plain loop over a hundred thousand bars — the
/// most ordinary thing a study does.
///
/// It bounds TIME, not memory: a billion operations can push a billion elements. The size caps below
/// bound one value's memory.
pub const MAX_OPERATIONS: u64 = 1_000_000_000;

/// The recursion ceiling — the same value the strategy tier uses, because the hazard is the same
/// (a runaway recursion is a stack overflow, which no operation counter catches in time).
pub const MAX_CALL_LEVELS: usize = 64;

/// The most elements one array may hold, nested arrays' elements counted in (rhai's own count, which it
/// also applies to what a host function RETURNS, so a store read that answers more refuses by name).
///
/// A Rhai study runs in the backtest server's jailed study child (decision 0284's amendment of 2026-12-10;
/// INSIDE the server until then), so one value takes the child's memory, never the daemon's; the cap stays the
/// study tier's bound on one value. Five million is five years of one-minute bars of one symbol, about
/// 500 MB of bars; a study that needs more is a Rust study.
pub const MAX_ARRAY_SIZE: usize = 5_000_000;

/// The most bytes of string one value may hold, every string inside it counted in (rhai's count): a
/// whole CSV artifact a study builds as one string fits.
pub const MAX_STRING_SIZE: usize = 64 * 1024 * 1024;

/// The most entries one object map may hold, nested maps' entries counted in.
pub const MAX_MAP_SIZE: usize = 1_000_000;

/// A model fitted by a study, as a Rhai value.
///
/// `Arc<dyn Predictor>` rather than the `Box` [`vike_user_research::CapturedStudyFit`] hands back:
/// a registered Rhai type must be `Clone`, and a `Box<dyn Predictor>` is not. The `Arc` clone is
/// a refcount bump, so a script assigning a fit to a second variable does not refit anything.
///
/// The two artifacts ride ALONG rather than being fetched later, because
/// [`vike_ml_training::Learner::fit_captured`]'s contract is ONE fit however many artifacts are asked for —
/// a `fit.importance()` that went back for a second fit would be the exact cost that method exists
/// to avoid.
#[derive(Clone)]
pub struct StudyFit {
    model: Arc<dyn Predictor>,
    importance: Option<FitImportance>,
    text: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// the engine
// ---------------------------------------------------------------------------------------------

/// The study tier's sandbox ceilings: [`MAX_OPERATIONS`], [`MAX_CALL_LEVELS`] and the three size caps
/// ([`MAX_STRING_SIZE`], [`MAX_ARRAY_SIZE`], [`MAX_MAP_SIZE`]) — each argued at its constant.
const STUDY_LIMITS: vike_rhai::SandboxLimits = vike_rhai::SandboxLimits {
    max_operations: MAX_OPERATIONS,
    max_call_levels: MAX_CALL_LEVELS,
    max_string_size: MAX_STRING_SIZE,
    max_array_size: MAX_ARRAY_SIZE,
    max_map_size: MAX_MAP_SIZE,
};

/// A fresh engine carrying the whole study surface, and NOTHING ELSE.
///
/// The sandbox is the workspace's one (`crates/vike-rhai/src/engine/host.rs`'s `sandboxed_engine`,
/// tier `study`): the module resolver that refuses every `import` — a default engine READS A FILE
/// FROM DISK on `import "…" as m;`, a file verb
/// `docs/decisions/0029-a-study-reads-the-store-never-a-vendor-api.md` refuses
/// (`crates/vike-study-runner/tests/rhai_study_pipeline.rs`'s
/// `a_study_cannot_import_a_module_because_that_would_be_a_file_verb` is the gate) — the study's
/// [`STUDY_LIMITS`], and `print`/`debug` routed to `tracing` rather than stdout (see the module doc).
pub(super) fn build_engine(faults: &FaultLog) -> rhai::Engine {
    let mut engine = vike_rhai::sandboxed_engine(STUDY_LIMITS, "study");
    register_types(&mut engine);
    register_rows(&mut engine);
    register_outcome(&mut engine);
    register_known_part(&mut engine);
    register_reads(&mut engine, faults);
    register_fit(&mut engine, faults);
    engine
}

/// Every type a study can hold a value of. A name is given explicitly so a rhai `type_of()` and
/// every error message read as the Rust type rather than as a mangled path.
fn register_types(engine: &mut rhai::Engine) {
    engine.register_type_with_name::<StudyContext>("StudyContext");
    engine.register_type_with_name::<StudyOutcome>("StudyOutcome");
    engine.register_type_with_name::<StudyPoint>("StudyPoint");
    engine.register_type_with_name::<StudyFit>("StudyFit");
    engine.register_type_with_name::<TimestampRange>("TsRange");
    engine.register_type_with_name::<Bar>("Bar");
    engine.register_type_with_name::<TickQuote>("TickQuote");
    engine.register_type_with_name::<TickTrade>("TickTrade");
    engine.register_type_with_name::<L2BookUpdate>("L2BookUpdate");
}

// ---------------------------------------------------------------------------------------------
// the row types and their columns
// ---------------------------------------------------------------------------------------------

/// Which row type an array holds — the one fact [`column`] needs before it can project anything.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowKind {
    Bar,
    Quote,
    Trade,
    Book,
}

impl RowKind {
    /// The type's Rhai name, for an error message.
    fn label(self) -> &'static str {
        match self {
            RowKind::Bar => "Bar",
            RowKind::Quote => "TickQuote",
            RowKind::Trade => "TickTrade",
            RowKind::Book => "L2BookUpdate",
        }
    }

    /// Every field name [`column`] projects for this row type.
    ///
    /// ⚠ It does NOT list `bids`/`asks`: those are per-row LEVEL LISTS, not scalars, so a column
    /// of them is not a column. They stay reachable through the property getter, which is where a
    /// nested value belongs.
    fn columns(self) -> &'static [&'static str] {
        match self {
            RowKind::Bar => &["timestamp", "open", "high", "low", "close", "volume", "symbol"],
            RowKind::Quote => {
                &["timestamp", "local_timestamp", "bid", "ask", "bid_size", "ask_size", "symbol"]
            }
            RowKind::Trade => {
                &["timestamp", "local_timestamp", "price", "size", "is_buyer_maker", "symbol"]
            }
            RowKind::Book => {
                &["timestamp", "local_timestamp", "sequence", "kind", "tick_size", "symbol"]
            }
        }
    }
}

/// Which row type this value is, or `None` for anything a read verb did not produce.
fn row_kind(d: &Dynamic) -> Option<RowKind> {
    if d.is::<Bar>() {
        Some(RowKind::Bar)
    } else if d.is::<TickQuote>() {
        Some(RowKind::Quote)
    } else if d.is::<TickTrade>() {
        Some(RowKind::Trade)
    } else if d.is::<L2BookUpdate>() {
        Some(RowKind::Book)
    } else {
        None
    }
}

/// One column [`column`] projects, its name read ONCE before the walk over the rows (a name is
/// matched as text per call, never per row).
#[derive(Clone, Copy)]
enum Column {
    Timestamp,
    LocalTimestamp,
    Open,
    High,
    Low,
    Close,
    Volume,
    Bid,
    Ask,
    BidSize,
    AskSize,
    Price,
    Size,
    IsBuyerMaker,
    Sequence,
    Kind,
    TickSize,
    Symbol,
}

impl Column {
    /// The column a field name names, of any row type ([`project`] answers `None` for a row type
    /// that has no such field).
    fn of(field: &str) -> Option<Self> {
        Some(match field {
            "timestamp" => Self::Timestamp,
            "local_timestamp" => Self::LocalTimestamp,
            "open" => Self::Open,
            "high" => Self::High,
            "low" => Self::Low,
            "close" => Self::Close,
            "volume" => Self::Volume,
            "bid" => Self::Bid,
            "ask" => Self::Ask,
            "bid_size" => Self::BidSize,
            "ask_size" => Self::AskSize,
            "price" => Self::Price,
            "size" => Self::Size,
            "is_buyer_maker" => Self::IsBuyerMaker,
            "sequence" => Self::Sequence,
            "kind" => Self::Kind,
            "tick_size" => Self::TickSize,
            "symbol" => Self::Symbol,
            _ => return None,
        })
    }
}

/// The words one [`column`] call has made: a row's symbol and a book event's kind, each spelled ONCE
/// per distinct value and shared after (an `ImmutableString` clone is a refcount), so a column of
/// them allocates and formats per distinct value, not per row. The script reads the same strings.
#[derive(Default)]
struct Spelled {
    symbols: Vec<(vike_marketdata::Symbol, rhai::ImmutableString)>,
    kinds: Vec<(L2BookUpdateKind, rhai::ImmutableString)>,
}

impl Spelled {
    fn symbol(&mut self, s: vike_marketdata::Symbol) -> Dynamic {
        let at = self.symbols.iter().position(|(k, _)| *k == s).unwrap_or_else(|| {
            self.symbols.push((s, s.to_string().into()));
            self.symbols.len() - 1
        });
        Dynamic::from(self.symbols[at].1.clone())
    }

    fn kind(&mut self, u: &L2BookUpdate) -> Dynamic {
        let at = self.kinds.iter().position(|(k, _)| *k == u.kind).unwrap_or_else(|| {
            self.kinds.push((u.kind, book_kind(u).into()));
            self.kinds.len() - 1
        });
        Dynamic::from(self.kinds[at].1.clone())
    }
}

/// One field of one row, by its name: [`project`] of [`Column::of`], what the tests hold
/// [`RowKind::columns`] against. [`column`] reads the name once and projects every row by the enum.
#[cfg(test)]
fn field_of(kind: RowKind, d: &Dynamic, field: &str) -> Option<Dynamic> {
    project(kind, d, Column::of(field)?, &mut Spelled::default())
}

/// One column of one row, or `None` when the value is not of `kind` (a MIXED array — the field name
/// itself is validated against [`RowKind::columns`] before the projection starts) or `kind` has no
/// such field.
///
/// ⚠ An absent `symbol` reads as `()`, never as an empty string, which reads as a name.
fn project(kind: RowKind, d: &Dynamic, column: Column, spelled: &mut Spelled) -> Option<Dynamic> {
    match kind {
        RowKind::Bar => {
            let b = d.read_lock::<Bar>()?;
            Some(match column {
                Column::Timestamp => Dynamic::from(b.timestamp),
                Column::Open => Dynamic::from(b.open),
                Column::High => Dynamic::from(b.high),
                Column::Low => Dynamic::from(b.low),
                Column::Close => Dynamic::from(b.close),
                Column::Volume => Dynamic::from(b.volume),
                Column::Symbol => b.symbol.map_or(Dynamic::UNIT, |s| spelled.symbol(s)),
                _ => return None,
            })
        }
        RowKind::Quote => {
            let q = d.read_lock::<TickQuote>()?;
            Some(match column {
                Column::Timestamp => Dynamic::from(q.timestamp),
                Column::LocalTimestamp => Dynamic::from(q.local_timestamp),
                Column::Bid => Dynamic::from(q.bid),
                Column::Ask => Dynamic::from(q.ask),
                Column::BidSize => Dynamic::from(q.bid_size),
                Column::AskSize => Dynamic::from(q.ask_size),
                Column::Symbol => spelled.symbol(q.symbol),
                _ => return None,
            })
        }
        RowKind::Trade => {
            let t = d.read_lock::<TickTrade>()?;
            Some(match column {
                Column::Timestamp => Dynamic::from(t.timestamp),
                Column::LocalTimestamp => Dynamic::from(t.local_timestamp),
                Column::Price => Dynamic::from(t.price),
                Column::Size => Dynamic::from(t.size),
                Column::IsBuyerMaker => Dynamic::from(t.is_buyer_maker),
                Column::Symbol => spelled.symbol(t.symbol),
                _ => return None,
            })
        }
        RowKind::Book => {
            let u = d.read_lock::<L2BookUpdate>()?;
            Some(match column {
                Column::Timestamp => Dynamic::from(u.timestamp),
                Column::LocalTimestamp => Dynamic::from(u.local_timestamp),
                Column::Sequence => Dynamic::from(saturating_int(u.sequence)),
                Column::Kind => spelled.kind(&u),
                Column::TickSize => Dynamic::from(u.tick_size),
                Column::Symbol => spelled.symbol(u.symbol),
                _ => return None,
            })
        }
    }
}

/// A `u64` count as a Rhai integer.
///
/// Rhai's `INT` is `i64` while `L2BookUpdate::seq` and `FitImportance::splits` are `u64`, so the top
/// half of the range has no spelling. It SATURATES rather than wrapping: a wrapped sequence reads
/// as a plausible small number and would silently reorder a replay, while `i64::MAX` is a value
/// nothing can mistake for a real one.
fn saturating_int(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

/// One book event's kind as its Rust variant name — the spelling
/// `crates/vike-marketdata/src/orderbook.rs`'s `L2BookUpdateKind` already has, so a study comparing
/// against `"Snapshot"` is comparing against the enum rather than against a second naming
/// convention invented here.
fn book_kind(u: &L2BookUpdate) -> String {
    format!("{:?}", u.kind)
}

/// One side of a book event as an array of `#{ price, size }` maps.
///
/// `vike_marketdata::L2BookLevel` is a bare `(f64, f64)` tuple, which Rhai would render as an opaque value
/// with no accessors at all — so the pair is named HERE, once, rather than every study having to
/// remember which element is the price.
fn levels(side: &[L2BookLevel]) -> rhai::Array {
    side.iter()
        .map(|L2BookLevel { price, qty: size }| {
            let mut m = rhai::Map::new();
            m.insert("price".into(), Dynamic::from(*price));
            m.insert("size".into(), Dynamic::from(*size));
            Dynamic::from(m)
        })
        .collect()
}

/// Registers `old` on `T` as a getter that only refuses, naming `new`.
fn refuse_old_name<T: rhai::Variant + Clone>(
    engine: &mut rhai::Engine,
    old: &'static str,
    new: &'static str,
) {
    engine.register_get(old, move |_: &mut T| -> Result<Dynamic, Box<EvalAltResult>> {
        Err(format!("`.{old}` is now `.{new}` on vike's types: write `.{new}`").into())
    });
}

/// Property getters for the four row types, plus [`column`] and the [`TimestampRange`] vocabulary.
fn register_rows(engine: &mut rhai::Engine) {
    engine.register_get("timestamp", |b: &mut Bar| b.timestamp);
    engine.register_get("open", |b: &mut Bar| b.open);
    engine.register_get("high", |b: &mut Bar| b.high);
    engine.register_get("low", |b: &mut Bar| b.low);
    engine.register_get("close", |b: &mut Bar| b.close);
    engine.register_get("volume", |b: &mut Bar| b.volume);
    engine.register_get("symbol", |b: &mut Bar| {
        // A script reads it as a string: a `Symbol` in a `Dynamic` would be an opaque custom type.
        b.symbol.map_or(Dynamic::UNIT, |s| Dynamic::from(s.to_string()))
    });

    engine.register_get("timestamp", |q: &mut TickQuote| q.timestamp);
    engine.register_get("local_timestamp", |q: &mut TickQuote| q.local_timestamp);
    engine.register_get("bid", |q: &mut TickQuote| q.bid);
    engine.register_get("ask", |q: &mut TickQuote| q.ask);
    engine.register_get("bid_size", |q: &mut TickQuote| q.bid_size);
    engine.register_get("ask_size", |q: &mut TickQuote| q.ask_size);
    engine.register_get("symbol", |q: &mut TickQuote| q.symbol.to_string());

    engine.register_get("timestamp", |t: &mut TickTrade| t.timestamp);
    engine.register_get("local_timestamp", |t: &mut TickTrade| t.local_timestamp);
    engine.register_get("price", |t: &mut TickTrade| t.price);
    engine.register_get("size", |t: &mut TickTrade| t.size);
    engine.register_get("is_buyer_maker", |t: &mut TickTrade| t.is_buyer_maker);
    engine.register_get("symbol", |t: &mut TickTrade| t.symbol.to_string());

    engine.register_get("timestamp", |u: &mut L2BookUpdate| u.timestamp);
    engine.register_get("local_timestamp", |u: &mut L2BookUpdate| u.local_timestamp);
    engine.register_get("sequence", |u: &mut L2BookUpdate| saturating_int(u.sequence));
    engine.register_get("kind", |u: &mut L2BookUpdate| book_kind(u));
    engine.register_get("tick_size", |u: &mut L2BookUpdate| u.tick_size);
    engine.register_get("symbol", |u: &mut L2BookUpdate| u.symbol.to_string());
    engine.register_get("bids", |u: &mut L2BookUpdate| levels(&u.bids));
    engine.register_get("asks", |u: &mut L2BookUpdate| levels(&u.asks));

    // The renamed fields' OLD names only refuse, naming the new one (`vike_model`'s `RENAMED_FIELDS_RHAI`):
    // a study written before the rename fails on its first read with the fix, never with rhai's
    // bare "property not found".
    let [(old_time, new_time), (old_sequence, new_sequence)] = RENAMED_FIELDS_RHAI;
    refuse_old_name::<Bar>(engine, old_time, new_time);
    refuse_old_name::<TickQuote>(engine, old_time, new_time);
    refuse_old_name::<TickTrade>(engine, old_time, new_time);
    refuse_old_name::<L2BookUpdate>(engine, old_time, new_time);
    refuse_old_name::<L2BookUpdate>(engine, old_sequence, new_sequence);

    engine.register_fn("column", column);

    // ⚠ NOT `range`: rhai already registers a two-argument `range` iterator, and `register_fn`
    // REPLACES — see this module's doc.
    engine.register_fn("ts_range", TimestampRange::of);
    engine.register_fn("ts_range_all", TimestampRange::all);
    engine.register_get("start", |r: &mut TimestampRange| {
        r.start.map_or(Dynamic::UNIT, Dynamic::from)
    });
    engine.register_get("end", |r: &mut TimestampRange| r.end.map_or(Dynamic::UNIT, Dynamic::from));
}

/// One named field of every row in `rows`, as an array — the projection a real study reads its
/// data through.
///
/// ⚠ **This is the performance seam, and it is also the fit surface.** A Rhai `for` loop over a
/// hundred thousand rows spends interpreter operations per field access; the same read as ONE host
/// call is a `Vec` walk in Rust. It matters twice over, because the flat matrix [`register_fit`]
/// takes is built by concatenating columns — so the natural spelling of "fit on close and volume"
/// never materialises a per-row Rhai value at all.
///
/// An EMPTY array projects to an empty array: a study whose window held no rows asked a
/// well-formed question and got a well-formed answer, and refusing it would make every study write
/// the same guard.
///
/// Both refusals are LOUD, because both are silently-wrong-answer shapes otherwise: an unknown
/// field name would project a column of `()` that a study would then average, and a mixed array
/// would project whichever rows happened to match.
///
/// ⚠ Takes `rhai::ImmutableString` rather than `&str` so it can be registered as a FUNCTION ITEM.
/// Rhai accepts a `&str` parameter, but only on a closure whose lifetime rustc can pin — and a
/// forwarding closure is what `clippy::redundant_closure` refuses. This is the spelling that
/// satisfies both.
fn column(
    rows: rhai::Array,
    field: rhai::ImmutableString,
) -> Result<rhai::Array, Box<EvalAltResult>> {
    let field = field.as_str();
    let Some(first) = rows.first() else { return Ok(rhai::Array::new()) };
    let kind = row_kind(first).ok_or_else(|| -> Box<EvalAltResult> {
        format!(
            "column: this array holds `{}`, which is not a row a read verb produced. `column` \
             projects Bar / TickQuote / TickTrade / L2BookUpdate.",
            first.type_name()
        )
        .into()
    })?;
    let Some(wanted) = Column::of(field).filter(|_| kind.columns().contains(&field)) else {
        return Err(format!(
            "column: `{}` has no field `{field}`. It has: {}.",
            kind.label(),
            kind.columns().join(", ")
        )
        .into());
    };
    let mut spelled = Spelled::default();
    let mut out = rhai::Array::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let v = project(kind, row, wanted, &mut spelled).ok_or_else(|| -> Box<EvalAltResult> {
            format!(
                "column: row {i} is a `{}` but row 0 is a `{}` — a mixed array would project only \
                 the rows that happened to match.",
                row.type_name(),
                kind.label()
            )
            .into()
        })?;
        out.push(v);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// the outcome
// ---------------------------------------------------------------------------------------------

/// The return value's constructor and its two mutators.
///
/// Both mutators surface the Rust `Result` as a Rhai RUNTIME ERROR rather than as a value, so a
/// refused metric or a refused artifact name stops the study instead of being dropped on the floor
/// by a script that never checks a return.
fn register_outcome(engine: &mut rhai::Engine) {
    engine.register_fn("outcome", StudyOutcome::new);

    // ⚠ `rhai::Dynamic`, NOT `f64`. Registered as `f64` this would accept `out.metric("n", 3.0)`
    // and REJECT `out.metric("n", 3)` with a rhai "function not found" naming an i64 — a knob that
    // works or not depending on whether the author typed a decimal point. That exact bug shipped
    // in this workspace once already, in `crates/vike-rhai/src/engine/host.rs`'s `param`.
    engine.register_fn(
        "metric",
        |out: &mut StudyOutcome, name: &str, value: Dynamic| -> Result<(), Box<EvalAltResult>> {
            let v = number(&value).ok_or_else(|| -> Box<EvalAltResult> {
                format!(
                    "metric `{name}`: a metric is a NUMBER and this is a `{}`. A study that wants \
                     to record text records an artifact.",
                    value.type_name()
                )
                .into()
            })?;
            out.metric(name, v).map_err(|e| -> Box<EvalAltResult> { e.to_string().into() })
        },
    );

    // Deliberately refuses a non-string body rather than rendering one. `StudyOutcome::artifact`
    // takes TEXT (its own doc argues the narrowing), and `to_string()`ing a number here would
    // write a one-character file for an author who meant to pass the table they had built.
    engine.register_fn(
        "artifact",
        |out: &mut StudyOutcome, name: &str, body: Dynamic| -> Result<(), Box<EvalAltResult>> {
            let text = body.into_immutable_string().map_err(|got| -> Box<EvalAltResult> {
                format!("artifact `{name}`: an artifact body is TEXT and this is a `{got}`.").into()
            })?;
            out.artifact(name, text.to_string())
                .map_err(|e| -> Box<EvalAltResult> { e.to_string().into() })
        },
    );
}

/// **The report's known part** (`vike_user_research::StudyOutcome`'s `best`, `top`, `catalog_metric` and `note`), one
/// Rhai verb per Rust method, so a Rhai study fills what a Rust one does:
///
/// ```text
/// let best = point().param("fast", 5).param("slow", 20).metric("sharpe", 1.25).score(1.25);
/// out.best(best);
/// out.top(best);
/// out.catalog_metric("total_return", 0.042);
/// out.note("the window holds one regime");
/// ```
///
/// A point is built by chaining, as `StudyPoint`'s builder is: each verb answers the point with its part added. A
/// catalog metric is named by its id's word (`MetricId::from_word`, the one door from text: the word is read here,
/// once, and the id is what the outcome holds); a word the catalog does not hold, a param that is no number, bool
/// or text, and a point the outcome refuses (`StudyOutcome::best`'s rules) stop the study as a refused metric does.
fn register_known_part(engine: &mut rhai::Engine) {
    engine.register_fn("point", StudyPoint::new);
    engine.register_fn(
        "param",
        |point: StudyPoint, name: &str, value: Dynamic| -> Result<StudyPoint, Box<EvalAltResult>> {
            let value = param_value(&value).ok_or_else(|| -> Box<EvalAltResult> {
                format!(
                    "param `{name}`: a param is a number, a bool or a string and this is a `{}`.",
                    value.type_name()
                )
                .into()
            })?;
            Ok(point.param(name, value))
        },
    );
    engine.register_fn(
        "metric",
        |point: StudyPoint, id: &str, value: Dynamic| -> Result<StudyPoint, Box<EvalAltResult>> {
            Ok(point.metric(catalog_id(id)?, known_number(id, &value)?))
        },
    );
    engine.register_fn(
        "score",
        |point: StudyPoint, value: Dynamic| -> Result<StudyPoint, Box<EvalAltResult>> {
            Ok(point.score(known_number("score", &value)?))
        },
    );
    engine.register_fn(
        "best",
        |out: &mut StudyOutcome, point: StudyPoint| -> Result<(), Box<EvalAltResult>> {
            out.best(point).map_err(|e| -> Box<EvalAltResult> { e.to_string().into() })
        },
    );
    engine.register_fn(
        "top",
        |out: &mut StudyOutcome, point: StudyPoint| -> Result<(), Box<EvalAltResult>> {
            out.top(point).map_err(|e| -> Box<EvalAltResult> { e.to_string().into() })
        },
    );
    engine.register_fn(
        "catalog_metric",
        |out: &mut StudyOutcome, id: &str, value: Dynamic| -> Result<(), Box<EvalAltResult>> {
            out.catalog_metric(catalog_id(id)?, known_number(id, &value)?);
            Ok(())
        },
    );
    engine.register_fn("note", |out: &mut StudyOutcome, text: &str| out.note(text));
}

/// The catalog metric whose id's word is `word`, or the runtime error that names it.
fn catalog_id(word: &str) -> Result<MetricId, Box<EvalAltResult>> {
    MetricId::from_word(word).ok_or_else(|| -> Box<EvalAltResult> {
        format!("`{word}` is no metric of the catalog: a catalog metric is named by its id, as `sharpe`.")
            .into()
    })
}

/// [`number`] for a known-part value named `what`, or the runtime error that names it.
fn known_number(what: &str, value: &Dynamic) -> Result<f64, Box<EvalAltResult>> {
    number(value).ok_or_else(|| -> Box<EvalAltResult> {
        format!("`{what}`: a value is a NUMBER and this is a `{}`.", value.type_name()).into()
    })
}

/// One Rhai value as a param: an integer, a float, a bool or a string. `None` for anything else.
fn param_value(v: &Dynamic) -> Option<ParamValue> {
    if let Ok(i) = v.as_int() {
        return Some(ParamValue::Int(i));
    }
    if let Ok(x) = v.as_float() {
        return Some(ParamValue::Float(x));
    }
    if let Ok(b) = v.as_bool() {
        return Some(ParamValue::Bool(b));
    }
    v.clone().into_immutable_string().ok().map(|s| ParamValue::Str(s.to_string()))
}

/// One Rhai value as a number, accepting both of rhai's numeric types. `None` for anything else —
/// deliberately NOT a fall-through to zero or NaN, which the caller turns into a raised error.
fn number(v: &Dynamic) -> Option<f64> {
    v.as_float().ok().or_else(|| v.as_int().ok().map(|i| i as f64))
}

// ---------------------------------------------------------------------------------------------
// the read verbs
// ---------------------------------------------------------------------------------------------

/// [`StudyContext`]'s read verbs, one Rhai method per Rust method, each in two arities.
///
/// The short arity uses [`StudyContext::window`] — the run's own window, which is what a study
/// wants unless it genuinely needs history BEFORE it (that method's doc says so). Making the
/// common case the SHORT one is what stops a study from writing its own window out of `params` and
/// quietly measuring a different range than the run it is filed under.
///
/// `ctx.scratch()` is deliberately ABSENT — see [`super`]'s module doc for the argument.
fn register_reads(engine: &mut rhai::Engine, faults: &FaultLog) {
    engine.register_fn("window", |ctx: &mut StudyContext| ctx.window());
    engine.register_fn("can_fit", |ctx: &mut StudyContext| ctx.learner().is_some());

    let f = faults.clone();
    engine.register_fn(
        "bars",
        move |ctx: &mut StudyContext, venue: &str, symbol: &str, interval: &str| {
            let w = ctx.window();
            let venue = door(series_origin(StoreKindId::Bar, venue), &f)?;
            rows(ctx.bars(venue, symbol, door(series_interval(interval), &f)?, w), &f)
        },
    );
    let f = faults.clone();
    engine.register_fn(
        "bars",
        move |ctx: &mut StudyContext,
              venue: &str,
              symbol: &str,
              interval: &str,
              range: TimestampRange| {
            let venue = door(series_origin(StoreKindId::Bar, venue), &f)?;
            rows(ctx.bars(venue, symbol, door(series_interval(interval), &f)?, range), &f)
        },
    );

    macro_rules! read_verb {
        ($name:literal, $call:ident, $kind:ident) => {
            let f = faults.clone();
            engine.register_fn($name, move |ctx: &mut StudyContext, venue: &str, symbol: &str| {
                let w = ctx.window();
                let venue = door(series_origin(StoreKindId::$kind, venue), &f)?;
                rows(ctx.$call(venue, symbol, w), &f)
            });
            let f = faults.clone();
            engine.register_fn(
                $name,
                move |ctx: &mut StudyContext, venue: &str, symbol: &str, range: TimestampRange| {
                    let venue = door(series_origin(StoreKindId::$kind, venue), &f)?;
                    rows(ctx.$call(venue, symbol, range), &f)
                },
            );
        };
    }
    read_verb!("quotes", quotes, Quote);
    read_verb!("trades", trades, Trade);
    read_verb!("book_updates", book_updates, Book);
    read_verb!("depth", depth, Depth);
}

/// A script's `venue` or `interval` word typed at the door (`vike_data::series_origin`,
/// `vike_data::series_interval`): a word naming no series RAISES as a store read's failure does.
fn door<T>(typed: Result<T, RefusalData>, faults: &FaultLog) -> Result<T, Box<EvalAltResult>> {
    typed.map_err(|e| raise(faults, StudyError::from(e)))
}

/// One store read's rows as a Rhai array, or the read's own failure RAISED with its typed variant
/// preserved — see [`super::fault`] for how a `StudyError::Data` survives the interpreter.
fn rows<T: Clone + Send + Sync + 'static>(
    read: Result<Vec<T>, vike_data::HistoryStoreError>,
    faults: &FaultLog,
) -> Result<rhai::Array, Box<EvalAltResult>> {
    match read {
        Ok(v) => Ok(v.into_iter().map(Dynamic::from).collect()),
        Err(e) => Err(raise(faults, StudyError::Data(e))),
    }
}

// ---------------------------------------------------------------------------------------------
// the fitting surface
// ---------------------------------------------------------------------------------------------

/// Every key `ctx.fit`'s parameter map accepts.
///
/// ⚠ **An unknown key is REFUSED**, which is the whole reason this list exists as data. A silently
/// ignored `learning_Rate` is a knob the author believes is armed and is not — the defect class
/// `vike_config::CONSUMPTION` exists for, in a place no settings gate can see. The five axes are
/// [`vike_ml_training::GridPoint`]'s own field names, so an author reading LightGBM's documentation types
/// what it says.
pub const FIT_PARAM_KEYS: &[&str] = &[
    "num_leaves",
    "max_depth",
    "min_data_in_leaf",
    "learning_rate",
    "feature_fraction",
    "seed",
    "capture_importance",
    "capture_text",
];

/// The fitting surface: `ctx.fit(x, y, n_cols, params)` and the [`StudyFit`] it returns.
///
/// The argument for this signature is in [`super`]'s module doc — briefly: `TrainData<'_>` is
/// BORROWED and `GridPoint` is a five-field struct, so neither is constructible from a script;
/// this verb takes the two flat arrays and a map, builds both INSIDE the host, and hands back an
/// opaque handle.
fn register_fit(engine: &mut rhai::Engine, faults: &FaultLog) {
    let f = faults.clone();
    engine.register_fn(
        "fit",
        move |ctx: &mut StudyContext,
              x: rhai::Array,
              y: rhai::Array,
              n_cols: i64,
              params: rhai::Map|
              -> Result<StudyFit, Box<EvalAltResult>> {
            fit(ctx, &x, &y, n_cols, &params, &f)
        },
    );

    engine.register_fn("has_text", |fit: &mut StudyFit| fit.text.is_some());
    engine.register_fn("has_importance", |fit: &mut StudyFit| fit.importance.is_some());

    engine.register_fn(
        "predict",
        |fit: &mut StudyFit, row: rhai::Array| -> Result<f64, Box<EvalAltResult>> {
            let r = floats(&row, "predict: row")?;
            fit.model
                .predict_one(&r)
                .map_err(|e| -> Box<EvalAltResult> { format!("predict: {e}").into() })
        },
    );

    // Both artifact accessors RAISE when the learner reported nothing, rather than answering an
    // empty value. `vike_ml_training::Learner::fit_captured`'s own doc makes the asymmetry the CALLER's
    // decision and states which way it falls: an empty importance table positively misinforms
    // ("no feature mattered"), so a study must not be able to write one by accident. The text half
    // is symmetric here for one reason — an empty `model.txt` is an artifact somebody would later
    // try to load.
    engine.register_fn("text", |fit: &mut StudyFit| -> Result<String, Box<EvalAltResult>> {
        fit.text.clone().ok_or_else(|| -> Box<EvalAltResult> {
            "fit.text(): this fit captured no model text. Ask for it with `capture_text: true`, \
             and check `fit.has_text()` — a learner that cannot serialise itself answers none even \
             when asked."
                .into()
        })
    });

    engine.register_fn(
        "importance",
        |fit: &mut StudyFit| -> Result<rhai::Array, Box<EvalAltResult>> {
            let imp = fit.importance.as_ref().ok_or_else(|| -> Box<EvalAltResult> {
                "fit.importance(): this fit captured no importance table. Ask for it with \
                 `capture_importance: true`, and check `fit.has_importance()` — a learner that \
                 cannot report one answers none even when asked. An EMPTY table is not returned in \
                 its place: it would read as `no feature mattered`."
                    .into()
            })?;
            Ok(imp
                .gain
                .iter()
                .zip(imp.splits.iter())
                .enumerate()
                .map(|(i, (gain, splits))| {
                    let mut m = rhai::Map::new();
                    m.insert("feature".into(), Dynamic::from(i as i64));
                    m.insert("gain".into(), Dynamic::from(*gain));
                    m.insert("splits".into(), Dynamic::from(saturating_int(*splits)));
                    Dynamic::from(m)
                })
                .collect())
        },
    );
}

/// `ctx.fit`, as a function so the registration above stays readable.
fn fit(
    ctx: &StudyContext,
    x: &rhai::Array,
    y: &rhai::Array,
    n_cols: i64,
    params: &rhai::Map,
    faults: &FaultLog,
) -> Result<StudyFit, Box<EvalAltResult>> {
    let learner = ctx.learner().ok_or_else(|| {
        raise(faults, StudyError::NoLearner(format!("a {}-column matrix", n_cols.max(0))))
    })?;

    let (point, seed, want) = fit_params(params)?;
    let xs = floats(x, "fit: x")?;
    let ys: Vec<f32> = floats(y, "fit: y")?.into_iter().map(|v| v as f32).collect();
    let n_cols = usize::try_from(n_cols).map_err(|_| -> Box<EvalAltResult> {
        format!("fit: n_cols must be a positive whole number, got {n_cols}").into()
    })?;

    // `TrainData::new` validates the shape HERE rather than letting a trainer discover it forty
    // lines into a CSV — the reason that constructor exists. Its refusal is the study author's to
    // fix, so it is an ordinary rhai error rather than a typed fault.
    let data = TrainData::new(&xs, &ys, n_cols)
        .map_err(|e| -> Box<EvalAltResult> { format!("fit: {e}").into() })?;

    let (model, importance, text) = learner
        .fit_captured(&data, &point, seed, want)
        .map_err(|e| -> Box<EvalAltResult> { format!("fit refused: {e}").into() })?;
    Ok(StudyFit { model: Arc::from(model), importance, text })
}

/// The parameter map as the three things a fit actually takes. Every key is optional; an unknown
/// one is refused by name (see [`FIT_PARAM_KEYS`]).
fn fit_params(params: &rhai::Map) -> Result<(GridPoint, u64, Capture), Box<EvalAltResult>> {
    for k in params.keys() {
        if !FIT_PARAM_KEYS.contains(&k.as_str()) {
            return Err(format!(
                "fit: unknown parameter `{k}`. Accepted: {}.",
                FIT_PARAM_KEYS.join(", ")
            )
            .into());
        }
    }
    let get = |name: &str| params.iter().find(|(k, _)| k.as_str() == name).map(|(_, v)| v);
    let number_value = |name: &str| -> Result<Option<f64>, Box<EvalAltResult>> {
        match get(name) {
            None => Ok(None),
            Some(v) => number(v).map(Some).ok_or_else(|| -> Box<EvalAltResult> {
                format!("fit: `{name}` must be a number, got a `{}`", v.type_name()).into()
            }),
        }
    };
    let flag = |name: &str| -> Result<bool, Box<EvalAltResult>> {
        match get(name) {
            None => Ok(false),
            Some(v) => v.as_bool().map_err(|got| -> Box<EvalAltResult> {
                format!("fit: `{name}` must be true or false, got a `{got}`").into()
            }),
        }
    };

    let mut point = DEFAULT_POINT;
    if let Some(v) = number_value("num_leaves")? {
        point.num_leaves = v as u32;
    }
    if let Some(v) = number_value("max_depth")? {
        point.max_depth = v as i32;
    }
    if let Some(v) = number_value("min_data_in_leaf")? {
        point.min_data_in_leaf = v as u32;
    }
    if let Some(v) = number_value("learning_rate")? {
        point.learning_rate = v;
    }
    if let Some(v) = number_value("feature_fraction")? {
        point.feature_fraction = v;
    }
    // Negative is clamped rather than refused: a seed is an arbitrary label, and `u64::MAX` for a
    // typo'd `-1` would be a different fit under a plausible-looking spelling.
    let seed = number_value("seed")?.unwrap_or(0.0).max(0.0) as u64;
    let want = Capture { importance: flag("capture_importance")?, text: flag("capture_text")? };
    Ok((point, seed, want))
}

/// A Rhai array as `Vec<f64>`, refusing a non-numeric entry by INDEX.
///
/// `what` names the argument so `fit: y` and `predict: row` do not read as one another. Accepts
/// integers as well as floats for the reason [`number`] gives.
fn floats(a: &rhai::Array, what: &str) -> Result<Vec<f64>, Box<EvalAltResult>> {
    let mut out = Vec::with_capacity(a.len());
    for (i, v) in a.iter().enumerate() {
        out.push(number(v).ok_or_else(|| -> Box<EvalAltResult> {
            format!("{what}[{i}] must be a number, got a `{}`", v.type_name()).into()
        })?);
    }
    Ok(out)
}

#[path = "bind_tests.rs"]
#[cfg(test)]
mod bind_tests;
