//! **The engine's book seeds: one worker, one weight gate per REST pool, the timed re-seed's schedule**
//! (`docs/decisions/0333-every-venues-market-data-runs-through-one-engine-and-every-book-seed-through-one-budget-per-ip.md`).
//!
//! - **One gate per (venue, REST pool) for EVERY seed** ([`DataClientBusSeeds`]): a blocking FIFO
//!   [`crate::ratelimit::RateGate`] over a one-minute window, sized at the venue row's `seed_budget_percent` of the
//!   pool's per-IP weight ceiling (`vike_venues::venue_rate_limits::rate_limits_for`'s weighted history row: the
//!   binance family's `REQUEST_WEIGHT`), so the rest of the pool stays for orders, reconcile and history. A pool whose
//!   row meters no weight is not gated here.
//! - **Every seed is charged into the gatewayhub's ledger** (`crate::read_budget`'s one sink, the same meter the
//!   history replays spend), so the gatewayhub's status shows the seed weight beside the rest of the pool's reads. A
//!   refused charge skips the fetch; the book retries after its backoff.
//! - **Trading books first**: a seed of a book a trading holder holds (a pump) is served before every other queued
//!   one, then in arrival order.
//! - **One worker thread per engine**, so the fetches are serial: a seed is a quarter second, and the gate, not the
//!   worker, is what bounds the rate.
//! - **A job carries its own answer path** ([`SeedJob::run`], [`seed_run`]): a book's seed answers on its book's
//!   connection, a bars lane's fill (`super::client`, decision 0344) on that lane's warm-up, so both share the one
//!   worker and the one gate.
//! - **The timed re-seed** ([`next_reseed_ms`], [`reseed_interval_ms`]): a book re-seeds on its own fixed grid of
//!   instants, `phase + k × interval`, where `phase` is a hash of `(venue, symbol)`, so books that started together
//!   never re-seed together; and the interval is `max(row interval, books × weight / budget)`, so the TOTAL seed
//!   weight stays inside the gate whatever the number of books: the interval stretches instead.
//!
//! A book seed's `started` flag is raised by its fetch, immediately before its request goes out: from then on the
//! book's connection HOLDS each diff it reads for the splice, and a diff read before then was sent before the request,
//! so the snapshot already holds it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use vike_marketdata::L2BookLevel;
use vike_venues::venue_rate_limits::{
    VenueRateLimitsHistory, VenueRateLimitsMarket, rate_limits_for,
};

use crate::ratelimit::RateGate;

/// A REST book snapshot: `(sequence, bids, asks)`, bids best first.
pub type DataClientBusSnapshot = (u64, Vec<L2BookLevel>, Vec<L2BookLevel>);

/// Where a seed of one book spends: the REST pool (its host; one gate per pool), the market whose rate-limit row meters
/// that pool, and the request's weight on it. The venue's facts, beside the URL it builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataClientBusSeedCost {
    /// The pool's key (the REST host): one gate per key.
    pub pool: &'static str,
    /// The market whose `rate_limits_for` row meters the pool.
    pub market: VenueRateLimitsMarket,
    /// The snapshot request's weight.
    pub weight: u32,
}

/// Which seeds go first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DataClientBusPriority {
    /// A book a trading holder holds (a mounted or admitted symbol's pump).
    Trading,
    /// Every other holder: strategy lanes, the recorder, a DOM window.
    Other,
}

/// What a seed answered, back on its book's connection.
pub(super) struct SeedDone {
    /// The book's wire name on its connection.
    pub name: String,
    /// The book's seed generation when it asked: an older answer is dropped.
    pub generation: u64,
    pub result: Result<DataClientBusSnapshot, String>,
}

/// One queued seed: what it spends, and its own fetch and answer path (the module doc).
pub(super) struct SeedJob {
    pub venue: &'static str,
    /// The symbol, as the ledger names it.
    pub symbol: String,
    /// What the gate's throttle line calls it (`book seed`, `bars fill`).
    pub what: &'static str,
    pub cost: DataClientBusSeedCost,
    pub priority: DataClientBusPriority,
    /// Run once the gate let it go, told whether the ledger admitted the charge ([`seed_run`]).
    pub run: Box<dyn FnOnce(bool) + Send>,
}

/// A job's run ([`SeedJob::run`]): admitted, `fetch` (a panic answers as a failed fetch) and its result into `answer`;
/// refused by the ledger, `answer` hears the refusal and nothing is fetched.
pub(super) fn seed_run<T: 'static>(
    fetch: impl FnOnce() -> Result<T, String> + Send + 'static,
    answer: impl FnOnce(Result<T, String>) + Send + 'static,
) -> Box<dyn FnOnce(bool) + Send> {
    Box::new(move |admitted| {
        let result = if admitted {
            // A panicking fetch answered nothing, as one that failed.
            let fetched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(fetch));
            // not-a-refusal: a fetch that panicked is a bug, said in its asker's log, answering no request
            fetched.unwrap_or_else(|_| Err("the seed fetch panicked".to_string()))
        } else {
            // not-a-refusal: a seed's outcome for its asker's log (a book asks again), nobody is answered
            Err("the gatewayhub's REST budget refused the seed".to_string())
        };
        answer(result);
    })
}

#[derive(Default)]
struct Queue {
    trading: VecDeque<SeedJob>,
    other: VecDeque<SeedJob>,
    /// The engine is gone: the worker ends once the queue is empty.
    closed: bool,
}

