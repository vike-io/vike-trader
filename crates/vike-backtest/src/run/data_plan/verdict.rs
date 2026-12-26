//! The judgements over one resolved slice: the plan itself, the coverage gate, the universe rule.

use vike_analytics::record::DataWarning;
use vike_backtesthub_client::data_plan::{
    CoverageFinding, CoverageUniverseVerdict, CoverageVerdict, DataPlan, DataPlanSeries,
    DataPlanSeriesRole, ExplainedDataPlan, PLAN_SCHEMA, human_ms, render_window,
};
use vike_data::{
    HistoryStore, SeriesCoverage, SeriesId, SeriesMissingSpan, SeriesShortfall, window_shortfall,
};
use vike_model::run_request::gap::{OnGap, UniverseMode};
use vike_model::{SeriesOrigin, StoreKindId};

use super::{CoverageGate, DataPlanConversion, DataPlanInput};
use crate::HarnessError;
use crate::run::data_notes::NoteBacktestData;
use crate::run::profile::ProfileBacktest;
use crate::run::profile::resolve_conversions;
use vike_model::run_request::replay::ReplayKind;

/// Which stored series a profile's slice resolves to.
///
/// ⚠ **MOVED down from `crates/vike-backtesthub/src/backtest_cli.rs`, where it was
/// `fingerprint_series_ids`.** It answers ONE question — which series will this run open — and a
/// second consumer arrived that could not reach it there: `crate::run::data_plan` runs the same
/// resolution for the `data.require_coverage` gate and the `data.explain` plan, and both must work
/// on the REMOTE route, where the store is a trait-only `Arc<dyn HistoryStore>` (this crate)
/// while `vike_backtesthub::backtest_cli` links the concrete store and cannot be reached from here. A copy would have been a second
/// answer to "what does this run read", which is the fact a run's whole ADDRESS rests on. The name
/// widened with the consumers: it is the run's PLANNED slice, and the fingerprint is one of three
/// things now derived from it.
///
/// # Bar mode
///
/// One `kind=bar` series per symbol, sub-partitioned by the bar step — a real path segment in this
/// store, not a column. ⚠ **Never a grouped one**: `crates/vike-data/src/store/store_kind.rs` sets
/// `grouped: false` for `bar` and says why at the row ("no `symbol_col` column exists here, so a
/// bar series can never be grouped"), and `HistoryStoreDataFusion::load_bars` reads the per-symbol
/// directory alone.
///
/// # Tick mode
///
/// One series per LANE the entry's `crate::run::tick_replay::SeriesKind` admits — its `store_kinds`,
/// which the replay loader's OWN `wants_*` predicates are defined over, because `SeriesKind::Tick`
/// (the default, and what the `venue` x `symbols` expansion produces) means quotes AND trades AND
/// book events: a fingerprint naming only one would claim the run depended on less data than it did.
///
/// ⚠ **...PLUS every GROUPED series of the same `(kind, venue)`, and that half is not optional.**
/// All three tick kinds are `grouped: true`, and `HistoryStoreDataFusion`'s `scan_quotes`/`scan_trades`/
/// `scan_book_updates` each read the per-symbol directory AND union every `group=` directory under
/// `kind=…/venue=…`, filtering by the row-level symbol column. So on a grouped store — which is
/// what a recorded Polymarket tape is — the per-symbol path does not exist and ALL the rows the run
/// replays live in the group. Naming only the per-symbol id there made the data half of the address
/// a CONSTANT: a backfill could add a month, the run could replay half again as many rows and
/// produce a materially different curve, and `vike_backtesthub::run_fingerprint::input_fingerprint` would be unchanged — so a later
/// `diff`/`gate` would attribute a DATA change to an engine edit. Silent in both directions.
///
/// ⚠ **The accepted residual, stated rather than discovered.** A grouped series' coverage is the
/// coverage of the WHOLE GROUP, so rows belonging to a symbol this run never read still move the
/// address. That is a FALSE NEGATIVE — two runs with genuinely identical inputs can address
/// differently, and a comparison then reports "no comparable baseline", which is conservative and
/// visible. The alternative is the FALSE POSITIVE above, where two runs over different data address
/// the same and a comparison silently blames the wrong thing. Narrowing this needs per-symbol
/// statistics inside a grouped part, which the store does not expose.
///
/// ⚠ **The same residual reads DIFFERENTLY for a coverage gate, and that is worth knowing before
/// reusing this list there.** A grouped series' coverage spans the whole group, so a window the
/// group covers reads as covered for a symbol whose own rows may be absent from it — a FALSE
/// NEGATIVE for the gate, i.e. it can pass a run it should have stopped. That is the conservative
/// direction for an ADDRESS and the permissive one for a GATE, and no narrowing exists on either
/// side until the store exposes per-symbol statistics inside a grouped part.
///
/// `held` is the store's own listing (`vike_data::HistoryStore::list_series`, or the plan's
/// `vike_data::HistoryStore::inventory_of` ids, the plan's own kinds and venues: [`planned_scope`]). It is a PARAMETER
/// rather than a second call so the walk that answers "what does this store hold" happens exactly once.
///
/// A venue or interval word no series is kept under (`SeriesId::of_words`) names no id: `validate`'s data
/// door refuses such a profile before it runs.
pub fn planned_series_ids(profile: &ProfileBacktest, held: &[SeriesId]) -> Vec<SeriesId> {
    let mut out = Vec::new();
    for s in profile.data.resolved_series() {
        match profile.data.kind {
            // A trade-count run folds the venue's stored trades (decision 0315): that is the series it reads.
            ReplayKind::Bar
                if vike_marketdata::interval::count_of(&profile.data.interval).is_some() =>
            {
                out.extend(SeriesId::of_words(StoreKindId::Trade, &s.venue, &s.symbol, None));
            }
            ReplayKind::Bar => {
                let interval = Some(profile.data.interval.as_str());
                let Some(id) = SeriesId::of_words(StoreKindId::Bar, &s.venue, &s.symbol, interval)
                else {
                    continue;
                };
                // A lane's or a file's bars are not the venue's series (decision 0268), so the run
                // addresses the series it reads. Absent for every profile naming neither key.
                let id = match profile.data.bar_series_source() {
                    Some(source) => id.with_source(source),
                    None => id,
                };
                out.push(profile.data.stored_id(id));
            }
            ReplayKind::Tick => {
                for &kind in s.kind.store_kinds() {
                    out.extend(SeriesId::of_words(kind, &s.venue, &s.symbol, None));
                    out.extend(
                        held.iter()
                            .filter(|h| {
                                h.group.is_some() && h.kind == kind && h.venue.word() == s.venue
                            })
                            .cloned(),
                    );
                }
            }
        }
    }
    // What the strategy only HEARS is read too, so the run addresses it (none heard: nothing added): a
    // reference's touch lanes (its prints are not read), a mark's lanes.
    let references = profile.data.reference.iter().filter(|r| !r.trade).flat_map(|r| {
        let touch = r.kind.store_kinds().iter().filter(|&&k| k != StoreKindId::Trade);
        touch.map(move |&k| (k, &r.venue, &r.symbol))
    });
    let marks = profile.data.mark.iter().flat_map(|m| {
        let lanes = m.kind.store_kinds().iter();
        lanes.map(move |&k| (k, &m.venue, &m.symbol))
    });
    for (kind, venue, symbol) in references.chain(marks) {
        out.extend(SeriesId::of_words(kind, venue, symbol, None));
        out.extend(
            held.iter()
                .filter(|h| h.group.is_some() && h.kind == kind && h.venue.word() == venue.as_str())
                .cloned(),
        );
    }
    // Two symbols of one venue pull the SAME grouped directories, and the reader reads each group
    // once. Sorted so the collector's output order is a function of the inputs rather than of the
    // profile's symbol order — `vike_backtesthub::run_fingerprint::DataFingerprint::canonical` sorts its lines too, so this is for
    // the RECORD's readability rather than for the address.
    out.sort();
    out.dedup();
    out
}

