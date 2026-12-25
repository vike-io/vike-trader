//! **A mount's INPUTS, read from the DATAHUB** (decision 0271's live half; the owner's ruling of
//! 2026-10-20: prices go gateway, datahub, db, and strategies read from the datahub): the core's
//! [`vike_core::CoreConfig::input_opener`] and what keeps each opened input fresh. BOTH arms hand it in
//! ([`datahub_inputs`]): the live arm (`live_runtime_with`) and the paper arm (`flags.tradehub_live` off,
//! `start_paper`), so a paper mount reads its inputs as a live one does.
//!
//! - **At mount** the core asks [`input_opener`] for each name its strategy declares. The name goes
//!   through the profile's `[inputs]` remap (the backtest profile's table, `ProfileDaemon::inputs`) and is
//!   parsed by the backtest's grammar (`vike_data::store::series::parse_input_name_for`: a one-part name,
//!   `"1d"`, is the mount's own symbol at that bar length). Its history is read as deep as a backtest reads
//!   it (`vike_backtest`'s `load_inputs`): an input whose bars are LONGER than the mount's own reads its
//!   whole stored history, any other its last [`INPUT_HISTORY_BARS`] bars (more than a backtest's one bar
//!   before its window). The read goes through the datahub's strategy lane
//!   (`vike_datahub_client::strat::input_bars`, the `StrategyInputBars` read, on this daemon's lane key), under
//!   the store's bar ceiling: a history longer than one reply can carry is the datahub's refusal by name,
//!   never a shorter answer. It runs on the core's fold thread, so it is BOUNDED ([`within`],
//!   [`INPUT_READ_BOUND`]). A name that does not parse, a read that fails or outlives its bound, or a series
//!   the store holds no bar of refuses the mount by name in the core.
//! - **A venue's own candles** (`VENUE:SYMBOL:INTERVAL`, a higher timeframe of the traded symbol among
//!   them) are then held open over the strategy lane like a mount's own bar series, by the instrument's USER name
//!   (decision 0290, [`input_key`]: the series is read by its store name, the lane asked by the user name its bridge
//!   translates): [`InputKeep::venue_series`]
//!   joins the bar keeper's list (`TradeLeaseRegistry::keep_bars`), so their closes reach the core through the arm's
//!   sink, no second feed. The paper arm dials no feed at all (its mounts hear no bar of their own either),
//!   so there nothing keeps a venue series fresh and such an input turns stale.
//! - **A lane** (`LANE:VENUE:SYMBOL:INTERVAL`, a user's CSV import), which nothing streams, is read again
//!   after its last bar every [`LANE_REFRESH_EVERY`] ([`spawn_lane_refresher`], a thread of its own, never
//!   the core's), and what is new goes to the core as a bar seed under the lane's key ([`input_key`]), on
//!   both arms.
//! - **A perpetual's perp metrics** (`perp_metrics:VENUE:SYMBOL`, decision 0328, verdict 4) are read through their own
//!   strategy-lane read ([`PerpMetricReader`], `vike_datahub_client::strat::perp_metrics`): at mount the last
//!   `vike_data::store::series::PERP_METRICS_INPUT_HISTORY_MS` of rows (a backtest's depth), merged one per `ts`
//!   ([`open_perp_metrics`]); then, by the same thread as the lanes, the last [`PERP_METRICS_REREAD_MS`] again on every
//!   pass, sent whole as `Ingest::PerpMetricSeed` ([`InputKeep::refresh_perp_metrics`]), so a producer that writes a
//!   past hour late (a daily panel) lands in place. Nothing streams it; it is stale once its newest row is two
//!   [`PERP_METRICS_STALE_UNIT_MS`] old.
//!
//! Nothing here is persisted: a restart opens every input again at its mount.

use std::collections::BTreeMap;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use vike_data::SeriesId;
use vike_data::store::series::{PERP_METRICS_INPUT_HISTORY_MS, SeriesOwn, parse_input_name_for};
use vike_marketdata::{Bar, PerpMetric};
use vike_model::{InstrumentKey, SeriesKey, StoreKindId};

