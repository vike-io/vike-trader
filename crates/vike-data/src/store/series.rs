//! Engine-free series identity + coverage types.
//!
//! [`SeriesId`] and [`SeriesCoverage`] are pure data — a `(kind, venue, symbol, interval, source)`
//! tuple and a handful of integers computed straight from the manifest file-index. They describe
//! the SHAPE of a stored series, not the DataFusion engine that reads it, so they live here rather
//! than in `vike-store` and downstream crates (e.g. `vike-app-core`'s Data-Manager inventory view)
//! can group/roll-up an inventory listing WITHOUT pulling the Arrow/DataFusion tree into their
//! build.
//! `HistoryStoreDataFusion::{list_series, series_coverage, inventory}` (in `vike-store`) produce them;
//! everything here is engine-agnostic.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::refusals::RefusalData;
use crate::store::hist::TimestampRange;
use crate::store::store_kind::{USER_LANE_PREFIX, refuse_an_unknown_lane};
use vike_marketdata::interval::{BarInterval, BarIntervalWord};
use vike_model::{Market, SeriesOrigin, StoreKindId};

/// Identifies one series in a store: the `(kind, venue, symbol, interval, source, market)` tuple its leaf
/// directory `kind=…/venue=…[/market=…][/source=…]/symbol=…[/interval=…]` encodes. `interval` is `Some` for
/// bars (which sub-partition by bar step) and `None` for ticks (quotes/trades). Produced by
/// `HistoryStoreDataFusion::list_series` (which parses it straight back out of the path segments) and
/// fed to `compact_series` / `apply_retention`.
///
/// `Ord` is written out (the origin and the interval have none of their own) as the order of the WORDS,
/// field by field, so `list_series` returns the stable, sorted enumeration it returned while both were
/// text (deterministic maintenance order + easy test assertions). `Serialize`/`Deserialize` (like
/// [`SeriesCoverage`]) so the metadata verbs (`list_series`/`inventory`/`series_gaps`) can ride the
/// datahub RPC wire — it is pure `(kind, venue, symbol, interval, source)` data, not an engine type, and
/// the typed origin and interval cross as their words, the bytes the text wrote. Both `group` and
/// `source` carry `#[serde(default)]`, so an id persisted or sent before either dimension existed
/// still deserializes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct SeriesId {
    /// The `kind=` segment — one of the closed [`StoreKindId`] set.
    pub kind: StoreKindId,
    /// The `venue=` segment: who the series is kept under, a provider of market data (`binance`,
    /// `tardis`) or, for a text kind, a feed (`news`).
    pub venue: SeriesOrigin,
    /// Instrument symbol (e.g. `BTCUSDT`) for a PER-SYMBOL series; **empty** for a grouped one —
    /// see [`SeriesId::group`].
    pub symbol: String,
    /// Bar step (`1m`) for bars; `None` for tick series.
    pub interval: Option<BarInterval>,
    /// `Some(g)` iff this is a GROUPED series (`group=g` in the path), which holds MANY symbols in
    /// one part — told apart by the row-level symbol column — instead of one series per symbol.
    ///
    /// `symbol` is EMPTY in that case, deliberately: a consumer that scans by `id.symbol` then
    /// fails visibly rather than silently scanning `""`. The two are alternatives, not a pair —
    /// exactly one of `symbol`/`group` is meaningful for any given series.
    ///
    /// `#[serde(default)]` so an inventory persisted before grouping existed still deserializes.
    #[serde(default)]
    pub group: Option<String>,
    /// `Some(s)` iff this series' leaf carries a `source=s` segment — the LANE the rows came down,
    /// which is not the venue and not the vendor (`crate::store::store_kind::StoreKindCommitKey::source` is the
    /// vocabulary).
    ///
    /// **`None` is a real value, not a missing one: it means the source was not recorded.** That is
    /// what lets the dimension exist with no migration — every leaf in every store today is
    /// sourceless, reads unchanged and stays that way until a producer is deliberately scoped
    /// (`docs/superpowers/specs/2026-09-07-store-source-dimension-design.md` §6.1). It sits beside
    /// [`SeriesId::interval`] and [`SeriesId::group`], which mean the same kind of thing.
    ///
    /// ⚠ **Unlike `group`, this is NOT an alternative to `symbol`.** A sourced series still has a
    /// symbol or a group; the source is a further dimension above both, which is why the segment
    /// sits under `venue=` and ABOVE `symbol=`/`group=` — see
    /// `HistoryStoreDataFusion::series_dir`'s doc for the structural fact that forces the position.
    ///
    /// ⚠ **Two verbs write a `Some`:** `vike-store`'s `append_quotes_sourced` (decision 0193), for the
    /// recorder's lane of a venue that also has an archive and the holes lane of a tape, and its
    /// `append_bars_sourced`, for bars that are not the venue's own candles
    /// ([`crate::store::store_kind::AGGTRADES_LANE`]). `HistoryStore::scan_quotes_sourced_capped` and
    /// `HistoryStore::load_bars_sourced_capped` are the reads that name a lane, so `inventory` and
    /// `coverage_report` answer for the sourceless leaves and only `list_series` shows a sourced one.
    /// The one-way door of §6.3 is written out at
    /// `parse_series_id` in `vike-store`'s `datafusion_hist`.
    ///
    /// `#[serde(default)]` so an inventory persisted before the dimension existed still
    /// deserializes — the precedent `group` set on the same wire.
    #[serde(default)]
    pub source: Option<String>,
    /// `Some(m)` iff this series' leaf carries a `market=m` segment: WHERE the instrument trades, for a
    /// provider that serves many markets (tardis' crypto exchanges, databento's datasets); the provider
    /// is [`SeriesId::venue`]. A venue's own data has none: its market is the provider, and the store
    /// refuses a write that names both.
    ///
    /// **`None` is a real value**, as [`SeriesId::source`]'s is: the market was not recorded. Every leaf
    /// written before the dimension reads so, and a read that names no market reads only those; a read
    /// that names one reads only its own leaf, never borrowing the market-less one's rows.
    ///
    /// It sits under `venue=` and above `source=`/`symbol=`/`group=`, for the reason `source=` sits
    /// above `symbol=` (`HistoryStoreDataFusion::series_dir`'s doc). `#[serde(default)]` so an id sent
    /// before the dimension still decodes, and skipped while `None`, so every market-less id keeps its
    /// bytes on the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market: Option<Market>,
}