/// The series a run opens that [`planned_series_ids`] does not name — the intrabar detail tape and the
/// market funding-rate history. The instrument grid is no series: a snapping run reads its kept rows
/// (`crate::run::KeptRows::grids`, decision 0337).
///
/// ⚠ **Kept OUT of `planned_series_ids` on purpose.** That function feeds the run ADDRESS, and
/// widening it would move every stored address and orphan every baseline — the one property
/// `vike_backtesthub::run_fingerprint`'s module doc exists to guarantee. So the hole in the address stays open
/// and declared ([`DataPlanSeriesRole`]'s doc names it), while the PLAN is complete: a plan that omitted the
/// detail tape would report a clean slice for a run that is about to refuse because the finer series
/// is absent (`crate::run::dispatch`'s `load_profile_detail_bars` does exactly that).
///
/// A search's `--resume` witness reads this too, and may: it names a series only for a key the
/// profile set, so a witness over a profile that set none stays what it was
/// (`crates/vike-backtesthub/src/backtest_cli/persist.rs`'s `search_witness`).
pub fn auxiliary_series(profile: &ProfileBacktest) -> Vec<(SeriesId, DataPlanSeriesRole)> {
    let mut out = Vec::new();
    for s in profile.data.resolved_series() {
        // Bar mode only: `detail_interval` is refused in tick mode by `ProfileData::detail_interval_ms`,
        // so naming it here for a tick profile would describe a read that cannot happen.
        if profile.data.kind == ReplayKind::Bar
            && let Some(detail) = profile.data.detail_interval.as_deref()
            && let Some(id) =
                SeriesId::of_words(StoreKindId::Bar, &s.venue, &s.symbol, Some(detail))
        {
            // Read from the coarse bars' lane (`crate::run::dispatch`'s `load_profile_detail_bars`).
            let id = match profile.data.bar_series_source() {
                Some(source) => id.with_source(source),
                None => id,
            };
            out.push((profile.data.stored_id(id), DataPlanSeriesRole::Detail));
        }
        // Both lanes read the funding series (the tick lane charges the same schedule), only when the
        // profile says `attach_funding = true` (`ProfileBacktestRun::attaches_funding`) — so an armed
        // `data.require_coverage` refuses a run with no funding history only when it asked for it.
        // A venue word no series is kept under names none (`planned_series_ids`' doc).
        let Some(origin) = SeriesOrigin::of_kind(StoreKindId::Bar, &s.venue) else { continue };
        if profile.run.attaches_funding() {
            // The perp's `kind=perp_metrics` series, the rate's home since decision 0328 (never the
            // account's `kind=exec_funding`). ⚠ Its coverage counts every row, an open-interest-only hour
            // included; the run's own hole lines (`funding::funding_gaps`) judge the rows carrying a rate.
            out.push((
                SeriesId::per_symbol(StoreKindId::PerpMetrics, origin, &s.symbol, None),
                DataPlanSeriesRole::Funding,
            ));
        }
    }
    out
}