/// How far back an input whose bars are NOT longer than the mount's own is read at mount, in its own
/// bars: a thousand hours of an hourly input on an hourly mount. A longer one reads its whole history.
pub(super) const INPUT_HISTORY_BARS: i64 = 1_000;

/// How long ONE input's read at mount may take before the mount is refused by name. The core asks its
/// opener on the fold thread, at both mount doors, and the datahub client's own bounds (a 10 s connect,
/// a 10 s handshake, a 300 s reply) would hold the fold that long on a datahub that hangs. Not measured:
/// how long the datahub takes to answer an input's history, a whole one under the bar ceiling included.
pub(super) const INPUT_READ_BOUND: Duration = Duration::from_secs(5);

/// How often a lane input, and a perp-metrics input, is read again from the store.
pub(super) const LANE_REFRESH_EVERY: Duration = Duration::from_secs(60);

/// A perp-metrics input's STALE unit (`vike_core::InputRead::interval_ms`): it holds its mount's opening orders once its
/// newest row is more than two of these old. One day, because a producer may write a whole UTC day at once after it
/// ends (`data.vike.io`'s Hyperliquid panel: decision 0328, Hyperliquid's one source), so a row a day old is fresh.
/// shortcut: one unit for every producer; a per-producer cadence when a strategy needs a tighter guard on a venue whose
/// live funding recorder writes each settlement as it happens.
pub(super) const PERP_METRICS_STALE_UNIT_MS: i64 = vike_model::MS_PER_DAY;

/// How far back a perp-metrics input is read again on each pass: the tail a late producer may still write into (a
/// whole UTC day after it ends), resent whole so the core replaces what it holds from its first row on.
pub(super) const PERP_METRICS_REREAD_MS: i64 = 3 * PERP_METRICS_STALE_UNIT_MS;

/// One stored-series read, `(series, first, last)` with both epoch-ms bounds inclusive: the bars, or why
/// they could not be read. Production is [`super::live_runtime`]'s datahub read.
pub(super) type InputReader =
    Arc<dyn Fn(&SeriesId, i64, i64) -> Result<Vec<Bar>, String> + Send + Sync>;

/// [`InputReader`]'s twin for a perp-metrics input (decision 0328): the series' rows in the window, every producer's,
/// or why they could not be read. Production is [`super::live_runtime`]'s `datahub_perp_metrics_reader`.
pub(super) type PerpMetricReader =
    Arc<dyn Fn(&SeriesId, i64, i64) -> Result<Vec<PerpMetric>, String> + Send + Sync>;

/// One lane input the refresher reads again.
struct Lane {
    id: SeriesId,
    key: SeriesKey,
    /// The newest bar the core was sent.
    last_timestamp: i64,
    /// A read failed and was said; quiet until one succeeds.
    failing: bool,
}

/// What this node keeps fresh for the inputs the core opened: shared by the opener (which adds), the bar
/// keeper (which reads the venue series) and the lane refresher. Never shrinks: a series stays open to the
/// teardown, as a mount's own bar series does.
#[derive(Default)]
pub(super) struct InputKeep {
    venue_series: Mutex<Vec<SeriesKey>>,
    lanes: Mutex<Vec<Lane>>,
    /// Each perp-metrics input's series and the perp its rows are filed under (`vike_core::InputRead::key`'s
    /// instrument), and whether its last read failed (said once).
    perp_metrics: Mutex<Vec<(SeriesId, InstrumentKey, bool)>>,
}

