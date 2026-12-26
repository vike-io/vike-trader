//! **A tariff's CPU UNITS** (the research-cloud plan's row 4.6, counted in units since decision 0330: 1 unit = 1
//! CPU-second of the research cloud's box, measured per job, `super::jobs::Job::units_now`): what a caller's tariff
//! leaves it to spend, counted per user and kept in the user's home, charged ONCE when a job ends.
//!
//! - **The table** is ONE settings row, `config.tariff_limits` (`vike_config::tariffs`), read at the daemon's start
//!   into `StudyDirs::tariffs`; its figures are the hosted server's row, never code. No row, an own install's answer,
//!   is no table.
//! - **A connection's tariff** is the one its caller holds ([`StudyDirs::with_tariff`]): the site's signed pass names
//!   it (the cloud plan's row 10.3). Every connection of an own install has NO quota. A connection is CLOSED rather
//!   than run unmetered when its tariff is no row of the table, or when the row still holds it in the runs form
//!   written before units (`vike_config::tariffs::TariffEntry::RunsForm`, logged once at the daemon's start). A metered
//!   job that nothing could count live or stop (no cgroup of its own, a run in this process) is refused by its id
//!   (`super::jobs`' `meter`), never run uncounted.
//! - **The count** is the user's LEDGER, [`UNITS_FILE`] beside its `runs/` (a sibling, as the marks are): the units
//!   left, kept by the tariff's ID (`vike_config::tariffs::Tariff::id`, its name unless the row gives one), so a
//!   renamed tariff that keeps its id keeps every ledger; credited each period from its anchor (`day`: 00:00 UTC, what
//!   was left replaced; `month`: monthly from the first job under the tariff, what was left carried over). A new file
//!   name at the switch to units: every user starts full, the ledger of runs (`quota.json`) is left unread.
//! - **Settled at the end, nothing reserved** ([`Quota::settle`]): a job takes `min(units, cap, left)` when it ends,
//!   under one lock for every ledger of the daemon, so the ledger never goes below zero. A submit is checked against
//!   the estimate (`super::estimate`) and what is left beside the user's RUNNING jobs, and a running job is stopped at
//!   its cap or the user's last unit (`super::jobs`'s 1-second watch). A job that ran nothing it is answerable for (an
//!   answer from a saved run, a cancel while it waited, a fault of the server) is charged nothing; a daemon restarted
//!   mid-run settles nothing (the box's loss, never the user's).
//! - **What is read**: `Request::Quota` answers the connection's user and its tariff's units left (`wire`), changing
//!   nothing.
//!
//! ⚠ The ledger is the daemon's own record, like the journal: its write asks no user-write guard
//! (`super::user_writes`), and a ledger that cannot be read or written is logged at `error` and the run goes on
//! (a broken ledger never stops a paying user's run; the run itself still asks the guard where it saves).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use vike_backtesthub_client::job::{QuotaPeriodWire, QuotaWire, TariffLeftWire};
use vike_config::tariffs::{QuotaPeriod, Tariff, TariffEntry};
use vike_model::MS_PER_DAY;
use vike_model::time::{add_calendar_months, floor_ms_to_utc_day};

use super::StudyDirs;

/// The ledger's file in a user's home, beside its `runs/`.
pub const UNITS_FILE: &str = "units.json";

/// One lock for every ledger of this daemon: a settle reads and writes a ledger whole.
static LEDGERS: Mutex<()> = Mutex::new(());

