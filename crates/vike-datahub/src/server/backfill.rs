//! The `Backfill` verb family: the Control-scope store WRITE that runs a collector inline
//! (`backfill_verb`), and the operator's door onto what is running (`cancel_backfill_verb`, plus the
//! refusal both registry verbs share, `no_backfill_registry`), and a trade-history export's import into
//! `kind=exec_fill` (`import_exec_fills_verb`). `handle_request` (the parent module) routes the four requests here; the request's stop probe is the parent's `StopProbe`, which this
//! verb hands to the collector and reads the peer address from.

use super::*;

use crate::backfill::VendorAsk;
use vike_catalog::HistoryChannelLane;
use vike_hub_protocol::refusal::HubRefusal;
use vike_utility::errors::{CarriedRefusal, Declared};

use super::range_reads::{interval_of, origin_of};
use vike_marketdata::interval::BarInterval;
use vike_model::StoreKindId;

/// A collector's failure, worded `text` around `failure`'s BARE text: the refusal FRAME under the bridge's id when
/// `failure` carries one (the datahub-client shows it once; an older client reads this `Error` text from
/// `Response::older_form`), else the `Response::Error` it always was.
pub(super) fn collector_failed(text: String, failure: &CarriedRefusal) -> Response {
    match failure.declared_id() {
        Some(id) => Response::Refused(HubRefusal::new(id, text)),
        None => Response::Error(text),
    }
}