impl InputKeep {
    /// The venue series the bar keeper holds open, `(venue, symbol, interval)`.
    pub(super) fn venue_series(&self) -> Vec<SeriesKey> {
        self.venue_series.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Keep `id` fresh from now on, its newest bar at `last_timestamp`.
    fn keep(&self, id: &SeriesId, key: &SeriesKey, last_timestamp_value: i64) {
        if id.source.is_none() {
            let mut held = self.venue_series.lock().unwrap_or_else(PoisonError::into_inner);
            if !held.contains(key) {
                held.push(*key);
            }
            return;
        }
        let mut lanes = self.lanes.lock().unwrap_or_else(PoisonError::into_inner);
        if !lanes.iter().any(|l| &l.key == key) {
            lanes.push(Lane {
                id: id.clone(),
                key: *key,
                last_timestamp: last_timestamp_value,
                failing: false,
            });
        }
    }

    /// **Read every lane again after its newest bar, up to `now`**, and hand what is new to `send` under the
    /// lane's key. A failed read is said once at `warn` and asked again at the next pass. `send` answers
    /// `false` when the core is gone; the pass then stops and says so with `false`. No lock is held across a
    /// read.
    pub(super) fn refresh_lanes(
        &self,
        read: &InputReader,
        send: &dyn Fn(SeriesKey, Vec<Bar>) -> bool,
        now: i64,
    ) -> bool {
        let due: Vec<(SeriesId, SeriesKey, i64)> = self
            .lanes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|l| (l.id.clone(), l.key, l.last_timestamp))
            .collect();
        for (id, key, last_timestamp) in due {
            let read = read(&id, last_timestamp.saturating_add(1), now);
            let mut lanes = self.lanes.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(lane) = lanes.iter_mut().find(|l| l.key == key) else { continue };
            match read {
                Ok(bars) => {
                    lane.failing = false;
                    let Some(newest) = bars.iter().map(|b| b.timestamp).max() else { continue };
                    lane.last_timestamp = newest;
                    drop(lanes);
                    if !send(key, bars) {
                        return false;
                    }
                }
                Err(why) => {
                    if !std::mem::replace(&mut lane.failing, true) {
                        tracing::warn!(
                            lane = %id.source.as_deref().unwrap_or_default(), venue = %id.venue,
                            symbol = %id.symbol, interval = %key.interval,
                            "an input lane could not be read again from the datahub ({why}): the mount keeps \
                             the bars it holds, and an input older than two of its bars holds its opening \
                             orders. Asked again every minute, said once"
                        );
                    }
                }
            }
        }
        true
    }
}

impl InputKeep {
    /// Keep the perp-metrics series `id` fresh from now on, its rows filed under `perp`.
    fn keep_perp_metrics(&self, id: &SeriesId, perp: InstrumentKey) {
        let mut held = self.perp_metrics.lock().unwrap_or_else(PoisonError::into_inner);
        if !held.iter().any(|(_, k, _)| *k == perp) {
            held.push((id.clone(), perp, false));
        }
    }

    /// **Read every perp-metrics input's last [`PERP_METRICS_REREAD_MS`] again, up to `now`**, and hand its rows (one per
    /// `ts`) to `send` under its perp: the whole tail, which the core files in place of what it holds from its first row
    /// on (`vike_core`'s `feed_perp_metrics`). A failed read is said once at `warn` and asked again at the next pass;
    /// `send` answers `false` when the core is gone, which ends the pass with `false`. No lock is held across a read.
    pub(super) fn refresh_perp_metrics(
        &self,
        read: &PerpMetricReader,
        send: &dyn Fn(InstrumentKey, Vec<PerpMetric>) -> bool,
        now: i64,
    ) -> bool {
        let due: Vec<(SeriesId, InstrumentKey)> = self
            .perp_metrics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(id, perp, _)| (id.clone(), *perp))
            .collect();
        for (id, perp) in due {
            let read = read(&id, now.saturating_sub(PERP_METRICS_REREAD_MS), now);
            let mut held = self.perp_metrics.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((_, _, failing)) = held.iter_mut().find(|(_, k, _)| *k == perp) else {
                continue;
            };
            match read {
                Ok(rows) => {
                    *failing = false;
                    drop(held);
                    let rows = vike_data::perp_metrics_log::merged_by_ts(&rows);
                    if !rows.is_empty() && !send(perp, rows) {
                        return false;
                    }
                }
                Err(why) => {
                    if !std::mem::replace(failing, true) {
                        tracing::warn!(
                            venue = %id.venue, symbol = %id.symbol,
                            "a perp-metrics input could not be read again from the datahub ({why}): the mount keeps \
                             the rows it holds, and one whose newest row is two days old holds its opening orders. \
                             Asked again every minute, said once"
                        );
                    }
                }
            }
        }
        true
    }
}

