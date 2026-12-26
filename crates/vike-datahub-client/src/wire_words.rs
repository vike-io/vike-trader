//! **The datahub wire's closed words, as numbers** (`vike_hub_protocol::wire_code`, the owner's rule of 2026-12-02:
//! our wires carry typed numbers; text only at a venue's API, in settings or on a person's display). Each
//! `vike_hub_protocol::vocabulary!` below is one closed vocabulary a request or a reply names: its CODE in a msgpack
//! body (every hub's own body between our processes), its WORD in JSON (what a page reads through the door, a golden,
//! a log), so the JSON is byte for byte what it was. A word the vocabulary does not hold (a user's lane, a symbol
//! set's `Auto`, an older spelling) crosses as the text it is, and every `from_word` is the EXACT inverse of its
//! `word`, so a text reads back as it was sent.
//!
//! The TWINS (`SeriesIdWire`, and the removal plan's, the execution catalog's and the symbol set's) are `vike_data`'s
//! types as THIS wire writes them. `vike_data`'s own serde crosses the sandbox pipe and the backtesthub's wire too, and
//! a type's global serde moves only with every wire that writes it, so the datahub converts at its own fields, each
//! `#[serde(with = ...)]` one of the modules here. A twin's readable form is its type's JSON, field for field, and
//! each conversion destructures its type whole: a field added there does not compile here until the twin carries it.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use vike_catalog::HistoryChannelLane;
use vike_data::archive_day::{import_format_code, import_format_of_code};
use vike_data::datasets::SymbolSet;
use vike_data::store::removal::{
    RemovalOutcome, RemovalPlan, RemovalPlanKeyGroup, RemovalPlanSeries, SeriesSelector,
};
use vike_data::{ExecutionSeries, SeriesCoverage, SeriesId};
use vike_marketdata::interval::BarInterval;
use vike_model::{Market, SeriesOrigin, StoreKindId, StreamLabel};

vike_hub_protocol::vocabulary! {
    /// Who a series is kept under, a venue, a provider of market data or a feed: `vike_model::SeriesOrigin::code`
    /// (a venue's own data is the venue's `vike_model::Venue::code`). Every venue word the datahub's requests and
    /// replies carry.
    pub(crate) mod origin: SeriesOrigin as "series origin" {
        code: |v: &SeriesOrigin| u64::from(v.code()),
        from_code: |c: u64| u16::try_from(c).ok().and_then(SeriesOrigin::from_code),
        word: |v: &SeriesOrigin| v.word().to_owned(),
        from_word: SeriesOrigin::from_word,
    }
}

vike_hub_protocol::vocabulary! {
    /// A bar interval: `vike_marketdata::interval::BarInterval::code`.
    pub(crate) mod interval: BarInterval as "bar interval" {
        code: |v: &BarInterval| v.code(),
        from_code: BarInterval::from_code,
        word: |v: &BarInterval| v.word().as_str().to_owned(),
        from_word: BarInterval::from_word,
    }
}

vike_hub_protocol::vocabulary! {
    /// A store kind: `vike_model::StoreKindId::code`.
    pub(crate) mod store_kind: StoreKindId as "store kind" {
        code: |v: &StoreKindId| u64::from(v.code()),
        from_code: |c: u64| u8::try_from(c).ok().and_then(StoreKindId::from_code),
        word: |v: &StoreKindId| v.word().to_owned(),
        from_word: StoreKindId::from_word,
    }
}

vike_hub_protocol::vocabulary! {
    /// A market-data lane: `vike_model::StreamLabel::code`. Its word on this wire is its serde tag, the variant name
    /// (`Trades`), not its label (`trades`): the crate's `CLAUDE.md` lane trap.
    pub(crate) mod stream_label: StreamLabel as "stream label" {
        code: |v: &StreamLabel| u64::from(v.code()),
        from_code: StreamLabel::from_code,
        word: |v: &StreamLabel| format!("{v:?}"),
        from_word: |w: &str| StreamLabel::ALL.into_iter().find(|label| format!("{label:?}") == w),
    }
}