/// The `Backfill` verb: validate the bounded range and the interval, dispatch venue → collector
/// through the mounted [`BackfillTable`], then read the range BACK through the served store handle
/// — the write-through proof — and answer [`Response::BackfillDone`]. Every failure (no table,
/// unmeasurable interval, zero-width interval, unknown venue, inverted range, collector error,
/// read-back error) is a clean [`Response::Error`], so the client always learns the outcome; a
/// partial `BackfillDone` is never sent. The ONE request that answers nothing is one whose client
/// has gone — the next section.
///
/// # ⚠ A request whose client has gone STOPS, and answers by closing
///
/// The collector runs inline, for as long as its window takes, and nothing else reads the socket
/// meanwhile — so the request's [`StopProbe`] goes to the collector as its fifth argument
/// (`crate::backfill::BackfillFn`'s doc), and a CHUNKED collector asks it between chunks: a
/// non-blocking peek that reads a FIN as gone and a pipelined frame as present. Once it has seen
/// the client gone, the ingest stops at that boundary with every chunk before it stored, this verb
/// logs ONE info line — the series, the window, and the collector's own account of the chunks it
/// stored, the rows it wrote and that repeating the request resumes — and the connection closes
/// WITHOUT a reply ([`Step::Close`]): nobody would read one. The read-back below does not run.
/// `docs/superpowers/specs/2026-10-01-backfill-cancel-on-client-drop-design.md` §1–§3 is the
/// argument, and the probe's own doc carries what it cannot see (a half-OPEN peer) and what it
/// reads too eagerly (a half-CLOSE, which cancels).
///
/// A ONE-BATCH lane — the keyless kline fold and the funding lane — never asks the probe, so it
/// runs to its end exactly as before, whoever is still listening; so does a chunked request whose
/// client stays. Nothing about the wire moved: no frame is written before the reply, `BackfillDone`
/// is unchanged and so is `PROTO_VERSION`.
///
/// # ⚠ An OPERATOR'S cancel stops it too — and is ANSWERED
///
/// While its collector runs, the request is REGISTERED in the table's registry
/// (`crate::backfill::BackfillTable::register`), which is what `Request::ListBackfills` lists and
/// `Request::CancelBackfill` flags from another connection. The probe the collector gets is the
/// COMPOSED one, `cancelled || peer gone`, latched: the cancel flag is asked first (it costs no
/// syscall) and, once raised, is never lowered. Each ask also counts one boundary, the listing's
/// progress figure. A request a cancel stopped differs from one whose client left in exactly one
/// way: its client is still THERE, so it gets a [`Response::Error`] naming the cancel and carrying
/// the collector's own account — the chunks stored, the rows written, and that repeating the
/// request resumes (the design's §3 and Q5). Never `BackfillDone`: the window is not in the store.
/// A collector that finished before it reached a boundary at which the flag was up answers
/// `BackfillDone` as usual — the window IS whole, and a cancel that stopped nothing is no reason to
/// say otherwise. The registration is dropped as soon as the collector returns, and its `Drop` is
/// what removes the entry on a PANIC too.
///
/// # ⚠ The read-back asks for the range's EDGES, never for its bars
///
/// The proof reports two numbers — the range's first and last stored `ts` — and the window it reads
/// is the CLIENT's, so it can be years of a fine interval. Reading it back with
/// `HistoryStore::load_bars` built every row of that window inside this daemon, whose memory cap is
/// shared with the market-data and recorder planes, to look at two of them: one long request could
/// OOM-kill the process. It goes through `HistoryStore::bar_edges` instead, which `HistoryStoreDataFusion` —
/// the store this daemon serves — answers from the `ts` column alone
/// (`crates/vike-datahub/tests/default_build/backfill_readback.rs`'s `the_backfill_readback_never_loads_the_range`
/// pins that this verb no longer reaches `load_bars`). What the proof proves narrows with it: the
/// rows are committed and readable through the served handle, not that every column of them
/// decodes — `bar_edges`' own doc says so.
///
/// The reply is byte-identical to the load-based one for every lane, `first_timestamp`/`last_timestamp` included:
/// `crates/vike-store/tests/reads/bar_edges.rs` holds the store's answer equal to the edges derived from
/// `load_bars`, and `crates/vike-datahub/tests/default_build/backfill_readback.rs` holds the verb's reply equal
/// to them through a real store.
///
/// # The funding lane
///
/// An `interval` of `vike_marketdata::interval::BarInterval::Funding` (`"funding"`) is a reserved LABEL, not a
/// step: it routes to `venue`'s [`vike_catalog::HistoryChannelLane::Funding`] entry — the market
/// funding-rate series, one row per venue of the gatewayhub client's `FUNDING_VENUES` roster —
/// instead of a bar lane. It is exempt from the forming-bar refusal below, and it ALONE is: a
/// funding point is a settled event with no close time, while every other unmeasurable step is
/// still refused. Its
/// unknown-venue refusal names the FUNDING set rather than the bar one, because the two differ and
/// a bar-venue list would send an operator to a venue with no funding source. A client learns the
/// lane exists from [`FEATURE_BACKFILL_FUNDING`], never from this refusal. The label names the
/// REQUEST only: the rows land in `kind=perp_metrics` (decision 0328), and the reply's edges are that
/// series' settlements ([`read_back`]).
///
/// # ⚠ The interval check, and why it is a REFUSAL rather than validation hygiene
///
/// `vike_backfill`'s shared ingest (`klines::ingest_klines`) drops the still-forming last candle
/// through `drop_forming_tail`, which measures the step with `vike_marketdata::interval::interval_ms` — and
/// that parser splits on a SINGLE trailing character over `s`/`m`/`h`/`d`. `1w`, `1M` and `1mo`
/// have no width there, so the guard **declines to act** (its own pinned test,
/// `unparseable_interval_leaves_bars_untouched`, says so: an unknown interval must never panic or
/// drop data, so the decision belongs to the caller). The caller is this verb.
///
/// ⚠ **The seam decides too now, and this verb's refusal is still not redundant.** 0059 Phase 1 put
/// the same refusal into `vike_backfill::klines::ingest_klines`, so a request that got past here
/// would be refused one layer down rather than writing a forming bar. Two things keep this one: it
/// answers BEFORE the venue lookup, so the message is about the step rather than about a collector
/// (`the_interval_refusal_precedes_the_venue_lookup` pins that ordering), and it answers before a
/// collector is entered at all, which on a synchronous per-request verb is the difference between a
/// refusal and a held connection. Both spell the one predicate,
/// `vike_marketdata::interval::measures_bar_step`, so they cannot drift about WHICH steps are refused.
///
/// What that costs if nobody decides: the venue's still-open weekly candle is stored as a CLOSED
/// bar, and the window's commit key is spent. `vike_store::HistoryStoreDataFusion`'s `commit_rows` checks
/// `has_commit` before anything else, so a corrective re-fetch of the same window returns `Ok(0)`
/// and reports success over the wrong row. There is no verb, flag or helper in this workspace that
/// retires a single commit key — the only remedy is destroying the whole `(venue, symbol,
/// interval)` series. And on a KEY-LESS server this verb is served while `delete_series_verb` is
/// withheld (`crate::datahub_cli`'s module doc, per
/// `docs/decisions/0050-a-key-less-datahub-serves-no-delete-verb.md`), on the argument that
/// "a backfill writes rows a re-fetch restores" — which is exactly the premise that fails here.
///
/// So the refusal sits where the seed verb's already does (`validate_seed_interval`, a narrower
/// allowlist on a narrower surface). This was the one automated dispatch path with no gate at all,
/// which is why 0059 Phase 2 could not widen the table without adding it — and since
/// docs/decisions/0094 deleted the collector supervisor, whose roster validator refused the same
/// steps at startup, it is the only refusal that answers before the collector seam.
///
/// ⚠ It is deliberately NOT a per-venue interval table —
/// `docs/decisions/0059-bars-and-ticks-for-every-venue-are-two-asks-not-one.md`'s Phase 1 owns
/// that, and a whole-verb refusal of an interval the STORE cannot measure is a different claim
/// from "this venue serves that step". Nor is it `SEED_INTERVALS`: that set is narrower still and
/// belongs to an OBSERVE-scoped verb; this one is Control-scoped and an operator asking for `3h`
/// on deribit is asking for something real.
///
/// # A data vendor's backfill
///
/// A `venue` the table mounts a VENDOR row for (`tardis`, `databento`, `yahoo`) goes to that row with the
/// request's `market` (the vendor's own word for it) before any refusal below: the vendor reads its own
/// intervals (`trades`, `book`, …) and refuses its own, typed. It runs registered and under the composed probe
/// like every chunked lane, and its answer states no edges: the rows are the market's leaves, which a read naming
/// no market does not read. A `market` on a venue's own history is refused: its market is the venue.
pub(super) fn backfill_verb(
    (venue, market, symbol, interval): (&str, Option<&str>, &str, &str),
    (start, end): (i64, i64),
    table: Option<&BackfillTable>,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    probe: &StopProbe,
) -> Response {
    let Some(table) = table else {
        return Response::Error(format!(
            "backfill: not compiled into this build — rebuild vike-datahub with \
             `--features backfill-serve`. (This build's features do not arm the backfill lane: the feature arms a remote lane and \
             links no bridge, because the gatewayhub serves the venues.) The `{FEATURE_BACKFILL}` \
             capability is deliberately absent from this server's Welcome.features."
        ));
    };
    if start > end {
        return Response::Error(format!(
            "backfill: inverted range — start {start} > end {end} (v1 takes one bounded \
             inclusive epoch-ms range per request)"
        ));
    }
    // A DATA VENDOR's row, before every venue refusal below (see the doc above).
    if let Some(vendor) = table.vendor(venue) {
        let ask = VendorAsk { market, symbol, interval, start, end };
        let lane = HistoryChannelLane::Vendor;
        let rows =
            run_registered(table, (venue, symbol, interval), (start, end), lane, probe, &|stop| {
                vendor(&ask, stop)
            });
        return match rows {
            Ok(rows_written) => Response::BackfillDone(BackfillDone {
                rows_written,
                first_timestamp: None,
                last_timestamp: None,
            }),
            Err(response) => *response,
        };
    }
    if let Some(market) = market {
        let refusal = vike_datahub_client::refusals::RefusalDatahub::BackfillMarketOfAVenue {
            venue: venue.to_string(),
            market: market.to_string(),
            vendors: table.vendors_supported().join(", "),
        };
        return Response::Refused(refusal.into());
    }
    // THE FUNDING LANE. `interval=funding` is a reserved LABEL, not a step
    // (`BarInterval::Funding`): a funding point is a settled event with no close
    // time, so the forming-bar refusal below does not apply to it.
    let funding = BarInterval::from_word(interval) == Some(BarInterval::Funding);
    // THE OPTION-TRADES LANE, the second reserved label: `symbol` is the venue's currency, and a trade
    // log has no bar step, so neither bar refusal below applies to it.
    let option_trades = interval == vike_data::source::OPTION_TRADES_INTERVAL;
    // THE MARKET-RULES LANE, the third reserved label: `symbol` is the text series' collector, and a
    // text has no bar step, so neither bar refusal below applies to it.
    let market_rules = interval == vike_data::source::RULES_INTERVAL;
    let reserved = crate::backfill::is_reserved_label(interval);
    // THE FORMING-BAR REFUSAL. Before the venue is looked up, so an operator gets the same answer
    // whichever venue they named — the `seed_series_verb` ordering rule — and before anything is
    // fetched, because the row this prevents cannot be taken back.
    if !reserved && !vike_marketdata::interval::measures_bar_step(interval) {
        return Response::Error(format!(
            "backfill: interval {interval:?} has no bar width this store can measure \
             (`vike_marketdata::interval::interval_ms` reads a count plus one of s/m/h/d, so `1w`, `1M` and \
             `1mo` are outside it). Refused HERE, before any venue is dispatched to, because the \
             collectors' still-forming-candle guard silently DECLINES on an interval it cannot \
             measure: the venue's open candle would be stored as a closed bar and the window's \
             commit key spent, making a corrective re-fetch a silent zero-row success. Ask for a \
             step the store can measure, or resample from one."
        ));
    }
    // THE ZERO-WIDTH REFUSAL, for every lane. `0m` MEASURES — `interval_ms` reads it as `Some(0)` —
    // so the forming-bar refusal above lets it through, but a bucket of no width is no bar: the
    // tick lane's resample would divide by it, and no kline venue serves such a step. Before the
    // venue lookup, for the same reason as the refusal above.
    if vike_marketdata::interval::interval_ms(interval) == Some(0) {
        return Response::Error(format!(
            "backfill: interval {interval:?} has zero width — a bar of no duration is no bar, so \
             there is nothing to fetch or resample. Refused before any venue is dispatched to; \
             nothing was fetched and no commit key was spent. Ask for a positive step such as `1m`."
        ));
    }
    // THE ONE-SPELLING REFUSAL, for every lane: the string becomes the series' `interval=` partition,
    // so `01m` would be a second series a reader of `1m` never sees. A width past an `i64` lands here
    // too. Before the venue lookup, for the same reason as the two refusals above.
    if !reserved && vike_marketdata::interval::canonical_bar_step_ms(interval).is_none() {
        return Response::Error(format!(
            "backfill: interval {interval:?} is not a canonical bar step: a positive count with no \
             leading zero, in range, followed by one of s/m/h/d. The string becomes the series' \
             interval, so a second spelling of one width would be a second series. Refused before \
             any venue is dispatched to; nothing was fetched and no commit key was spent."
        ));
    }
    let Some((lane, collector)) = table.get_with_lane(venue, interval) else {
        let (what, set) = if funding {
            ("funding-rate collector", table.funding_supported())
        } else if option_trades {
            ("option-trades collector", table.option_trades_supported())
        } else if market_rules {
            ("market-rules collector", table.market_rules_supported())
        } else {
            ("collector", table.supported())
        };
        return Response::Error(format!(
            "backfill: venue `{venue}` has no {what} in this build. Supported: [{}]",
            set.join(", ")
        ));
    };
    let run = |stop: &dyn Fn() -> bool| collector(symbol, interval, start, end, stop);
    let rows_written =
        match run_registered(table, (venue, symbol, interval), (start, end), lane, probe, &run) {
            Ok(rows) => rows,
            Err(response) => return *response,
        };
    // The market-rules lane stores texts, not bars, and each row's time is when it became known (a
    // market's start or close), never inside the requested window of market ENDS: there are no bar
    // edges to read back, so the reply says none.
    if market_rules {
        return Response::BackfillDone(BackfillDone {
            rows_written,
            first_timestamp: None,
            last_timestamp: None,
        });
    }
    let lane = if funding {
        ReadBackLane::Funding
    } else if option_trades {
        ReadBackLane::OptionTrades
    } else {
        ReadBackLane::Bars
    };
    read_back(store, (venue, symbol, interval), (start, end), lane, rows_written)
}