/// A venue's KEPT rows as this process reads them: `vike_catalog::kept_list` in production.
pub(super) type KeptRows = fn(&str) -> Option<Arc<Vec<vike_model::Instrument>>>;

/// **The key the core files an input's bars under**, typed here, where the input's names enter: a venue's own
/// candles under the strategy lane's own `(venue, symbol, interval)`, so the feed's bars of it land there, the
/// symbol the instrument's USER name (decision 0290: the name the price lane is asked by and its bridge
/// translates, audit flag DUK-4), found from the stored series' STORE name by its row among `kept`'s; a lane's
/// under its venue with the lane leading its symbol (`user-mine:USDT-USD`, `vike_model::SeriesKey`'s doc), a
/// key no venue feed names.
///
/// # Errors
/// The venue keeps no list, or it holds no row (or two) of the stored name: the translator's refusal in words. A
/// venue word this build does not know, or an interval word no bar interval reads: `vike_model::RefusalSeriesKey`,
/// rendered (its id and text).
pub(super) fn input_key(id: &SeriesId, kept: KeptRows) -> Result<SeriesKey, String> {
    let interval = id.interval.map(|i| i.to_string()).unwrap_or_default();
    let (venue, interval) = (id.venue.word(), interval.as_str());
    match id.source.as_deref() {
        Some(lane) => SeriesKey::from_words(venue, &format!("{lane}:{}", id.symbol), interval)
            .map_err(|refusal| refusal.rendered()),
        None => {
            let rows = kept(venue).unwrap_or_default();
            let user = vike_catalog::names_of_store_name(&rows, venue, &id.symbol)?.user;
            SeriesKey::from_words(venue, &user, interval).map_err(|refusal| refusal.rendered())
        }
    }
}

/// **The core's input opener** (the module doc): `name` through `remap` (the profile's `[inputs]`), parsed
/// against the mount's own series, its history read up to `now()` through `read` (the whole of it for an
/// input whose bars are longer than the mount's `interval`, else its last [`INPUT_HISTORY_BARS`]), filed under
/// [`input_key`] over `kept`, and the series kept fresh when the store holds any of it.
pub(super) fn input_opener(
    keep: Arc<InputKeep>,
    read: InputReader,
    metrics: PerpMetricReader,
    now: fn() -> i64,
    kept: KeptRows,
    remap: BTreeMap<String, String>,
) -> vike_core::InputOpener {
    Box::new(move |name: &str, venue: &str, symbol: &str, interval: &str| {
        let read_as = remap.get(name).map_or(name, String::as_str);
        let own = Ok(SeriesOwn { venue, symbol, lane: None });
        let (id, interval_ms) = parse_input_name_for(read_as, own).map_err(|e| {
            if read_as == name { e } else { format!("[inputs] maps it to {read_as:?}: {e}") }
        })?;
        let end = now();
        if id.kind == StoreKindId::PerpMetrics {
            return open_perp_metrics(&keep, &metrics, &id, end);
        }
        // The backtest's depth (`vike_backtest`'s `load_inputs`): a higher timeframe reads its whole history,
        // and a mount whose interval has no length (as the backtest's tick lane) reads every input so.
        let own_ms = vike_marketdata::interval::interval_ms(interval).unwrap_or(0);
        let start = if interval_ms > own_ms {
            0
        } else {
            end.saturating_sub(interval_ms.saturating_mul(INPUT_HISTORY_BARS))
        };
        let bars = read(&id, start, end)?;
        let key = input_key(&id, kept)?;
        if let Some(newest) = bars.iter().map(|b| b.timestamp).max() {
            keep.keep(&id, &key, newest);
        }
        // The calendar its market keeps, by the backtest's coverage rule and the class its KEPT row states: with
        // one, only the market's open time counts toward staleness and closed time never does
        // (`vike_core::InputRead::calendar`); a symbol the kept list does not carry has none.
        let row = super::settings::session_row(id.venue.word(), &id.symbol);
        let calendar = vike_catalog::trading_calendar(id.venue.word(), row.as_ref());
        // A venue's own candles are streamed by its feed, so a decision waits for each of their bars past the moment's
        // timeout (decision 0271 as amended 2026-12-13); a lane's bars are re-read on a timer, and no decision waits.
        let streamed = id.source.is_none();
        Ok(vike_core::InputRead { key, interval_ms, bars, calendar, streamed, perp_metrics: None })
    })
}