impl PartialOrd for SeriesId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SeriesId {
    /// The words' order, field by field in declaration order: what the derive answered while the origin
    /// and the interval were text.
    fn cmp(&self, other: &Self) -> Ordering {
        let (mine, theirs) =
            (self.interval.map(BarInterval::word), other.interval.map(BarInterval::word));
        let (mine, theirs) = (
            mine.as_ref().map(BarIntervalWord::as_str),
            theirs.as_ref().map(BarIntervalWord::as_str),
        );
        self.kind
            .cmp(&other.kind)
            .then_with(|| self.venue.word().cmp(other.venue.word()))
            .then_with(|| self.symbol.cmp(&other.symbol))
            .then_with(|| mine.cmp(&theirs))
            .then_with(|| self.group.cmp(&other.group))
            .then_with(|| self.source.cmp(&other.source))
            .then_with(|| self.market.cmp(&other.market))
    }
}

impl SeriesId {
    /// A per-symbol series — today's layout, and what every caller predating grouping means.
    pub fn per_symbol(
        kind: StoreKindId,
        venue: SeriesOrigin,
        symbol: impl Into<String>,
        interval: Option<BarInterval>,
    ) -> Self {
        SeriesId {
            kind,
            venue,
            symbol: symbol.into(),
            interval,
            group: None,
            source: None,
            market: None,
        }
    }

    /// A grouped series — one part holding many symbols (see [`SeriesId::group`]).
    pub fn grouped(kind: StoreKindId, venue: SeriesOrigin, group: impl Into<String>) -> Self {
        SeriesId {
            kind,
            venue,
            symbol: String::new(),
            interval: None,
            group: Some(group.into()),
            source: None,
            market: None,
        }
    }

    /// A per-symbol series named by WORDS, for a caller that holds them as text (a request, a store verb's
    /// arguments): `None` when `venue` is no origin a series of `kind` is kept under
    /// ([`SeriesOrigin::of_kind`]) or `interval` is no stored spelling ([`BarInterval::from_word`]).
    pub fn of_words(
        kind: StoreKindId,
        venue: &str,
        symbol: impl Into<String>,
        interval: Option<&str>,
    ) -> Option<Self> {
        let interval = match interval {
            Some(word) => Some(BarInterval::from_word(word)?),
            None => None,
        };
        Some(SeriesId::per_symbol(kind, SeriesOrigin::of_kind(kind, venue)?, symbol, interval))
    }