/// Which series a lane's [`read_back`] reads: the bars it wrote, the option trades, or the funding
/// settlements (`perp_metrics` rows carrying a rate, decision 0328).
#[derive(Clone, Copy)]
enum ReadBackLane {
    Bars,
    OptionTrades,
    Funding,
}

/// **One venue `Backfill` no client sent** — the keep-fresh scheduler's (`crate::renew`): [`backfill_verb`] whole,
/// its refusals, its registry entry (`ListBackfills` lists it with no peer, and `CancelBackfill` stops it) and its
/// read-back, under [`StopProbe::unattended`], which stops a chunked collector at its next boundary once `deadline` has
/// passed. A one-batch lane never asks the probe and runs to its end.
pub(crate) fn backfill_unattended(
    (venue, symbol, interval): (&str, &str, &str),
    window: (i64, i64),
    table: &BackfillTable,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    deadline: Instant,
) -> Response {
    let probe = StopProbe::unattended(deadline);
    backfill_verb((venue, None, symbol, interval), window, Some(table), store, &probe)
}

/// **The `ImportExecFills` verb**: a venue account's trade-history export into `kind=exec_fill`, through the mounted
/// table's import (`crate::backfill::BackfillTable::exec_fill_import`, `vike_backfill::execution_import`'s
/// `import_exec_fills`): one parse and ONE append under the fill window's key, so it has no chunk to stop at and the
/// same export again writes nothing. Answered [`Response::BackfillDone`] with the window as its edges; an export over
/// one request's cap ([`vike_datahub_client::upload::UPLOAD_CHUNK_BYTES`]) is refused before it is parsed, as the
/// client refuses it before it is sent.
pub(super) fn import_exec_fills_verb(
    (venue, symbol, export): (&str, &str, &str),
    table: Option<&BackfillTable>,
) -> Response {
    use vike_datahub_client::proto::FEATURE_IMPORT_EXEC_FILLS;
    let Some(import) = table.and_then(BackfillTable::exec_fill_import) else {
        // not-a-refusal: a server without the import does not advertise it, and the client refuses before sending
        return Response::Error(format!(
            "ImportExecFills: this datahub mounts no trade-history import (a `backfill-serve` build mounts it), so the \
             `{FEATURE_IMPORT_EXEC_FILLS}` capability is absent from its Welcome.features. Nothing was written."
        ));
    };
    let cap = vike_datahub_client::upload::UPLOAD_CHUNK_BYTES;
    if export.len() > cap {
        let refusal = vike_datahub_client::refusals::RefusalDatahub::ImportExecFillsTooLarge {
            bytes: export.len(),
            cap,
        };
        return Response::Refused(refusal.into());
    }
    match import(venue, symbol, export) {
        Ok((rows, first_timestamp, last_timestamp)) => {
            tracing::info!(
                venue,
                symbol,
                rows,
                "vike-datahub: trade-history export imported into kind=exec_fill"
            );
            Response::BackfillDone(BackfillDone {
                rows_written: rows as u64,
                first_timestamp,
                last_timestamp,
            })
        }
        Err(e) => collector_failed(format!("ImportExecFills {venue}/{symbol} failed: {e}"), &e),
    }
}