vike_hub_protocol::vocabulary! {
    /// A backfill lane, by its name (`vike_catalog::HistoryChannelLane::name`): `HistoryChannelLane::code`.
    pub(crate) mod backfill_lane: String as "backfill lane" {
        code: |v: &String| HistoryChannelLane::from_name(v).map_or(0, |lane| u64::from(lane.code())),
        from_code: |c: u64| {
            u8::try_from(c).ok().and_then(HistoryChannelLane::from_code).map(|lane| lane.name().to_owned())
        },
        word: |v: &String| v.clone(),
        from_word: |w: &str| HistoryChannelLane::from_name(w).map(|lane| lane.name().to_owned()),
    }
}

vike_hub_protocol::vocabulary! {
    /// An archive format id (`dukascopy-bi5`): `vike_data::archive_day::IMPORT_FORMAT_CODES`.
    pub(crate) mod import_format: String as "import format" {
        code: |v: &String| import_format_code(v).map_or(0, u64::from),
        from_code: |c: u64| u8::try_from(c).ok().and_then(import_format_of_code).map(str::to_owned),
        word: |v: &String| v.clone(),
        from_word: |w: &str| import_format_code(w).map(|_| w.to_owned()),
    }
}

vike_hub_protocol::vocabulary! {
    /// A calendar day as ISO `YYYY-MM-DD`: its day number since 0001-01-01 (`chrono`'s `num_days_from_ce`, day 1).
    /// A text that is no canonical date (`2026-1-5`) crosses as the text it is.
    pub(crate) mod day: String as "calendar day" {
        code: |v: &String| day_code(v).unwrap_or(0),
        from_code: |c: u64| {
            i32::try_from(c).ok().and_then(NaiveDate::from_num_days_from_ce_opt).map(|d| iso_day(&d))
        },
        word: |v: &String| v.clone(),
        from_word: |w: &str| day_code(w).map(|_| w.to_owned()),
    }
}

/// The ISO `YYYY-MM-DD` spelling of `day`.
fn iso_day(day: &NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// The [`day`] number of `word` when it is a canonical ISO date of the common era, else `None`.
fn day_code(word: &str) -> Option<u64> {
    let day = NaiveDate::parse_from_str(word, "%Y-%m-%d").ok()?;
    let number = u64::try_from(day.num_days_from_ce()).ok().filter(|n| *n > 0)?;
    (iso_day(&day) == word).then_some(number)
}

/// A map keyed by venue words (`String`), each key as [`origin`]'s text form writes it.
pub(crate) mod origin_keys {
    use super::*;

    /// One key, written as [`origin`]'s text form writes it.
    pub(super) struct Key<'a>(pub(super) &'a str);

    impl Serialize for Key<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            super::origin::text::serialize(self.0, s)
        }
    }

    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    struct KeyIn(String);

    impl<'de> Deserialize<'de> for KeyIn {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            super::origin::text::deserialize(d).map(KeyIn)
        }
    }

    pub(crate) fn serialize<V: Serialize, S: Serializer>(
        map: &BTreeMap<String, V>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_map(map.iter().map(|(key, value)| (Key(key), value)))
    }

    pub(crate) fn deserialize<'de, V: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, V>, D::Error> {
        Ok(BTreeMap::<KeyIn, V>::deserialize(d)?
            .into_iter()
            .map(|(key, value)| (key.0, value))
            .collect())
    }
}

/// [`SeriesId`] as this wire writes it: its kind, origin and interval as codes in a binary body; its own JSON in a
/// readable one (the module doc).
#[derive(Serialize, Deserialize)]
#[serde(rename = "SeriesId")]
struct SeriesIdWire<'a> {
    #[serde(with = "store_kind")]
    kind: StoreKindId,
    #[serde(with = "origin")]
    venue: SeriesOrigin,
    symbol: Cow<'a, str>,
    #[serde(default, with = "interval::option")]
    interval: Option<BarInterval>,
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    market: Option<Market>,
}