/// Resolve this profile's slice and join the store's answers onto it — the shared core of
/// `data.explain`, `data.require_coverage` and `data.universe`.
///
/// # TOTAL: a store that cannot answer produces a plan, never an error
///
/// The only `Err` this returns is `ProfileBacktest::range`'s, because a profile whose window does
/// not parse has no plan to make. Every store failure becomes a NOTE and an absent coverage — see
/// the module doc's posture split, and [`enforce`] for the caller that must refuse on the same
/// input.
///
/// `store_label` and `store_rung` are PARAMETERS rather than something resolved here: this module
/// cannot see how the caller found its store, and a rung it guessed at would be the most
/// confidently wrong field in the document. The backtesthub passes `None` for the rung because
/// it did not resolve one.
///
/// # Cost
///
/// One `inventory_of()` over the plan's own kinds and venues (`planned_scope`) — a manifest fold per series of
/// those, no Parquet scan — plus one `series_gaps()` per PLANNED series that the store holds. The same cost class `vike_backtesthub::backtest_cli`'s
/// `collect_data_fingerprint` already pays on every single run, which is why an armed gate is
/// affordable on a run that was going to pay it anyway; [`enforce`] still refuses to pay any of it
/// for a profile that armed nothing.
///
/// # The inputs
///
/// `inputs` are the series the strategy reads by name (decision 0271): what
/// [`super::declared_inputs`] answers for a door that plans without running, nothing for one whose
/// strategy reads none. Each is a [`DataPlanSeriesRole::Input`] row after the others, its coverage asked of
/// the store as theirs is, and judged up to its last bar's CLOSE (`last_timestamp` plus one interval), since
/// that bar is what a decision reads until the next one closes.
///
/// # The conversion pairs
///
/// Each pair `account.conversion` names (decision 0243) is a [`DataPlanSeriesRole::Conversion`] row after
/// the inputs, judged as an input row is, from one of its bars before the window: that bar's close is
/// the rate of the window's first instant.
pub fn plan_data(
    profile: &ProfileBacktest,
    inputs: &[DataPlanInput],
    store: &(dyn HistoryStore + Send + Sync),
    store_label: &str,
    store_rung: Option<(&str, &str)>,
) -> Result<DataPlan, HarnessError> {
    plan(profile, inputs, &resolve_conversions(profile)?, store, store_label, store_rung)
}