/// One registered run of a collector: its request's composed stop probe → rows written, or what a person reads.
type RegisteredRun<'a> = dyn Fn(&dyn Fn() -> bool) -> Result<usize, CarriedRefusal> + 'a;

/// **Run one REGISTERED collector under the request's composed probe** — the half every lane's request shares,
/// a vendor's included: listed while it runs, stopped by the client's going or an operator's cancel at a chunk
/// boundary, and its failure answered. `Ok` is the rows written; `Err` is the response already decided (the
/// client gone, a cancel, the collector's failure), boxed: a `Response` is large.
fn run_registered(
    table: &BackfillTable,
    (venue, symbol, interval): (&str, &str, &str),
    (start, end): (i64, i64),
    lane: HistoryChannelLane,
    probe: &StopProbe,
    collector: &RegisteredRun<'_>,
) -> Result<u64, Box<Response>> {
    // THE REGISTRY. Only a request that is about to RUN is registered — every refusal above has
    // answered already — and it stays listed exactly while its collector runs: `registration`'s
    // `Drop` removes it below, or on the unwind if the collector panics.
    let registration = table.register(venue, symbol, interval, (start, end), probe.peer, lane);
    let running = registration.request();
    // Set when the probe said "stop" because of the OPERATOR's flag rather than the peer.
    let stopped_by_cancel = Cell::new(false);
    // THE COMPOSED PROBE: `cancelled || peer gone`, latched by both halves. The flag first — it is
    // an atomic load where the other half is three syscalls — and every ask counts one boundary.
    let should_stop = || {
        running.reached_a_boundary();
        if running.cancelled() {
            stopped_by_cancel.set(true);
            return true;
        }
        probe.should_stop()
    };
    // Collector runs INLINE (v1 is synchronous per request; the collectors page + pace
    // internally), writing through the same store this server serves — under the request's stop
    // probe, which a chunked collector asks between chunks (see the doc above).
    let outcome = collector(&should_stop);
    // It has stopped running, whatever it answered: out of the registry before anything else, so a
    // cancel that arrives during the read-back below finds nothing to flag rather than a request
    // that can no longer stop.
    drop(registration);
    // THE CLIENT IS GONE. Whatever the collector answered, nobody is there to read it: one info line
    // at the request boundary, and `dispatch` turns this into `Step::Close` on the probe's latch, so
    // the `Response` below is never written. No read-back — it would prove a write to nobody.
    if probe.peer_gone() {
        let account = match &outcome {
            Ok(rows) => format!("the collector finished first: {rows} rows written"),
            Err(e) => e.to_string(),
        };
        tracing::info!(
            peer = ?probe.peer,
            venue,
            symbol,
            interval,
            start,
            end,
            "vike-datahub: backfill STOPPED at a chunk boundary — its client closed the connection \
             while it ran, so no reply is written and the connection closes. Every chunk before the \
             boundary stays stored, and repeating the request resumes there. The collector's \
             account: {account}"
        );
        return Err(Box::new(Response::Error(format!(
            "backfill {venue}/{symbol}@{interval} [{start}, {end}]: stopped — its client closed \
             the connection while it ran (nothing failed; repeating the request resumes). \
             {account}"
        ))));
    }
    // AN OPERATOR CANCELLED IT. The client is still here, so it is ANSWERED — with an error, never
    // `BackfillDone`, because the window is not in the store. The collector's own text is the
    // account of what IS: its stop names the boundary, the chunks stored and the rows written.
    // (An `Ok` here means the collector reached its end without stopping on the flag: the window is
    // whole and the ordinary answer below is the true one.)
    if stopped_by_cancel.get()
        && let Err(account) = &outcome
    {
        tracing::info!(
            peer = ?probe.peer,
            venue,
            symbol,
            interval,
            start,
            end,
            "vike-datahub: backfill STOPPED at a chunk boundary — CANCELLED by an operator \
             (`CancelBackfill` from another connection); its client is answered with the cancel. \
             Every chunk before the boundary stays stored, and repeating the request resumes there. \
             The collector's account: {account}"
        );
        return Err(Box::new(Response::Error(format!(
            "backfill {venue}/{symbol}@{interval} [{start}, {end}]: CANCELLED by an operator \
             (`CancelBackfill`) and stopped at a chunk boundary — nothing failed: every chunk \
             before the boundary is stored, and repeating the request resumes there. {account}"
        ))));
    }
    outcome.map(|n| n as u64).map_err(|e| {
        Box::new(collector_failed(format!("backfill {venue}/{symbol}@{interval} failed: {e}"), &e))
    })
}