fn ledgers() -> MutexGuard<'static, ()> {
    LEDGERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A connection's tariff and its user's ledger ([`StudyDirs::with_tariff`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quota {
    /// The caller's tariff, its row of `config.tariff_limits`.
    pub tariff: Tariff,
    /// The user's ledger, [`UNITS_FILE`] in its home.
    pub ledger: PathBuf,
}

/// What a user has left of a tariff, as its home keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Ledger {
    /// The id of the tariff it counts for (`Tariff::id`, never its name, so a renamed tariff that keeps its id keeps
    /// the ledger): another id starts it afresh. Kept under the key `tariff`.
    #[serde(rename = "tariff")]
    tariff_id: String,
    /// The units left.
    left: u64,
    /// The instant the credits count from: 00:00 UTC of its first day (`day`), its first job (`month`).
    anchor_ms: i64,
    /// How many credits landed after the anchor's own.
    credits: i64,
}

impl Quota {
    /// **What is left at `now_ms`** (credited to now, nothing written), and when the next credit lands, unix ms.
    pub(crate) fn left(&self, now_ms: i64) -> (u64, i64) {
        let ledger = credited(read(&self.ledger), &self.tariff, now_ms);
        (ledger.left, next_credit_ms(self.tariff.period, &ledger))
    }

    /// **Settle a job that spent `units` at `now_ms`**: `min(units, cap, left)` is taken from the ledger, under the one
    /// lock, and written; the units charged. Never below zero.
    pub(crate) fn settle(&self, units: u64, now_ms: i64) -> u64 {
        let _held = ledgers();
        let mut ledger = credited(read(&self.ledger), &self.tariff, now_ms);
        let charged = units.min(self.tariff.cap).min(ledger.left);
        ledger.left -= charged;
        write(&self.ledger, &ledger);
        charged
    }

    /// What is left at `now_ms`, as the wire states it, `in_use` the units the user's running jobs spent so far;
    /// writes nothing.
    fn wire_left(&self, now_ms: i64, in_use: u64) -> TariffLeftWire {
        let (left, next_credit_ms) = self.left(now_ms);
        TariffLeftWire {
            name: self.tariff.name.clone(),
            units_left: left,
            units_per_credit: self.tariff.units,
            next_credit_ms,
            period: match self.tariff.period {
                QuotaPeriod::Day => QuotaPeriodWire::Day,
                QuotaPeriod::Month => QuotaPeriodWire::Month,
            },
            at_once: self.tariff.at_once,
            cap: self.tariff.cap,
            units_in_use: in_use,
        }
    }
}

/// `Request::Quota`'s answer: the connection's `user` and what its tariff leaves at `now_ms` (none: no quota), `in_use`
/// the units its running jobs spent so far (`super::jobs::Jobs::units_in_use`).
pub(crate) fn wire(study: &StudyDirs, user: &str, now_ms: i64, in_use: u64) -> QuotaWire {
    QuotaWire {
        user: user.to_string(),
        tariff: study.quota.as_ref().map(|quota| quota.wire_left(now_ms, in_use)),
    }
}

impl StudyDirs {
    /// **This connection's directories under the tariff `name` its caller holds** (the site's signed pass names it,
    /// the cloud plan's row 10.3): `None`, every connection of an own install, has no quota; a tariff of this daemon's
    /// table counts into the user's ledger, [`UNITS_FILE`] beside its runs.
    ///
    /// # Errors
    /// In words, the connection then closing rather than run unmetered: a tariff this daemon's table
    /// (`config.tariff_limits`) does not hold, or one it still holds in the runs form.
    pub fn with_tariff(self, name: Option<&str>) -> Result<StudyDirs, String> {
        let Some(name) = name else { return Ok(StudyDirs { quota: None, ..self }) };
        let tariff = match self.tariffs.iter().find(|entry| entry.name() == name) {
            None => {
                // not-a-refusal: only logged as the connection closes; the site's pass names only a tariff it sells
                return Err(format!("the tariff {name:?} is no row of config.tariff_limits here"));
            }
            Some(TariffEntry::RunsForm { .. }) => return Err(runs_form_words(name)),
            Some(TariffEntry::Units(tariff)) => tariff.clone(),
        };
        // Beside the runs folder the database is in (`users/<id>/runs/runs.db` → `users/<id>/units.json`).
        let ledger = self.runs_root.parent().unwrap_or(&self.runs_root).with_file_name(UNITS_FILE);
        Ok(StudyDirs { quota: Some(Quota { tariff, ledger }), ..self })
    }
}

/// What a connection under a tariff still written in the runs form is closed with, and the daemon logs at its start.
pub(crate) fn runs_form_words(name: &str) -> String {
    format!("config.tariff_limits still holds the runs form for `{name}`: rewrite it in units")
}

/// `ledger` (none: a first job) credited up to `now_ms` under `tariff`: a ledger of another tariff id starts afresh,
/// full; a renamed tariff that kept its id is the same tariff.
fn credited(ledger: Option<Ledger>, tariff: &Tariff, now_ms: i64) -> Ledger {
    let mut ledger = match ledger {
        Some(ledger) if ledger.tariff_id == tariff.id => ledger,
        _ => Ledger {
            tariff_id: tariff.id.clone(),
            left: tariff.units,
            anchor_ms: match tariff.period {
                QuotaPeriod::Day => floor_ms_to_utc_day(now_ms),
                // shortcut: monthly from the first job under the tariff; credit on the payment day once the site's
                // pass (row 10.3) carries it.
                QuotaPeriod::Month => now_ms,
            },
            credits: 0,
        },
    };
    while now_ms >= next_credit_ms(tariff.period, &ledger) {
        ledger.credits += 1;
        ledger.left = match tariff.period {
            QuotaPeriod::Day => tariff.units,
            QuotaPeriod::Month => ledger.left.saturating_add(tariff.units),
        };
    }
    ledger
}

/// When `ledger`'s next credit lands, unix milliseconds.
fn next_credit_ms(period: QuotaPeriod, ledger: &Ledger) -> i64 {
    match period {
        QuotaPeriod::Day => ledger.anchor_ms + (ledger.credits + 1) * MS_PER_DAY,
        QuotaPeriod::Month => add_calendar_months(ledger.anchor_ms, ledger.credits + 1),
    }
}

/// The ledger at `path`: none when there is none yet (a first job) or it cannot be read (logged).
fn read(path: &Path) -> Option<Ledger> {
    let read = vike_utility::atomic_file::read_if_present(path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            bytes.map(|b| serde_json::from_slice(&b)).transpose().map_err(|e| e.to_string())
        });
    read.inspect_err(|e| {
        tracing::error!(path = %path.display(), error = %e, "backtesthub: a units ledger does not read; it starts afresh");
    })
    .ok()
    .flatten()
}

/// Write `ledger` to `path` whole (a crash leaves the old one or the new one), its home made if it is not there yet.
fn write(path: &Path, ledger: &Ledger) {
    let bytes = serde_json::to_vec_pretty(ledger).unwrap_or_default();
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| vike_utility::atomic_file::write_atomic(path, &bytes));
    if let Err(e) = written {
        tracing::error!(path = %path.display(), error = %e, "backtesthub: a units ledger was not written; the run goes on");
    }
}

#[cfg(test)]
#[path = "quota_tests.rs"]
mod quota_tests;