/// **A perp-metrics input opened** (decision 0328, verdict 4): the series' rows of the last
/// [`PERP_METRICS_INPUT_HISTORY_MS`] up to `end` (the depth a backtest reads before its window), one per `ts`, filed
/// under the perp's own key, its store symbol (a key no venue feed names: nothing streams it), and kept fresh by the
/// refresher ([`InputKeep::refresh_perp_metrics`]) once the store holds a row of it. Its interval word is the stale
/// unit's, read by nothing (`vike_core::InputRead::perp_metrics`).
fn open_perp_metrics(
    keep: &InputKeep,
    metrics: &PerpMetricReader,
    id: &SeriesId,
    end: i64,
) -> Result<vike_core::InputRead, String> {
    let read = metrics(id, end.saturating_sub(PERP_METRICS_INPUT_HISTORY_MS), end)?;
    let rows = vike_data::perp_metrics_log::merged_by_ts(&read);
    let key = SeriesKey::from_words(id.venue.word(), &id.symbol, "1d")
        .map_err(|refusal| refusal.rendered())?;
    if !rows.is_empty() {
        keep.keep_perp_metrics(id, key.instrument);
    }
    Ok(vike_core::InputRead {
        key,
        interval_ms: PERP_METRICS_STALE_UNIT_MS,
        bars: Vec::new(),
        calendar: None,
        streamed: false,
        perp_metrics: Some(rows),
    })
}

/// **The core's series calendar** (`vike_core::CoreConfig::series_calendar`, decision 0307 as amended 2026-12-13): a
/// series a strategy decides on to its market's trading calendar, by the rule an input's is answered by
/// (`vike_catalog::trading_calendar` over the series' KEPT row, `super::settings::session_row`), so a leg whose market
/// is closed holds no decision. `None` for a market open every minute and for one no kept row states. Asked once per
/// series on the fold thread; both arms hand it in.
pub(super) fn series_calendar(key: SeriesKey) -> Option<vike_venues::SessionCalendar> {
    let venue = key.instrument.venue.word();
    let row = super::settings::session_row(venue, key.instrument.symbol.as_str());
    vike_catalog::trading_calendar(venue, row.as_ref())
}