/// [`plan_data`] over the conversion pairs it is handed: the armed gate ([`enforce`]) hands none, as it
/// hands no input, because the run reads and judges both on their bars.
fn plan(
    profile: &ProfileBacktest,
    inputs: &[DataPlanInput],
    conversions: &[DataPlanConversion],
    store: &(dyn HistoryStore + Send + Sync),
    store_label: &str,
    store_rung: Option<(&str, &str)>,
) -> Result<DataPlan, HarnessError> {
    let range = profile.range()?;
    let mut notes: Vec<DataWarning> = Vec::new();

    let (kinds, venues) = planned_scope(profile, inputs, conversions);
    let (inventory, enumerable) = match store.inventory_of(&kinds, &venues) {
        Ok(listed_inventory) => (listed_inventory, true),
        Err(e) => {
            notes.push(DataWarning::of(&NoteBacktestData::InventoryUnlisted {
                error: e.to_string(),
            }));
            (Vec::new(), false)
        }
    };
    let held: Vec<SeriesId> = inventory.iter().map(|(id, _)| id.clone()).collect();

    // ONE resolution, shared with the run ADDRESS. The auxiliary series are appended rather than
    // folded into it — see `auxiliary_series`.
    let mut planned: Vec<(SeriesId, DataPlanSeriesRole)> = planned_series_ids(profile, &held)
        .into_iter()
        .map(|id| (id, DataPlanSeriesRole::Price))
        .collect();
    planned.extend(auxiliary_series(profile));
    planned.sort();
    planned.dedup_by(|a, b| a.0 == b.0);

    let mut gaps_unknown = false;
    let mut series = Vec::with_capacity(planned.len() + inputs.len() + conversions.len());
    for (id, role) in planned {
        let (coverage, gaps) = held_facts(store, &inventory, &id, &mut notes, &mut gaps_unknown);
        let recorded =
            coverage.as_ref().filter(|c| c.rows > 0).map(|c| (c.first_timestamp, c.last_timestamp));
        let missing = window_shortfall(range.start, range.end, recorded, &gaps);
        series.push(DataPlanSeries { id, role, coverage, missing, input: None, conversion: None });
    }
    // A series read on its bars (an input, a conversion pair) covers up to its last bar's CLOSE.
    let mut by_bars = |id: &SeriesId, interval_ms: i64, start: Option<i64>| {
        let (coverage, gaps) = held_facts(store, &inventory, id, &mut notes, &mut gaps_unknown);
        let last_close = |c: &SeriesCoverage| c.last_timestamp.saturating_add(interval_ms - 1);
        let recorded =
            coverage.as_ref().filter(|c| c.rows > 0).map(|c| (c.first_timestamp, last_close(c)));
        let missing = window_shortfall(start, range.end, recorded, &gaps);
        (coverage, missing)
    };
    for input in inputs {
        let (coverage, missing) = by_bars(&input.id, input.interval_ms, range.start);
        series.push(DataPlanSeries {
            id: input.id.clone(),
            role: DataPlanSeriesRole::Input,
            coverage,
            missing,
            input: Some(input.name.clone()),
            conversion: None,
        });
    }
    for c in conversions {
        let (coverage, missing) = by_bars(&c.id, c.interval_ms, c.judged_from(range.start));
        series.push(DataPlanSeries {
            id: c.id.clone(),
            role: DataPlanSeriesRole::Conversion,
            coverage,
            missing,
            input: None,
            conversion: Some(c.quote_currency.clone()),
        });
    }

    if profile.walkforward.is_some() {
        notes.push(DataWarning::of(&NoteBacktestData::PlanWalkforward));
    }
    if profile.is_paramscan() {
        notes.push(DataWarning::of(&NoteBacktestData::PlanParamscan));
    }

    Ok(DataPlan {
        schema: PLAN_SCHEMA,
        store: store_label.to_string(),
        store_rung: store_rung.map(|(r, _)| r.to_string()),
        store_rung_why: store_rung.map(|(_, w)| w.to_string()),
        from_ms: range.start,
        to_ms: range.end,
        kind: profile.data.kind.word().to_string(),
        interval: profile.data.interval.clone(),
        enumerable,
        gaps_unknown,
        series,
        notes,
    })
}

/// **The kinds and venues [`plan`] asks the store's inventory of** (`HistoryStore::inventory_of`, the owner's «yes
/// do» of 2026-12-18): those of every series the plan looks up — its price series, the auxiliary ones, the inputs and
/// the conversion pairs — so the store walks and folds those `kind=…/venue=…` subtrees alone, never the whole store
/// (the CI box's inventory was 19.7k series, 18.4k of them polymarket's `kind=properties`).
///
/// ⚠ **The plan is the one a whole inventory gives, by construction**: every id the plan looks up is among these (the
/// same resolution, [`planned_series_ids`] and [`auxiliary_series`], over no held series), and a tick lane's GROUPED
/// series (the held ones [`planned_series_ids`] adds) share their kind and venue with the per-symbol id of the same
/// lane, which a venue word no series is kept under names neither of. Each kind is asked of every venue, a superset
/// that answers nothing the plan reads. A `data.universe` run judges its DECLARED symbols, so it reads no other.
/// `crates/vike-backtest/src/run/data_plan/verdict_tests.rs`'s `the_plan_over_its_scope_is_the_plan_over_the_whole_inventory`
/// holds every profile shape.
fn planned_scope(
    profile: &ProfileBacktest,
    inputs: &[DataPlanInput],
    conversions: &[DataPlanConversion],
) -> (Vec<StoreKindId>, Vec<SeriesOrigin>) {
    let ids = planned_series_ids(profile, &[])
        .into_iter()
        .chain(auxiliary_series(profile).into_iter().map(|(id, _)| id))
        .chain(inputs.iter().map(|input| input.id.clone()))
        .chain(conversions.iter().map(|pair| pair.id.clone()));
    let (mut kinds, mut venues) = (Vec::new(), Vec::new());
    for id in ids {
        if !kinds.contains(&id.kind) {
            kinds.push(id.kind);
        }
        if !venues.contains(&id.venue) {
            venues.push(id.venue);
        }
    }
    (kinds, venues)
}