impl<'a> From<&'a SeriesId> for SeriesIdWire<'a> {
    fn from(id: &'a SeriesId) -> Self {
        let SeriesId { kind, venue, symbol, interval, group, source, market } = id;
        SeriesIdWire {
            kind: *kind,
            venue: *venue,
            symbol: Cow::Borrowed(symbol),
            interval: *interval,
            group: group.clone(),
            source: source.clone(),
            market: *market,
        }
    }
}

impl From<SeriesIdWire<'_>> for SeriesId {
    fn from(wire: SeriesIdWire<'_>) -> Self {
        let SeriesIdWire { kind, venue, symbol, interval, group, source, market } = wire;
        SeriesId { kind, venue, symbol: symbol.into_owned(), interval, group, source, market }
    }
}

/// One [`SeriesId`] field.
pub(crate) mod series_id {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(id: &SeriesId, s: S) -> Result<S::Ok, S::Error> {
        SeriesIdWire::from(id).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<SeriesId, D::Error> {
        SeriesIdWire::deserialize(d).map(SeriesId::from)
    }
}

/// A `Vec<SeriesId>` field.
pub(crate) mod series_ids {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(ids: &[SeriesId], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(ids.iter().map(SeriesIdWire::from))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SeriesId>, D::Error> {
        Ok(Vec::<SeriesIdWire<'static>>::deserialize(d)?.into_iter().map(SeriesId::from).collect())
    }
}

/// A `Vec<(SeriesId, T)>` field: the inventory's rows, a delete's failures.
pub(crate) mod series_pairs {
    use super::*;

    pub(crate) fn serialize<T: Serialize, S: Serializer>(
        rows: &[(SeriesId, T)],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(rows.iter().map(|(id, value)| (SeriesIdWire::from(id), value)))
    }

    pub(crate) fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<(SeriesId, T)>, D::Error> {
        let rows = Vec::<(SeriesIdWire<'static>, T)>::deserialize(d)?;
        Ok(rows.into_iter().map(|(id, value)| (SeriesId::from(id), value)).collect())
    }
}

/// An [`ExecutionSeries`] field: its series as [`series_pairs`], its venues keyed as [`origin_keys`] (each venue's
/// symbols are the venue's own words).
pub(crate) mod execution_series {
    use super::*;

    #[derive(Serialize)]
    #[serde(rename = "ExecutionSeries")]
    struct Out<'a> {
        #[serde(with = "series_pairs")]
        series: &'a [(SeriesId, SeriesCoverage)],
        #[serde(with = "origin_keys")]
        venues: &'a BTreeMap<String, BTreeSet<String>>,
    }

    #[derive(Deserialize)]
    struct In {
        #[serde(with = "series_pairs")]
        series: Vec<(SeriesId, SeriesCoverage)>,
        #[serde(with = "origin_keys")]
        venues: BTreeMap<String, BTreeSet<String>>,
    }

    pub(crate) fn serialize<S: Serializer>(
        value: &ExecutionSeries,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let ExecutionSeries { series, venues } = value;
        Out { series, venues }.serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<ExecutionSeries, D::Error> {
        let In { series, venues } = In::deserialize(d)?;
        Ok(ExecutionSeries { series, venues })
    }
}

/// [`SeriesSelector`] as this wire writes it (the module doc).
#[derive(Serialize, Deserialize)]
#[serde(rename = "SeriesSelector")]
struct SeriesSelectorWire {
    #[serde(with = "store_kind")]
    kind: StoreKindId,
    #[serde(with = "origin")]
    venue: SeriesOrigin,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default)]
    group: Option<String>,
    #[serde(default, with = "interval::text_option")]
    interval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

impl From<SeriesSelector> for SeriesSelectorWire {
    fn from(selector: SeriesSelector) -> Self {
        let SeriesSelector { kind, venue, symbol, group, interval, source } = selector;
        SeriesSelectorWire { kind, venue, symbol, group, interval, source }
    }
}

impl From<SeriesSelectorWire> for SeriesSelector {
    fn from(wire: SeriesSelectorWire) -> Self {
        let SeriesSelectorWire { kind, venue, symbol, group, interval, source } = wire;
        SeriesSelector { kind, venue, symbol, group, interval, source }
    }
}

/// A [`SeriesSelector`] field.
pub(crate) mod series_selector {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(
        selector: &SeriesSelector,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        SeriesSelectorWire::from(selector.clone()).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<SeriesSelector, D::Error> {
        SeriesSelectorWire::deserialize(d).map(SeriesSelector::from)
    }
}

/// [`RemovalPlanSeries`] as this wire writes it.
#[derive(Serialize, Deserialize)]
#[serde(rename = "RemovalPlanSeries")]
struct RemovalPlanSeriesWire {
    #[serde(with = "series_id")]
    id: SeriesId,
    coverage: SeriesCoverage,
    commits: Vec<String>,
    key_groups: Vec<RemovalPlanKeyGroup>,
}

/// [`RemovalPlan`] as this wire writes it.
#[derive(Serialize, Deserialize)]
#[serde(rename = "RemovalPlan")]
struct RemovalPlanWire {
    #[serde(with = "series_selector")]
    selector: SeriesSelector,
    #[serde(default)]
    produced_by: Option<String>,
    series: Vec<RemovalPlanSeriesWire>,
}

impl From<RemovalPlan> for RemovalPlanWire {
    fn from(plan: RemovalPlan) -> Self {
        let RemovalPlan { selector, produced_by, series } = plan;
        let series = series
            .into_iter()
            .map(|row| {
                let RemovalPlanSeries { id, coverage, commits, key_groups } = row;
                RemovalPlanSeriesWire { id, coverage, commits, key_groups }
            })
            .collect();
        RemovalPlanWire { selector, produced_by, series }
    }
}

impl From<RemovalPlanWire> for RemovalPlan {
    fn from(wire: RemovalPlanWire) -> Self {
        let RemovalPlanWire { selector, produced_by, series } = wire;
        let series = series
            .into_iter()
            .map(|row| {
                let RemovalPlanSeriesWire { id, coverage, commits, key_groups } = row;
                RemovalPlanSeries { id, coverage, commits, key_groups }
            })
            .collect();
        RemovalPlan { selector, produced_by, series }
    }
}

/// A [`RemovalPlan`] field.
pub(crate) mod removal_plan {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(plan: &RemovalPlan, s: S) -> Result<S::Ok, S::Error> {
        RemovalPlanWire::from(plan.clone()).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<RemovalPlan, D::Error> {
        RemovalPlanWire::deserialize(d).map(RemovalPlan::from)
    }
}

/// [`RemovalOutcome`] as this wire writes it.
#[derive(Serialize, Deserialize)]
#[serde(rename = "RemovalOutcome")]
struct RemovalOutcomeWire {
    #[serde(with = "series_ids")]
    deleted: Vec<SeriesId>,
    #[serde(with = "series_pairs")]
    failed: Vec<(SeriesId, String)>,
}

/// An `Option<RemovalOutcome>` field.
pub(crate) mod removal_outcome_option {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(
        outcome: &Option<RemovalOutcome>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let wire = outcome
            .clone()
            .map(|RemovalOutcome { deleted, failed }| RemovalOutcomeWire { deleted, failed });
        wire.serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<RemovalOutcome>, D::Error> {
        let wire = Option::<RemovalOutcomeWire>::deserialize(d)?;
        Ok(wire.map(|RemovalOutcomeWire { deleted, failed }| RemovalOutcome { deleted, failed }))
    }
}

/// [`SymbolSet`] as this wire writes it: its provider (a venue, or `Auto`) as [`origin`]'s text, its interval as
/// [`interval`]'s; the name is the person's and the symbols the venue's.
#[derive(Serialize, Deserialize)]
#[serde(rename = "SymbolSet")]
struct SymbolSetWire {
    name: String,
    symbols: Vec<String>,
    #[serde(with = "origin::text")]
    provider: String,
    #[serde(with = "interval::text")]
    interval: String,
    benchmark: String,
    #[serde(default)]
    user: bool,
}

impl From<SymbolSet> for SymbolSetWire {
    fn from(set: SymbolSet) -> Self {
        let SymbolSet { name, symbols, provider, interval, benchmark, user } = set;
        SymbolSetWire { name, symbols, provider, interval, benchmark, user }
    }
}

impl From<SymbolSetWire> for SymbolSet {
    fn from(wire: SymbolSetWire) -> Self {
        let SymbolSetWire { name, symbols, provider, interval, benchmark, user } = wire;
        SymbolSet { name, symbols, provider, interval, benchmark, user }
    }
}

/// A [`SymbolSet`] field.
pub(crate) mod symbol_set {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(set: &SymbolSet, s: S) -> Result<S::Ok, S::Error> {
        SymbolSetWire::from(set.clone()).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<SymbolSet, D::Error> {
        SymbolSetWire::deserialize(d).map(SymbolSet::from)
    }
}

/// A `Vec<SymbolSet>` field.
pub(crate) mod symbol_sets {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(sets: &[SymbolSet], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(sets.iter().map(|set| SymbolSetWire::from(set.clone())))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SymbolSet>, D::Error> {
        Ok(Vec::<SymbolSetWire>::deserialize(d)?.into_iter().map(SymbolSet::from).collect())
    }
}

/// The kept-rows stamps a reader sends back (`Request::KeptRowsOfVenues`' `known`, venue -> stamp): each venue as
/// [`origin`]'s text, each stamp (the datahub's hex SHA-256 of the bytes it would answer) as its four big-endian
/// `u64`s in a binary body. A stamp that is no 64-digit lowercase hex crosses as the text it is.
pub(crate) mod kept_stamps {
    use super::*;

    /// A stamp's four words, when it is 64 lowercase hex digits.
    fn words(stamp: &str) -> Option<[u64; 4]> {
        let lower = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if stamp.len() != 64 || !stamp.bytes().all(lower) {
            return None;
        }
        let mut out = [0; 4];
        for (word, chunk) in out.iter_mut().zip(stamp.as_bytes().chunks(16)) {
            *word = u64::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
        }
        Some(out)
    }

    struct Stamp<'a>(&'a str);

    impl Serialize for Stamp<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            match words(self.0) {
                Some(words) if !s.is_human_readable() => words.serialize(s),
                _ => s.serialize_str(self.0),
            }
        }
    }

    /// A stamp as either form wrote it: its words, or its text.
    struct StampIn(String);

    impl<'de> Deserialize<'de> for StampIn {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct Form;
            impl<'de> serde::de::Visitor<'de> for Form {
                type Value = String;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a kept-rows stamp: four words or its text")
                }
                fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<String, E> {
                    Ok(text.to_owned())
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> Result<String, A::Error> {
                    let mut text = String::with_capacity(64);
                    for at in 0..4 {
                        let word: u64 = seq
                            .next_element()?
                            .ok_or_else(|| serde::de::Error::invalid_length(at, &self))?;
                        text.push_str(&format!("{word:016x}"));
                    }
                    Ok(text)
                }
            }
            if d.is_human_readable() {
                return String::deserialize(d).map(StampIn);
            }
            d.deserialize_any(Form).map(StampIn)
        }
    }

    pub(crate) fn serialize<S: Serializer>(
        known: &BTreeMap<String, String>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_map(known.iter().map(|(venue, stamp)| (origin_keys::Key(venue), Stamp(stamp))))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, String>, D::Error> {
        let known: BTreeMap<String, StampIn> = origin_keys::deserialize(d)?;
        Ok(known.into_iter().map(|(venue, stamp)| (venue, stamp.0)).collect())
    }
}

#[path = "wire_words_tests.rs"]
#[cfg(test)]
mod wire_words_tests;