/// Start the thread that reads every lane input again each `every` ([`InputKeep::refresh_lanes`]) and sends
/// what is new through `send`, until the keep is dropped or the core is gone.
pub(super) fn spawn_lane_refresher<S, M>(
    keep: Weak<InputKeep>,
    (read, send): (InputReader, S),
    (metrics, send_metrics): (PerpMetricReader, M),
    every: Duration,
) where
    S: Fn(SeriesKey, Vec<Bar>) -> bool + Send + 'static,
    M: Fn(InstrumentKey, Vec<PerpMetric>) -> bool + Send + 'static,
{
    let spawned = std::thread::Builder::new().name("input-lanes".into()).spawn(move || {
        loop {
            std::thread::sleep(every);
            let Some(keep) = keep.upgrade() else { return };
            let now = vike_model::now_ms();
            if !keep.refresh_lanes(&read, &send, now)
                || !keep.refresh_perp_metrics(&metrics, &send_metrics, now)
            {
                return;
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(
            "could not start the thread that reads input lanes again ({e}): a mount reading a user's lane \
             sees the bars it held at mount, and the input turns stale"
        );
    }
}

/// **`read`, BOUNDED** (the fold-thread read at mount, [`INPUT_READ_BOUND`]): each call runs on a thread of
/// its own and is answered within `bound`, or refused with the bound named. A read past its bound runs on
/// to its own end on that thread and its answer is dropped; it holds no lock of the core's. Rows of any kind: an
/// [`InputReader`]'s bars, a [`PerpMetricReader`]'s rows.
#[expect(clippy::type_complexity)] // the two readers' own shape, over the row type
pub(super) fn within<T: Send + 'static>(
    read: Arc<dyn Fn(&SeriesId, i64, i64) -> Result<Vec<T>, String> + Send + Sync>,
    bound: Duration,
) -> Arc<dyn Fn(&SeriesId, i64, i64) -> Result<Vec<T>, String> + Send + Sync> {
    Arc::new(move |id: &SeriesId, start: i64, end: i64| {
        let (tx, rx) = sync_channel(1);
        let (read, owned) = (Arc::clone(&read), id.clone());
        std::thread::Builder::new()
            .name("input-read".into())
            .spawn(move || {
                let _ = tx.send(read(&owned, start, end));
            })
            .map_err(|e| format!("could not start the thread that reads it ({e})"))?;
        rx.recv_timeout(bound).unwrap_or_else(|e| {
            Err(match e {
                RecvTimeoutError::Timeout => format!(
                    "the datahub did not answer within {bound:?}, and a mount does not wait longer on \
                     the core's thread"
                ),
                RecvTimeoutError::Disconnected => "its read ended with no answer".to_string(),
            })
        })
    })
}

/// **What both arms hand their core for its inputs**: the opener over the datahub's read
/// ([`super::live_runtime::datahub_input_reader`]), bounded by [`INPUT_READ_BOUND`], through the profile's
/// `[inputs]` `remap`, and the keep it fills. Once the core is up the caller starts
/// [`spawn_datahub_lane_refresher`] (and, on the live arm, hands [`InputKeep::venue_series`] to the bar
/// keeper).
pub(super) fn datahub_inputs(
    remap: BTreeMap<String, String>,
) -> (Arc<InputKeep>, vike_core::InputOpener) {
    let keep = Arc::new(InputKeep::default());
    let read = within(super::live_runtime::datahub_input_reader(), INPUT_READ_BOUND);
    let metrics = within(super::live_runtime::datahub_perp_metrics_reader(), INPUT_READ_BOUND);
    let opener = input_opener(
        Arc::clone(&keep),
        read,
        metrics,
        vike_model::now_ms,
        vike_catalog::kept_list,
        remap,
    );
    (keep, opener)
}

/// The lane refresher of [`datahub_inputs`]' keep ([`spawn_lane_refresher`] every [`LANE_REFRESH_EVERY`]),
/// reading the datahub on its own thread, never the core's, and handing what is new to `handle`'s bar lane as
/// a seed, and each perp-metrics input's re-read tail as `Ingest::PerpMetricSeed`. It ends with the core (a refused
/// seed) or the keep; with no lane and no perp-metrics input it reads nothing.
pub(super) fn spawn_datahub_lane_refresher(keep: &Arc<InputKeep>, handle: &vike_core::CoreHandle) {
    let bars = handle.bar_sender();
    let metric_rows = handle.bar_sender();
    let send_bars = move |key: SeriesKey, seed| {
        let SeriesKey { instrument, interval } = key;
        let (venue, symbol) = (instrument.venue, instrument.symbol);
        bars.seed(vike_execution::BarSeed { venue, symbol, interval, bars: seed }).is_ok()
    };
    let send_metrics = move |perp: InstrumentKey, rows| {
        let InstrumentKey { venue, symbol } = perp;
        metric_rows.perp_metrics(vike_execution::PerpMetricSeed { venue, symbol, rows }).is_ok()
    };
    spawn_lane_refresher(
        Arc::downgrade(keep),
        (super::live_runtime::datahub_input_reader(), send_bars),
        (super::live_runtime::datahub_perp_metrics_reader(), send_metrics),
        LANE_REFRESH_EVERY,
    );
}