    /// The same series, addressed inside one SOURCE lane (see [`SeriesId::source`]).
    ///
    /// A builder rather than two more constructors, because every existing call site of
    /// [`SeriesId::per_symbol`] and [`SeriesId::grouped`] across the workspace means "sourceless"
    /// and that stays their answer — neither signature moves. Only a caller holding a lane says so.
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// The same series, addressed in one MARKET of its provider (see [`SeriesId::market`]); a builder
    /// for [`SeriesId::with_source`]'s reason.
    pub fn in_market(mut self, market: Market) -> Self {
        self.market = Some(market);
        self
    }

    /// How this series is named on disk and in a UI: its group if grouped, else its symbol.
    ///
    /// ⚠ **The source is deliberately NOT folded in here.** Two sources of one series share a
    /// label, so a UI that renders only this shows two identical rows — the residual §6.5 names for
    /// the datahub wire, which this method is the local twin of. Widening the label to disambiguate
    /// them would break every consumer that matches a label against a symbol it was given.
    pub fn label(&self) -> &str {
        self.group.as_deref().unwrap_or(&self.symbol)
    }

    /// Whether this series is of one of `kinds` and kept under one of `venues`: the row
    /// [`crate::HistoryStore::inventory_of`] answers.
    pub fn is_among(&self, kinds: &[StoreKindId], venues: &[SeriesOrigin]) -> bool {
        kinds.contains(&self.kind) && venues.contains(&self.venue)
    }
}

/// The origin a `kind` series whose `venue=` word is `word` is kept under ([`SeriesOrigin::of_kind`]): the door
/// a caller holding the word as TEXT (a request, a command line, a profile) types it through before it names a
/// `crate::HistoryStore` verb, which takes the typed origin alone.
///
/// # Errors
/// [`RefusalData::SeriesUnaddressable`] naming the word, when no origin of the kind spells it.
pub fn series_origin(kind: StoreKindId, word: &str) -> Result<SeriesOrigin, RefusalData> {
    SeriesOrigin::of_kind(kind, word)
        .ok_or_else(|| RefusalData::series_unaddressable(kind, format!("the venue {word:?}")))
}

/// The bar interval `word` names ([`BarInterval::from_word`]): [`series_origin`]'s twin for a bar verb's interval.
///
/// # Errors
/// [`RefusalData::SeriesUnaddressable`] naming the word, when it is no stored spelling.
pub fn series_interval(word: &str) -> Result<BarInterval, RefusalData> {
    BarInterval::from_word(word).ok_or_else(|| {
        RefusalData::series_unaddressable(StoreKindId::Bar, format!("the interval {word:?}"))
    })
}

/// The liveness key of one series, `{kind}/{venue}/{label}` ([`SeriesId::label`]): the one spelling
/// the recorder's writer, its loss report, the subscription set and the silence watchdog join on. A
/// changed spelling makes a subscription match no liveness row.
pub fn series_key(kind: impl std::fmt::Display, venue: &str, label: &str) -> String {
    format!("{kind}/{venue}/{label}")
}

/// A [`series_key`]'s `(kind, venue, label)`, or `None` for fewer than three parts. A `/` in a symbol
/// survives: the key splits into at most three parts.
pub fn parse_series_key(key: &str) -> Option<(&str, &str, &str)> {
    let mut parts = key.splitn(3, '/');
    Some((parts.next()?, parts.next()?, parts.next()?))
}