/// What the store holds of one planned series and the holes it reports inside it, for
/// [`plan_data`]: a failed read is a NOTE (the plan is total) and an unreported hole sets
/// `gaps_unknown`, which [`enforce`] refuses on.
fn held_facts(
    store: &(dyn HistoryStore + Send + Sync),
    inventory: &[(SeriesId, SeriesCoverage)],
    id: &SeriesId,
    notes: &mut Vec<DataWarning>,
    gaps_unknown: &mut bool,
) -> (Option<SeriesCoverage>, Vec<(i64, i64)>) {
    let coverage = match inventory.iter().find(|(h, _)| h == id) {
        Some((_, c)) => Some(c.clone()),
        // `inventory` answers for the sourceless, market-less leaves alone (decision 0255), so a lane's
        // coverage (`data.source`) or a market's (`data.market`) is asked of its series; an empty one is the
        // absent series.
        None if id.source.is_some() || id.market.is_some() => match store.series_facts(id) {
            Ok((c, _)) => (c.rows > 0).then_some(c),
            Err(e) => {
                let note = NoteBacktestData::LaneUnreported {
                    lane: id.source.as_deref().unwrap_or_default().to_string(),
                    venue: id.venue.to_string(),
                    series: id.label().to_string(),
                    error: e.to_string(),
                };
                notes.push(DataWarning::of(&note));
                None
            }
        },
        None => None,
    };
    // Only for a series that is actually there: `series_gaps` on an absent one is a manifest
    // read that answers "no holes" about a span that does not exist, and the ABSENCE is already
    // the finding.
    let gaps = if coverage.is_some() {
        match store.series_gaps(id) {
            Ok(g) => g,
            Err(e) => {
                *gaps_unknown = true;
                let note = NoteBacktestData::GapsUnreported {
                    kind: id.kind.to_string(),
                    venue: id.venue.to_string(),
                    series: id.label().to_string(),
                    error: e.to_string(),
                };
                notes.push(DataWarning::of(&note));
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    (coverage, gaps)
}

/// A coverage verdict's findings as operator-facing lines, each ending in the command that would fill the hole (its
/// notes are this crate's catalog, `crate::run::data_notes::NoteBacktestData`, so they are built here).
///
/// ⚠ The fetch command is per SERIES and names the window that is missing, not the run's whole
/// window: re-fetching a year to fill four days is how an operator learns to ignore the
/// suggestion. `vike-trader data history fetch` takes `VENUE:SYMBOL:INTERVAL`, so the line is only
/// offered for a shape that spelling can express — a GROUPED series or a tick lane has no such
/// argument,
/// and a command that would not run is worse than none.
pub fn coverage_verdict_lines(verdict: &CoverageVerdict) -> Vec<DataWarning> {
    let mut out = Vec::new();
    if verdict.unprovable {
        out.push(DataWarning::of(&NoteBacktestData::CoverageUnprovable));
    }
    for f in &verdict.findings {
        let (kind, venue) = (f.id.kind.to_string(), f.id.venue.to_string());
        let series = f.id.label().to_string();
        let interval = f.id.interval.map(|i| i.to_string());
        let finding = match (f.absent, interval) {
            (true, None) => NoteBacktestData::CoverageAbsent { kind, venue, series },
            (true, Some(interval)) => {
                NoteBacktestData::CoverageAbsentAt { kind, venue, series, interval }
            }
            (false, None) => NoteBacktestData::CoverageShort { kind, venue, series },
            (false, Some(interval)) => {
                NoteBacktestData::CoverageShortAt { kind, venue, series, interval }
            }
        };
        out.push(DataWarning::of(&finding));
        for m in &f.spans {
            let span = NoteBacktestData::CoverageSpan {
                shortfall: m.kind.as_str().to_string(),
                window: render_window(Some(m.start_ms), Some(m.end_ms)),
                length: human_ms(m.len_ms()),
            };
            out.push(DataWarning::of(&span));
        }
        if let Some(command) = fetch_hint(&f.id, f.spans.first()) {
            out.push(DataWarning::of(&NoteBacktestData::CoverageFill { command }));
        }
    }
    out
}

/// The `vike-trader data history fetch` line that would fill one missing span, or `None` for a series
/// that spelling cannot name.
///
/// ⚠ **It printed `vike-trader data fetch …` until 2026-09-26** — the flat, pre-group spelling, which
/// `vike-trader` has REFUSED (exit 2, naming `data history fetch`) since the data verbs moved into groups
/// (#2072). So a plan that found a hole handed the operator a command that did not run, which is
/// the one thing this function's doc below says is worse than offering none. The spelling lives in
/// another crate this one cannot link, so nothing here can drive its parser; the test pins the
/// prefix, and the next move of that grammar has to find this line by grep.
///
/// `kind=bar` per-symbol series only, and that is not a shortcut: `data history fetch`'s spec is
/// `VENUE:SYMBOL:INTERVAL` and it always writes `kind=bar` per symbol. A suggested command for a
/// grouped or tick series would name a series the fetch cannot write, which is worse than offering
/// nothing.
///
/// ⚠ That sentence used to cite "its own module doc" — `crate::fetch`'s, which is DELETED along
/// with this crate's venue call. The claim survives its source because the SPEC is what carries it:
/// `VENUE:SYMBOL:INTERVAL` has no field for a kind, a group or a tick, so there is no other shape
/// to express. `crates/vike-trader/src/cmd/data/hist/parse.rs`'s `parse` is where that grammar lives now.
///
/// ⚠ **The hint is no longer runnable on a box with no server.** `vike-trader data history fetch` asks
/// a DATAHUB now rather than calling a venue, so the line this emits needs one reachable (default
/// `127.0.0.1:7878`, or `--addr`). It is still the right command to offer — it is the only fetch
/// there is — but a reader who runs it against nothing gets a connect error, not a fill.
///
/// ⚠ **One other kind is named: a perp's `kind=perp_metrics` series**, the funding row's read since decision
/// 0328, which the same verb fills under the reserved `funding` label (`VENUE:SYMBOL:funding`, the
/// datahub's funding lane): the request keeps the word, the rows land in `perp_metrics`.
pub(super) fn fetch_hint(id: &SeriesId, span: Option<&SeriesMissingSpan>) -> Option<String> {
    let span = span?;
    if id.group.is_some() || id.symbol.is_empty() {
        return None;
    }
    let interval = match id.kind {
        StoreKindId::Bar => id.interval?,
        StoreKindId::PerpMetrics => vike_marketdata::interval::BarInterval::Funding,
        _ => return None,
    };
    if span.start_ms == i64::MIN || span.end_ms == i64::MAX {
        // An unbounded window has no `--from`/`--to` to offer, and `data fetch` requires one form
        // or the other.
        return None;
    }
    Some(format!(
        "vike-trader data history fetch {}:{}:{} --from {} --to {}",
        id.venue,
        id.symbol,
        interval,
        vike_model::time::epoch_ms_to_utc_date(span.start_ms),
        vike_model::time::epoch_ms_to_utc_date(span.end_ms)
    ))
}

/// Judge a plan against an armed gate — PURE, so both dispositions are testable without a store.
///
/// # ⚠ `SeriesShortfall::Everything` ignores `max_gap` under every value
///
/// A series the store does not hold is not a gap of some length; it is a lane that was never
/// recorded. A `max_gap` generous enough to swallow the window would otherwise disarm the gate for
/// the one case it most exists to catch — the window with a complete trade tape and no book at all,
/// which is the failure `crates/vike-data/src/store/coverage.rs`'s module doc measured.
pub fn coverage_verdict(plan: &DataPlan, gate: &CoverageGate) -> CoverageVerdict {
    if !gate.armed {
        return CoverageVerdict { findings: Vec::new(), unprovable: false };
    }
    let tolerance = gate.max_gap_ms.unwrap_or(0);
    let mut findings = Vec::new();
    for s in &plan.series {
        let spans: Vec<SeriesMissingSpan> = s
            .missing
            .iter()
            .copied()
            .filter(|m| m.kind == SeriesShortfall::Everything || m.len_ms() > tolerance)
            .collect();
        if !spans.is_empty() {
            let absent = !s.held();
            findings.push(CoverageFinding { id: s.id.clone(), spans, absent });
        }
    }
    CoverageVerdict { findings, unprovable: !plan.enumerable || plan.gaps_unknown }
}

/// A universe verdict as operator-facing lines (its notes are this crate's catalog, as
/// [`coverage_verdict_lines`]'s are).
pub fn universe_verdict_lines(verdict: &CoverageUniverseVerdict) -> Vec<DataWarning> {
    let mut out = Vec::new();
    for (symbol, why) in &verdict.absent {
        let note = NoteBacktestData::UniverseAbsent { symbol: symbol.clone(), why: why.clone() };
        out.push(DataWarning::of(&note));
    }
    if !out.is_empty() {
        let absent = verdict.absent.len();
        let declared = absent + verdict.present.len();
        out.push(DataWarning::of(&NoteBacktestData::UniverseSurvivors { absent, declared }));
    }
    out
}

/// Judge the declared universe against the plan — PURE, testable without a store.
///
/// # Why it reads the EXISTENCE shortfalls only
///
/// A leading shortfall is a member that was not there when the window opened; a trailing one is a
/// member that stopped. An INTERIOR hole is a recorder outage in the middle of an instrument's life
/// and says nothing about membership — including it would make every store with one bad afternoon
/// report a survivorship problem, which is how a warning stops being read.
/// [`CoverageGate`] is the rule that judges interior holes, and the two are deliberately separate.
///
/// PRICE series only ([`DataPlanSeriesRole::Price`]). An absent properties grid or funding history is a
/// data gap, not a statement about whether the instrument existed.
pub fn universe_verdict(plan: &DataPlan, mode: UniverseMode) -> CoverageUniverseVerdict {
    let mut present = Vec::new();
    let mut absent = Vec::new();
    if !mode.consults_the_store() {
        return CoverageUniverseVerdict { present, absent };
    }
    // Grouped series carry an EMPTY symbol and name a group, so they cannot answer a question about
    // one member; they are skipped rather than blamed. That is the grouped residual again, and it
    // means a purely grouped tick slice has no universe verdict to give — which the caller sees as
    // an empty `present` rather than as a clean bill of health.
    for s in
        plan.series.iter().filter(|s| s.role == DataPlanSeriesRole::Price && s.id.group.is_none())
    {
        let shortfalls = s.existence_shortfalls();
        if shortfalls.is_empty() {
            present.push(s.id.symbol.clone());
            continue;
        }
        let why = shortfalls
            .iter()
            .map(|m| {
                let (kind, window) =
                    (s.id.kind.to_string(), render_window(Some(m.start_ms), Some(m.end_ms)));
                let note = match m.kind {
                    SeriesShortfall::Everything => {
                        NoteBacktestData::UniverseNoSeries { kind, window }
                    }
                    SeriesShortfall::Leading => NoteBacktestData::UniverseLate {
                        kind,
                        window,
                        length: human_ms(m.len_ms()),
                    },
                    SeriesShortfall::Trailing => NoteBacktestData::UniverseEarly {
                        kind,
                        window,
                        length: human_ms(m.len_ms()),
                    },
                    SeriesShortfall::Interior => {
                        unreachable!("existence_shortfalls filters interior out")
                    }
                };
                note.to_string()
            })
            .collect::<Vec<_>>()
            .join("; ");
        absent.push((s.id.symbol.clone(), why));
    }
    present.sort();
    present.dedup();
    absent.sort();
    absent.dedup();
    CoverageUniverseVerdict { present, absent }
}

/// What `exchange.snap_to_properties` has to say about the run's grid, as lines for its report, ONCE per symbol
/// per run (the caller logs each line and the report carries it; a fill says nothing).
///
/// The grid is each series' KEPT row's, the list's NOW for the whole run (`crate::run::KeptRows::grids`, decision
/// 0337): a symbol whose row states one is told its grid is the current list's, not the one the venue had over the
/// window; one with no grid ("no record" is a legal answer to a fill's lookup, `vike_simulator`'s
/// `OrderBrokerSimulator::grid_for`: the fill then skips its rounding and its minimums), a row that states none or no
/// row and no list to hold one, is told that. A VENUE's symbol its kept list holds no row of refuses the run, in the
/// catalog's words. No store is read.
fn kept_grid_lines(profile: &ProfileBacktest) -> Result<Vec<DataWarning>, HarnessError> {
    if !profile.exchange.snap_to_properties {
        return Ok(Vec::new());
    }
    let grids = profile.kept.grids(&profile.data.resolved_series()).map_err(HarnessError::Data)?;
    Ok(grids
        .into_iter()
        .map(|(symbol, grid)| {
            DataWarning::of(&match grid {
                Some(_) => NoteBacktestData::GridCurrentList { symbol },
                None => NoteBacktestData::GridAbsent { symbol },
            })
        })
        .collect())
}

/// **The pre-flight a run calls**: resolve the gate and the universe rule from the profile, and
/// either refuse the run or hand back the lines it should warn with, plus what
/// [`kept_grid_lines`] says under `exchange.snap_to_properties`.
///
/// # ⚠ A profile that armed nothing reads NOTHING from the store
///
/// The early return below is what makes every profile written before these keys existed
/// byte-identical AND free: no `inventory_of()`, no `series_gaps()`, no allocation. That is not an
/// optimisation — a pre-flight that cost a manifest fold per series on every run would have to be
/// justified against the latency of a sweep's ten-thousandth trial, and it cannot be.
/// `exchange.snap_to_properties` reads no store here either: its lines are judged on the kept rows the door read.
///
/// # ⚠ ...and an ARMED profile pays it PER TRIAL, which is the cost to own
///
/// Every caller of `super::run::run_backtest` reaches this — a single run and every `[paramscan]`
/// trial, while a walk-forward calls it once, in `crate::walkforward::runner`'s pre-flight — so an
/// armed gate over a grid pays one `inventory_of()` plus one
/// `series_gaps()` per series per TRIAL. That is a manifest fold, not a Parquet scan, and it is the
/// same read `vike_backtesthub::backtest_cli`'s `collect_data_fingerprint` already performs once per run; but
/// on a grouped store whose manifest is multi-megabyte, times a thousand trials, it is real. The
/// arming is opt-in and per profile, so a search can simply not arm it — and the honest place to
/// arm it for a search is `--explain-data` on the same profile FIRST, which answers the same
/// question once. Hoisting a per-search pre-flight above the trial loop is the obvious cure and is
/// deliberately NOT done here: it would put the check in the two search entry points rather than in
/// the one function every route funnels through, and a gate that some routes skip is the class of
/// hole this file exists to close.
///
/// # What each disposition returns
///
/// * [`OnGap::Refuse`] (the default) — `Err(HarnessError::Data(…))` naming every missing span and,
///   where the spelling can express it, the `vike-trader data history fetch` line that would fill the
///   first.
/// * [`OnGap::Warn`] — `Ok(lines)`; the caller logs them and runs unchanged.
/// * [`OnGap::Run`] — `Ok(vec![])`; the gate is inert.
///
/// Every `Ok` leads with the run's kept-row warnings (`ProfileBacktest::kept`: a series no kept instrument row
/// covers), empty for a run no door handed the lists.
///
/// [`UniverseMode::Strict`] refuses on its own terms, independently of the coverage gate — the two
/// judge different things (see [`universe_verdict`]) and a profile may arm either alone.
///
/// # ⚠ It refuses when coverage is UNPROVABLE, not only when it is bad
///
/// A store that cannot enumerate its inventory, or will not report the holes in a series it holds,
/// cannot prove the window is covered. An armed gate
/// that passed there would be the "green means nothing ran" failure with a gate's authority behind
/// it: the operator asked for a proof and got silence rendered as success. `OnGap::Warn` still only
/// warns — they asked for that too. The plan's notes go with the verdict there, because they are
/// what names the series and carries the store's own error.
pub fn enforce(
    profile: &ProfileBacktest,
    store: &(dyn HistoryStore + Send + Sync),
    store_label: &str,
) -> Result<Vec<DataWarning>, HarnessError> {
    let gate = profile.data.coverage_gate()?;
    let mode = profile.data.universe_mode()?;
    // What the run's kept instrument rows do not cover (`ProfileBacktest::kept`), whatever the gate: empty for a
    // run no door handed the lists.
    let mut warnings = profile.kept.warnings.clone();
    warnings.extend(kept_grid_lines(profile)?);
    if !gate.armed && !mode.consults_the_store() {
        return Ok(warnings);
    }
    // No input or conversion rows: the run reads and judges both on their bars (`super::load_inputs`,
    // `super::load_conversions`).
    let plan = plan(profile, &[], &[], store, store_label, None)?;
    let coverage = coverage_verdict(&plan, &gate);
    let universe = universe_verdict(&plan, mode);

    if !coverage.is_clean() {
        let mut lines = coverage_verdict_lines(&coverage);
        if coverage.unprovable {
            lines.extend(plan.notes.iter().cloned());
        }
        match gate.on_gap {
            OnGap::Refuse => {
                return Err(HarnessError::Data(format!(
                    "data.require_coverage is armed and the store does not cover this run's \
                     window. Nothing ran.\n{}\n{}",
                    joined(&lines),
                    "A window with a complete trade tape and no book runs to completion and \
                     REPORTS FILLS — which is why this refuses rather than warns. Fill the spans \
                     above, widen data.max_gap if the gap is genuinely acceptable, or set \
                     data.on_gap = \"warn\"."
                )));
            }
            OnGap::Warn => warnings.extend(lines),
            OnGap::Run => {}
        }
    }

    if !universe.is_clean() {
        match mode {
            UniverseMode::Strict if !plan.enumerable => {
                return Err(HarnessError::Data(format!(
                    "the store would not say what it holds, so data.universe = \"strict\" could not \
                     check this run's declared universe. Nothing ran.\n{}",
                    joined(&universe_lines(&plan, &universe))
                )));
            }
            UniverseMode::Strict => {
                return Err(HarnessError::Data(format!(
                    "data.universe = \"strict\" and this run's declared universe was not fully \
                     listed over the window. Nothing ran.\n{}\n{}",
                    joined(&universe_verdict_lines(&universe)),
                    "Move data.from to a date every member covers, drop the members that were not \
                     there, or set data.universe = \"covered\" to run anyway with the finding on \
                     the record. Nothing here narrows the slice for you — a universe a run edited \
                     silently would not be the one this profile names."
                )));
            }
            UniverseMode::Covered => {
                // An unprovable gate above may already have said these same notes.
                for line in universe_lines(&plan, &universe) {
                    if !warnings.contains(&line) {
                        warnings.push(line);
                    }
                }
            }
            UniverseMode::Declared => {}
        }
    }

    Ok(warnings)
}

/// What the universe rule reports. A store that would not list itself reads every member as absent
/// because nobody could ask, so the store's own error (the plan's notes) is the report: "holds no series
/// for it" and the survivorship line would be a failed read in the words of a true answer.
fn universe_lines(plan: &DataPlan, universe: &CoverageUniverseVerdict) -> Vec<DataWarning> {
    if plan.enumerable { universe_verdict_lines(universe) } else { plan.notes.clone() }
}

/// `lines`' words, one a line: a refusal's text.
fn joined(lines: &[DataWarning]) -> String {
    lines.iter().map(|line| line.words.as_str()).collect::<Vec<_>>().join("\n")
}

/// The `data.explain` answer: the plan, plus what an armed gate and universe rule would say about
/// it, as ONE typed answer (`vike_backtesthub_client::data_plan::ExplainedDataPlan`, whose document a client words).
///
/// Both explain doors call this — `vike_backtesthub::backtest_cli`'s local profile run and
/// `vike_backtesthub::backtesthub_server`'s three profile arms — so a plan seen over the wire and a plan printed
/// on the box cannot differ. The gate and universe sections are present only when the profile armed
/// them, because a report full of "nothing to say" trains a reader to skim.
pub fn explain_document(
    profile: &ProfileBacktest,
    plan: &DataPlan,
) -> Result<ExplainedDataPlan, HarnessError> {
    let gate = profile.data.coverage_gate()?;
    let mode = profile.data.universe_mode()?;
    let coverage = coverage_verdict(plan, &gate);
    let universe = universe_verdict(plan, mode);
    // What each rule would report: built here, where its notes' catalog is.
    let coverage_lines =
        (gate.armed && !coverage.is_clean()).then(|| coverage_verdict_lines(&coverage));
    let universe_lines = (mode.consults_the_store() && !universe.is_clean())
        .then(|| universe_lines(plan, &universe));
    Ok(ExplainedDataPlan {
        plan: plan.clone(),
        coverage: gate.armed.then_some(coverage),
        universe: mode.consults_the_store().then_some(universe),
        coverage_lines,
        universe_lines,
    })
}

/// The `data.explain` answer as operator-facing lines — the human half of [`explain_document`],
/// read out of the same answer so the two cannot disagree about what was found.
pub fn explain_lines(
    profile: &ProfileBacktest,
    plan: &DataPlan,
) -> Result<Vec<String>, HarnessError> {
    Ok(explain_document(profile, plan)?.lines())
}

#[cfg(test)]
#[path = "verdict_tests.rs"]
mod verdict_tests;