/// The seed worker and its gates (the module doc). One per engine.
pub(super) struct DataClientBusSeeds {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    gates: Arc<Mutex<HashMap<&'static str, Option<RateGate>>>>,
    percent: u32,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// The seed budget of `venue`'s `market` pool per minute: `percent` of its weighted ceiling, `None` for a pool whose row
/// meters no weight.
#[must_use]
pub fn seed_budget_per_min(
    venue: &str,
    market: VenueRateLimitsMarket,
    percent: u32,
) -> Option<u64> {
    match rate_limits_for(venue, market).history {
        VenueRateLimitsHistory::Weighted { ceiling_per_min, .. } => {
            Some(ceiling_per_min * u64::from(percent) / 100)
        }
        VenueRateLimitsHistory::Unweighted { .. } | VenueRateLimitsHistory::NotPaged => None,
    }
}

/// The timed re-seed interval of a venue with `books` books whose seeds weigh `weight` on a pool allowing
/// `budget_per_min` for seeds: the row's interval, stretched so `books` seeds per interval stay inside the budget.
#[must_use]
pub fn reseed_interval_ms(
    row: Duration,
    books: usize,
    weight: u32,
    budget_per_min: Option<u64>,
) -> i64 {
    let row_ms = i64::try_from(row.as_millis()).unwrap_or(i64::MAX);
    match budget_per_min {
        Some(budget) if budget > 0 => {
            let budget = i64::try_from(budget).unwrap_or(i64::MAX);
            let bound =
                (books as i64).saturating_mul(i64::from(weight)).saturating_mul(60_000) / budget;
            row_ms.max(bound)
        }
        _ => row_ms,
    }
}

/// The book's phase on its re-seed grid: a stable hash (FNV-1a) of `venue` and `symbol`, modulo `interval_ms`, floored
/// to a multiple of `window_ms` (the row's `reseed_window`: the books of one window re-seed together, batched; `0`
/// floors nothing).
#[must_use]
pub fn reseed_phase_ms(venue: &str, symbol: &str, interval_ms: i64, window_ms: i64) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in venue.bytes().chain([0]).chain(symbol.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let phase = i64::try_from(hash % u64::try_from(interval_ms.max(1)).unwrap_or(1)).unwrap_or(0);
    if window_ms > 0 { phase - phase % window_ms } else { phase }
}

/// The book's next timed re-seed after `now_ms`: the next instant on its grid `phase_ms + k × interval_ms`.
#[must_use]
pub fn next_reseed_ms(now_ms: i64, phase_ms: i64, interval_ms: i64) -> i64 {
    let interval = interval_ms.max(1);
    let ahead = (phase_ms - now_ms).rem_euclid(interval);
    now_ms + if ahead == 0 { interval } else { ahead }
}

impl DataClientBusSeeds {
    /// A worker whose gates spend `percent` of each pool.
    pub fn new(percent: u32) -> Self {
        Self { queue: Arc::default(), gates: Arc::default(), percent, worker: Mutex::new(None) }
    }

    /// Queue `job`, starting the worker on the first.
    pub fn ask(&self, job: SeedJob) {
        {
            let (queue, wake) = &*self.queue;
            let mut queue = queue.lock().unwrap_or_else(PoisonError::into_inner);
            match job.priority {
                DataClientBusPriority::Trading => queue.trading.push_back(job),
                DataClientBusPriority::Other => queue.other.push_back(job),
            }
            wake.notify_one();
        }
        let mut worker = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if worker.is_none() {
            let (queue, gates, percent) =
                (Arc::clone(&self.queue), Arc::clone(&self.gates), self.percent);
            match std::thread::Builder::new()
                .name("gw-md-seed".into())
                .spawn(move || work(&queue, &gates, percent))
            {
                Ok(join) => *worker = Some(join),
                Err(e) => tracing::error!(
                    error = %e,
                    "market-data engine: the seed worker could not start; books stay unseeded"
                ),
            }
        }
    }

    /// End the worker: the queued seeds are dropped, and the worker ends after the one it runs (never joined: it may
    /// be waiting on its gate).
    pub fn close(&self) {
        let (queue, wake) = &*self.queue;
        let mut q = queue.lock().unwrap_or_else(PoisonError::into_inner);
        q.closed = true;
        q.trading.clear();
        q.other.clear();
        wake.notify_all();
        drop(q);
        drop(self.worker.lock().unwrap_or_else(PoisonError::into_inner).take());
    }
}

/// The worker's loop: the next job (trading first), its gate, its charge, its run (its fetch and answer).
fn work(
    queue: &(Mutex<Queue>, Condvar),
    gates: &Mutex<HashMap<&'static str, Option<RateGate>>>,
    percent: u32,
) {
    loop {
        let job = {
            let (lock, wake) = queue;
            let mut q = lock.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(job) = q.trading.pop_front().or_else(|| q.other.pop_front()) {
                    break job;
                }
                if q.closed {
                    return;
                }
                q = wake.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let gate = gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(job.cost.pool)
            .or_insert_with(|| {
                seed_budget_per_min(job.venue, job.cost.market, percent).map(|budget| {
                    RateGate::new(
                        usize::try_from(budget).unwrap_or(usize::MAX),
                        Duration::from_secs(60),
                    )
                })
            })
            .clone();
        if let Some(gate) = &gate {
            gate.proceed_cost_logged(job.venue, job.what, job.cost.weight as usize);
        }
        let weight = u64::from(job.cost.weight);
        (job.run)(crate::read_budget::charge(job.venue, &job.symbol, weight));
    }
}

#[cfg(test)]
#[path = "seed_tests.rs"]
mod seed_tests;