/// **Parse an INPUT name** (decision 0271), `VENUE:SYMBOL:INTERVAL` or `LANE:VENUE:SYMBOL:INTERVAL`,
/// into the bar series it reads and one bar's length in ms: the CLI's series spec (`vike-trader data history
/// get`), with the `source=` lane before it. The venue comes first and the interval last, and what lies
/// between is the symbol, which holds at most one `:` (a hyperliquid builder-dex coin,
/// `hyperliquid:XYZ:TSLAUSDC.P:1h`, decision 0290). So a first part that is a venue of the roster
/// (`vike_model::VENUES`) opens the name, and any other first part of four or five is a lane: one the store
/// declares or a user's ([`refuse_an_unknown_lane`]). The interval is one with a length, because an
/// input is read as of its bars' close. A pure parser: the symbol is as typed, and a reader holding the
/// venue's kept list reads it as decision 0290 reads a name (`vike_backtest::run::KeptRows::store_name`).
/// Here, below both readers, because a backtest (`vike_backtest::run::data_plan`) and a live mount
/// (`vike-tradehub`) read the same names.
///
/// **A perpetual's perp metrics** (decision 0328, verdict 4): `perp_metrics:VENUE:SYMBOL`, the store kind's word
/// first, reads that perp's `kind=perp_metrics` series (its symbol holds at most one `:`, as a bar input's), with no
/// interval and a length of `0`: a row is read once `now >= ts`. A first part `perp_metrics` is never a lane (no lane
/// is named so).
///
/// # Errors
/// The sentence naming the spelling and what it breaks.
pub fn parse_input_name(name: &str) -> Result<(SeriesId, i64), String> {
    let parts: Vec<&str> = name.split(':').collect();
    let perp = parts.first() == Some(&StoreKindId::PerpMetrics.word());
    let (lane, rest) = match parts.split_first() {
        Some((_, rest)) if perp => (None, rest),
        Some((first, rest)) if parts.len() > 3 && !vike_model::VENUES.contains(first) => {
            (Some(*first), rest)
        }
        _ => (None, parts.as_slice()),
    };
    let (venue, symbol, interval) = match rest {
        [venue, symbol @ ..] if perp && (1..=2).contains(&symbol.len()) => {
            (*venue, symbol.join(":"), "")
        }
        [venue, symbol @ .., interval] if !perp && (1..=2).contains(&symbol.len()) => {
            (*venue, symbol.join(":"), *interval)
        }
        _ => {
            return Err(format!(
                "the input name {name:?} is not VENUE:SYMBOL:INTERVAL (a venue's own candles, as \
                 `vike-trader data history get` names a series; a builder-dex symbol holds one `:`, \
                 `hyperliquid:XYZ:TSLAUSDC.P:1h`) or LANE:VENUE:SYMBOL:INTERVAL (a lane of the store, \
                 such as a CSV import's `{USER_LANE_PREFIX}<label>`), nor perp_metrics:VENUE:SYMBOL (a \
                 perpetual's stored perp metrics)"
            ));
        }
    };
    if rest.iter().any(|p| p.is_empty() || p.trim() != *p) {
        return Err(format!(
            "the input name {name:?} has an empty or padded part: VENUE, SYMBOL and INTERVAL are \
             each a word"
        ));
    }
    let kind = if perp { StoreKindId::PerpMetrics } else { StoreKindId::Bar };
    let Some(origin) = SeriesOrigin::of_kind(kind, venue) else {
        let series = format!("the input name {name:?}");
        return Err(RefusalData::series_unaddressable(kind, series).rendered());
    };
    if perp {
        return Ok((SeriesId::per_symbol(kind, origin, symbol, None), 0));
    }
    let bar = BarInterval::from_word(interval);
    let Some((bar, interval_ms)) = bar.and_then(|bar| Some((bar, bar.step_ms()?))) else {
        return Err(format!(
            "the input name {name:?} has the interval {interval:?}, which is not a bar length (a \
             count then a unit, such as 1m, 4h or 1d): an input is read as of its bars' close, so its \
             bars need one"
        ));
    };
    let id = SeriesId::per_symbol(kind, origin, symbol, Some(bar));
    let id = match lane {
        Some(lane) => {
            refuse_an_unknown_lane(lane).map_err(|e| format!("the input name {name:?}: {e}"))?;
            id.with_source(lane)
        }
        None => id,
    };
    Ok((id, interval_ms))
}

/// **How far before its first decision a perp-metrics input is read** (decision 0328, verdict 4): a thousand hours, a
/// thousand rows of an hourly series, so a strategy warms a statistic of it on its first bar. The one depth a backtest
/// (`vike_backtest`'s `load_inputs`, before its window) and a live mount (`vike-tradehub`'s opener, before now) read,
/// so both hand a strategy the same history.
pub const PERP_METRICS_INPUT_HISTORY_MS: i64 = 1_000 * vike_model::MS_PER_HOUR;

/// The series a reader's OWN symbol is, which a ONE-PART input name reads at another bar length
/// ([`parse_input_name_for`]): the venue and symbol it trades, and the lane it reads its own bars from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesOwn<'a> {
    pub venue: &'a str,
    pub symbol: &'a str,
    pub lane: Option<&'a str>,
}