/// The write-through proof of a venue's lane: what the requested range now holds, read through the served handle.
fn read_back(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    (venue, symbol, interval): (&str, &str, &str),
    (start, end): (i64, i64),
    lane: ReadBackLane,
    rows_written: u64,
) -> Response {
    // Write-through proof + the client's seam bookkeeping: what the requested range now holds,
    // asked of the SERVED handle — the same series, range, parts and row filter the client's
    // follow-up LoadBars would read. ⚠ EDGES, never bars: this window is the CLIENT's and can span
    // years of a fine interval, and loading it would hold every row in this daemon's memory only to
    // read two timestamps off the ends (see the doc above, and `HistoryStore::bar_edges`).
    // The option-trades lane stores no bars: its read-back is the trade series' own edges. The funding
    // lane's is its `perp_metrics` settlements, READ: a settlement an hour at most, a row of another
    // producer between them, so the edges of the rows carrying a rate.
    let range = TimestampRange { start: Some(start), end: Some(end) };
    let edges = match lane {
        ReadBackLane::OptionTrades => origin_of(StoreKindId::OptionTrade, venue)
            .and_then(|venue| store.option_trade_edges(venue, symbol, range))
            .map(|e| (e.first_timestamp, e.last_timestamp)),
        ReadBackLane::Bars => origin_of(StoreKindId::Bar, venue)
            .and_then(|venue| store.bar_edges(venue, symbol, interval_of(interval)?, range))
            .map(|e| (e.first_timestamp, e.last_timestamp)),
        ReadBackLane::Funding => origin_of(StoreKindId::PerpMetrics, venue)
            .and_then(|venue| store.scan_perp_metrics(venue, symbol, range))
            .map(|rows| {
                let settled = vike_data::perp_metrics_log::funding_rows(&rows);
                (settled.first().map(|r| r.ts), settled.last().map(|r| r.ts))
            }),
    };
    match edges {
        Ok((first_timestamp, last_timestamp)) => {
            Response::BackfillDone(BackfillDone { rows_written, first_timestamp, last_timestamp })
        }
        Err(e) => Response::Error(format!(
            "backfill {venue}/{symbol}@{interval}: collector wrote {rows_written} rows but the \
             read-back failed: {e}"
        )),
    }
}