/// **Parse an input name as a reader with its own symbol reads it** (decision 0271): `INTERVAL` alone
/// (`"1d"`) is `own` at that bar length, in its lane; `perp_metrics` alone is `own`'s perp metrics (decision 0328);
/// any other spelling is [`parse_input_name`]'s. The
/// one grammar a backtest (`vike_backtest::run::data_plan`, `own` its profile's one symbol) and a live mount
/// (`vike-tradehub`, `own` the mount's symbol) read names by. `own` is `Err(why)` for a reader that has
/// no one own symbol (a run of several symbols, of a file): a one-part name is then refused with `why`. The short form
/// `perp_metrics` of a reader of several symbols is read once per symbol, each as `own` (decision 0328's amendment of
/// 2026-12-16: `vike_backtest`'s `resolve_inputs`, `vike_core`'s `open_mount_inputs` for each leg).
///
/// # Errors
/// [`parse_input_name`]'s sentence, `own`'s, or the one saying a one-part name is no bar length.
pub fn parse_input_name_for(
    name: &str,
    own: Result<SeriesOwn<'_>, String>,
) -> Result<(SeriesId, i64), String> {
    if name.contains(':') {
        return parse_input_name(name);
    }
    // `perp_metrics` alone: the reader's own perpetual's perp metrics (its symbol's series, no lane: the kind has none).
    let perp = name == StoreKindId::PerpMetrics.word();
    if !perp && BarInterval::from_word(name).and_then(BarInterval::step_ms).is_none() {
        return Err(format!(
            "the input name {name:?} is one part, the reader's own symbol at a bar length, and {name:?} \
             is not one (a count then a unit, such as 1m, 4h or 1d)"
        ));
    }
    let SeriesOwn { venue, symbol, lane } = own.map_err(|why| {
        format!(
            "the input name {name:?} names the reader's own symbol at another bar length (or its perp \
             metrics), and {why}: name the series in full, VENUE:SYMBOL:INTERVAL or perp_metrics:VENUE:SYMBOL"
        )
    })?;
    let spelled = match lane {
        _ if perp => format!("{name}:{venue}:{symbol}"),
        Some(lane) => format!("{lane}:{venue}:{symbol}:{name}"),
        None => format!("{venue}:{symbol}:{name}"),
    };
    parse_input_name(&spelled).map_err(|e| format!("the input name {name:?} reads {e}"))
}

/// **The `[inputs]` rows that do not parse** (decision 0271): the one load-time check of a remap table,
/// `"<the name the code writes>" = "<the series to read instead>"`, which both profiles run (the backtest's
/// `vike_backtest::run::profile::ProfileBacktest::validate`, the daemon's `vike_tradehub::config::ProfileDaemon`'s).
/// Both names of every row go through [`parse_input_name_for`] against `own`; each that does not parse is
/// `(name, read, why)`, in row order. Each profile words its own refusal from it: the backtest's sentence is
/// a refusal site its published profile reference reads from its own source.
pub fn unparsed_input_rows<'a>(
    inputs: &'a std::collections::BTreeMap<String, String>,
    own: Result<SeriesOwn<'_>, String>,
) -> Vec<(&'a str, &'a str, String)> {
    let mut out = Vec::new();
    for (name, read) in inputs {
        for spelled in [name, read] {
            if let Err(e) = parse_input_name_for(spelled, own.clone()) {
                out.push((name.as_str(), read.as_str(), e));
            }
        }
    }
    out
}

/// Cheap per-series coverage, computed from the manifest file-index (NO DataFusion scan).
/// `bytes` is the summed on-disk size of the part files; everything else comes from the manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct SeriesCoverage {
    pub first_timestamp: i64,
    pub last_timestamp: i64,
    pub rows: u64,
    pub bytes: u64,
    pub parts: usize,
    pub dates: usize,
}

impl SeriesCoverage {
    /// The inclusive `(floor, top)` of `range` this series' rows can occupy, or `None` when its span
    /// misses `range`. A coverage that counted no rows says nothing about where they end, so its top
    /// is the range's own end.
    pub fn span_in(&self, range: TimestampRange) -> Option<(i64, i64)> {
        let floor = range.start.map_or(self.first_timestamp, |l| l.max(self.first_timestamp));
        let upper = range.end.unwrap_or(i64::MAX);
        let top = if self.rows > 0 { upper.min(self.last_timestamp) } else { upper };
        (top >= floor).then_some((floor, top))
    }
}

/// The EXECUTION-HISTORY catalog of one time window ([`crate::HistoryStore::execution_series`]): what the
/// Tearsheet reads instead of the whole inventory, which on the CI box was 212 KB for ~820 series to find the ~22
/// it reads (2026-11-17). There is no account filter: the account is a COLUMN of an `exec_fill` row, not a
/// series dimension, so no series-level answer can know it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExecutionSeries {
    /// Every `kind=exec_fill` and `kind=exec_order` series of the asked venue and symbol whose span reaches
    /// the window ([`SeriesCoverage::span_in`]), with its coverage, in the inventory's order.
    pub series: Vec<(SeriesId, SeriesCoverage)>,
    /// Every venue holding an execution series, with its symbols, whatever the window and the filters: the
    /// filters' choices.
    pub venues: BTreeMap<String, BTreeSet<String>>,
}

impl ExecutionSeries {
    /// THE fold, over an inventory: the store's default answers with it over its own, and a client of a
    /// datahub too old for the verb over the whole inventory it fetched instead.
    pub fn of(
        inventory: Vec<(SeriesId, SeriesCoverage)>,
        venue: Option<SeriesOrigin>,
        symbol: Option<&str>,
        range: TimestampRange,
    ) -> Self {
        let mut out = Self::default();
        for (id, coverage) in inventory {
            if !matches!(id.kind, StoreKindId::ExecFill | StoreKindId::ExecOrder) {
                continue;
            }
            out.venues.entry(id.venue.word().to_string()).or_default().insert(id.symbol.clone());
            let wanted =
                venue.is_none_or(|v| v == id.venue) && symbol.is_none_or(|s| s == id.symbol);
            if wanted && coverage.span_in(range).is_some() {
                out.series.push((id, coverage));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_model::Venue;

    /// A venue's own data, from its word (the fixtures below name venues by word).
    fn origin(word: &str) -> SeriesOrigin {
        SeriesOrigin::from_word(word).unwrap()
    }

    /// **Absence is a valid value, and the wire proves it.** An id serialized before the dimension
    /// existed carries no `source` key at all; `#[serde(default)]` is what turns that into `None`
    /// rather than into a decode error, which is the whole reason this field could be added to a
    /// type that rides the datahub RPC wire without a `PROTO_VERSION` bump (the design's §6.5).
    #[test]
    fn an_id_persisted_before_the_dimension_existed_still_decodes() {
        let legacy = r#"{"kind":"bar","venue":"binance","symbol":"BTCUSDT","interval":"1m"}"#;
        let id: SeriesId = serde_json::from_str(legacy).expect("a pre-source id must decode");
        assert_eq!(
            id,
            SeriesId::per_symbol(
                StoreKindId::Bar,
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::from_word("1m")
            )
        );
        assert_eq!(id.source, None);
        assert_eq!(id.group, None, "the `group` precedent this field copies still holds");

        // ...and the ANTI-VACUITY control: a payload that DOES carry one is not silently dropped
        // on the way in, which is what a `#[serde(skip)]` or a missing field would look like from
        // the assertion above alone.
        let sourced = r#"{"kind":"bar","venue":"binance","symbol":"BTCUSDT","interval":"1m",
                          "group":null,"source":"recorder"}"#;
        let id: SeriesId = serde_json::from_str(sourced).expect("a sourced id must decode");
        assert_eq!(id.source.as_deref(), Some("recorder"));
    }

    /// A round trip through JSON is lossless in both states, so an inventory that crosses the wire
    /// and comes back addresses the same leaf.
    #[test]
    fn a_source_survives_a_round_trip_and_so_does_its_absence() {
        for id in [
            SeriesId::per_symbol(
                StoreKindId::Quote,
                SeriesOrigin::venue(Venue::Polymarket),
                "TOK",
                None,
            ),
            SeriesId::per_symbol(
                StoreKindId::Quote,
                SeriesOrigin::venue(Venue::Polymarket),
                "TOK",
                None,
            )
            .with_source("pmxt"),
            SeriesId::grouped(StoreKindId::Book, SeriesOrigin::venue(Venue::Polymarket), "btc-5m")
                .with_source("recorder"),
        ] {
            let back: SeriesId =
                serde_json::from_str(&serde_json::to_string(&id).unwrap()).unwrap();
            assert_eq!(back, id);
        }
    }

    /// **Two lanes of one series are two DIFFERENT ids** — the property the whole dimension rests
    /// on, and the one a derived `PartialEq`/`Hash`/`Ord` gives for free ONLY while the field is
    /// actually part of the struct. A `#[serde(skip)]` or a hand-written `PartialEq` that forgot it
    /// would make the archive's copy and the recorder's compare EQUAL, at which point
    /// `list_series` dedups them away and the two can never be told apart again.
    #[test]
    fn two_lanes_of_one_series_are_two_ids() {
        let base = SeriesId::per_symbol(
            StoreKindId::Book,
            SeriesOrigin::venue(Venue::Polymarket),
            "TOK",
            None,
        );
        let archive = base.clone().with_source("pmxt");
        let recorded = base.clone().with_source("recorder");
        assert_ne!(archive, recorded);
        assert_ne!(archive, base, "a sourced id is not its own sourceless leaf");
        // Sorted enumeration order stays total and deterministic across the three.
        let mut all = vec![recorded.clone(), base.clone(), archive.clone()];
        all.sort();
        assert_eq!(all, vec![base, archive, recorded]);
    }

    /// Row 10's table: the home spells every builder's `{}/{}/{}` byte for byte, over every kind, a
    /// grouped label and a symbol with a `/`, and hands the same three fields back.
    #[test]
    fn a_series_key_is_the_one_spelling_and_parses_back() {
        let id =
            SeriesId::grouped(StoreKindId::Book, SeriesOrigin::venue(Venue::Polymarket), "btc-5m");
        assert_eq!(series_key(id.kind, id.venue.word(), id.label()), "book/polymarket/btc-5m");
        for kind in [StoreKindId::Quote, StoreKindId::Trade, StoreKindId::Book, StoreKindId::Depth]
        {
            for (venue, label) in
                [("binance", "BTCUSDT.P"), ("polymarket", "group=btc-5m"), ("oanda", "EUR/USD/x")]
            {
                let key = series_key(kind, venue, label);
                assert_eq!(key, format!("{kind}/{venue}/{label}"));
                let word = kind.to_string();
                assert_eq!(parse_series_key(&key), Some((word.as_str(), venue, label)));
                assert_eq!(key.split('/').nth(1), Some(venue), "a venue is the second field");
            }
        }
        assert_eq!(parse_series_key("depth/binance"), None, "two parts are no series key");
        assert_eq!(parse_series_key(""), None);
        assert_eq!(parse_series_key("a/b/"), Some(("a", "b", "")), "as `splitn` always read it");
    }

    /// **The window's execution series, filters applied, and every venue still pickable**: a bar series and
    /// the exec series whose span misses the window are not answered, a venue or symbol filter keeps its
    /// own, and the choices list every exec series whatever was asked.
    #[test]
    fn execution_series_answers_the_windows_exec_series_and_every_choice() {
        let cov = |first, last| SeriesCoverage {
            first_timestamp: first,
            last_timestamp: last,
            rows: 2,
            ..SeriesCoverage::default()
        };
        let fill = |venue, symbol| {
            SeriesId::per_symbol(StoreKindId::ExecFill, origin(venue), symbol, None)
        };
        let order = |venue, symbol| {
            SeriesId::per_symbol(StoreKindId::ExecOrder, origin(venue), symbol, None)
        };
        let bars = SeriesId::per_symbol(
            StoreKindId::Bar,
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::from_word("1m"),
        );
        let inventory = vec![
            (bars, cov(0, 1_000)),
            (fill("binance", "BTCUSDT"), cov(100, 500)),
            (order("binance", "BTCUSDT"), cov(100, 300)),
            (fill("binance", "ETHUSDT"), cov(10, 50)),
            (fill("okx", "BTC-USDT"), cov(400, 900)),
            // counted no rows: its span says nothing, so any window that reaches its start reaches it
            (fill("bybit", "SOLUSDT"), SeriesCoverage::default()),
        ];
        let keys = |answer: &ExecutionSeries| {
            answer
                .series
                .iter()
                .map(|(id, _)| format!("{}/{}/{}", id.kind, id.venue, id.symbol))
                .collect::<Vec<_>>()
        };
        let window = TimestampRange::of(400, 600);
        let all = ExecutionSeries::of(inventory.clone(), None, None, window);
        assert_eq!(
            keys(&all),
            ["exec_fill/binance/BTCUSDT", "exec_fill/okx/BTC-USDT", "exec_fill/bybit/SOLUSDT"]
        );
        let choices: Vec<(&str, Vec<&str>)> = all
            .venues
            .iter()
            .map(|(v, s)| (v.as_str(), s.iter().map(String::as_str).collect()))
            .collect();
        let expected = vec![
            ("binance", vec!["BTCUSDT", "ETHUSDT"]),
            ("bybit", vec!["SOLUSDT"]),
            ("okx", vec!["BTC-USDT"]),
        ];
        assert_eq!(choices, expected, "every exec series is a choice, the window's or not");

        let okx = ExecutionSeries::of(inventory.clone(), Some(origin("okx")), None, window);
        assert_eq!(keys(&okx), ["exec_fill/okx/BTC-USDT"]);
        assert_eq!(okx.venues, all.venues, "a filter narrows the series, never the choices");
        let eth = ExecutionSeries::of(
            inventory.clone(),
            Some(origin("binance")),
            Some("ETHUSDT"),
            window,
        );
        assert!(eth.series.is_empty(), "its rows end before the window");
        let open = TimestampRange { start: None, end: Some(300) };
        let early = ExecutionSeries::of(inventory, Some(origin("binance")), Some("BTCUSDT"), open);
        assert_eq!(keys(&early), ["exec_fill/binance/BTCUSDT", "exec_order/binance/BTCUSDT"]);
        assert_eq!(cov(100, 500).span_in(TimestampRange::of(0, 300)), Some((100, 300)));
        assert_eq!(cov(100, 500).span_in(TimestampRange::of(501, 900)), None);
    }

    /// **The typed id writes the bytes the text did**: every field of an id main held as text (the origin, the
    /// interval) crosses as its word, so `ListSeries`/`Inventory` keep their bytes, and the order of a sorted
    /// listing is the words' order, as the derived `Ord` over the text was (`15m` < `1h` < `1m`; `binance` <
    /// `news` < `tardis`).
    #[test]
    fn the_typed_id_writes_the_bytes_and_keeps_the_order_the_text_did() {
        #[derive(serde::Serialize, PartialEq, Eq, PartialOrd, Ord)]
        struct TextId<'a> {
            kind: StoreKindId,
            venue: &'a str,
            symbol: &'a str,
            interval: Option<&'a str>,
            group: Option<&'a str>,
            source: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            market: Option<Market>,
        }
        let id = |kind, venue, symbol, interval| TextId {
            kind,
            venue,
            symbol,
            interval,
            group: None,
            source: None,
            market: None,
        };
        let text = [
            id(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m")),
            id(StoreKindId::Bar, "binance", "BTCUSDT", Some("1h")),
            TextId {
                source: Some("user-hourly"),
                ..id(StoreKindId::Bar, "binance", "BTCUSDT", Some("15m"))
            },
            id(StoreKindId::Bar, "bybit", "BTCUSDT", Some("funding")),
            id(StoreKindId::Text, "news", "rss", None),
            TextId {
                market: Market::from_word("binance"),
                ..id(StoreKindId::Trade, "tardis", "BTCUSDT", None)
            },
            TextId {
                group: Some("btc-5m"),
                source: Some("recorder"),
                ..id(StoreKindId::Book, "polymarket", "", None)
            },
            id(StoreKindId::ExecFill, "user", "ETHUSDT", None),
        ];
        let typed: Vec<SeriesId> = text
            .iter()
            .map(|t| SeriesId {
                kind: t.kind,
                venue: SeriesOrigin::of_kind(t.kind, t.venue).unwrap(),
                symbol: t.symbol.to_string(),
                interval: t.interval.map(|w| BarInterval::from_word(w).unwrap()),
                group: t.group.map(str::to_string),
                source: t.source.map(str::to_string),
                market: t.market,
            })
            .collect();
        for (typed, text) in typed.iter().zip(&text) {
            let json = serde_json::to_string(typed).unwrap();
            assert_eq!(json, serde_json::to_string(text).unwrap());
            assert_eq!(&serde_json::from_str::<SeriesId>(&json).unwrap(), typed, "{json}");
        }
        let mut by_type: Vec<usize> = (0..text.len()).collect();
        by_type.sort_by(|&a, &b| typed[a].cmp(&typed[b]));
        let mut by_text: Vec<usize> = (0..text.len()).collect();
        by_text.sort_by(|&a, &b| text[a].cmp(&text[b]));
        assert_eq!(by_type, by_text, "a sorted listing keeps the text's order");
    }

    /// The label is the SYMBOL-or-group answer and the source is not folded into it — stated as a
    /// test because the residual it leaves (two identical-looking rows in a UI) is declared on
    /// [`SeriesId::label`]'s own doc, and a future "helpful" widening would break every consumer
    /// that matches a label against a symbol it was handed.
    #[test]
    fn the_label_ignores_the_source() {
        let id = SeriesId::per_symbol(
            StoreKindId::Book,
            SeriesOrigin::venue(Venue::Polymarket),
            "TOK",
            None,
        )
        .with_source("pmxt");
        assert_eq!(id.label(), "TOK");
        assert_eq!(
            SeriesId::grouped(StoreKindId::Book, SeriesOrigin::venue(Venue::Polymarket), "g")
                .with_source("pmxt")
                .label(),
            "g"
        );
    }
}