/// The refusal a server with NO collector table answers both registry verbs with — it runs no
/// backfill, so there is nothing to list and nothing to stop, and `served_features` withholds
/// [`FEATURE_BACKFILL_CANCEL`] for the same reason. An error rather than an empty list, so "this
/// server cannot run a backfill at all" never reads as "nothing is running".
///
/// ⚠ It must not mention a SCOPE: a key-less server answers it to every caller, and
/// `crates/vike-datahub/tests/default_build/auth_roundtrip.rs` reads a scope word in a key-less answer as a
/// refusal on authentication grounds.
pub(super) fn no_backfill_registry(verb: &str) -> String {
    format!(
        "{verb}: this datahub mounts no collector table, so it runs no Backfill to list or stop — \
         the `{FEATURE_BACKFILL_CANCEL}` capability is deliberately absent from its \
         Welcome.features. Nothing was changed."
    )
}

/// **The `CancelBackfill` verb**: raise the cancel flag of every running request on one series
/// that can stop, and answer at once with which it flagged and which it could not
/// (`crate::backfill::BackfillTable::cancel` does the work; this verb adds the door and the log).
///
/// It does not wait: a flagged request stops at its NEXT chunk boundary on its own connection's
/// thread, and answers ITS client there (see [`backfill_verb`]'s cancel section). Nothing stored is
/// touched, which is why the verb is Control and not keys-only, and is served on a key-less
/// loopback server exactly as `Backfill` is —
/// `docs/decisions/0101-cancelling-a-backfill-is-a-control-verb-served-wherever-backfill-is.md`.
/// The scope check happened before this was reached, in `handle_connection`.
///
/// ONE info line per cancel — an operator's act on other connections' work is worth the line, and
/// it is at a request boundary, not per frame.
pub(super) fn cancel_backfill_verb(
    venue: &str,
    symbol: &str,
    interval: &str,
    table: Option<&BackfillTable>,
    peer: Option<SocketAddr>,
) -> Response {
    let Some(table) = table else {
        return Response::Error(no_backfill_registry("CancelBackfill"));
    };
    let done = table.cancel(venue, symbol, interval);
    let ids = |rows: &[vike_datahub_client::proto::BackfillRunWire]| {
        rows.iter().map(|r| r.id).collect::<Vec<_>>()
    };
    tracing::info!(
        ?peer,
        venue,
        symbol,
        interval,
        flagged = ?ids(&done.flagged),
        unstoppable = ?ids(&done.unstoppable),
        "vike-datahub: CancelBackfill — the flagged requests stop at their next chunk boundary; \
         the unstoppable ones run to their end ({BACKFILL_ONE_BATCH})"
    );
    Response::BackfillsCancelled(done)
}
