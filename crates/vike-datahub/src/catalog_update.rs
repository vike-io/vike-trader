//! **The daily UPDATE of the kept instrument lists** (decision 0337, the owner's word of 2026-12-20): once a day, at
//! `config.catalog_update_at_utc` (03:10 UTC unset; `config.catalog_update_off` its kill switch), every venue the
//! catalog lane serves, polymarket included, is read whole and only its DIFFERENCES from the kept list are written.
//!
//! It is the one SCHEDULED writer of a kept list, and it writes nothing whole: each venue's listing is fetched through
//! `crate::server::catalog_outcome` (the operator's refresh's own gates, bucket and memo, the gatewayhub's providers:
//! decision 0164), prepared as a whole write would prepare it (the operator's own rows folded back as the refresh folds
//! them, read from the settings database, so a name a hand row lends survives the night; every row spelled), diffed against the kept list as every reader reads it (`vike_catalog::kept_list_diff`: a
//! changed row, a new one, a name the venue no longer lists) and handed to `crate::server::record_changes`, the
//! grid-change handler's own recording path: `update_rows` writes the differences beside the list, and a write is
//! pushed at once to the strategy lane's sessions of the venue (`GridMoved`, naming the moved rows' user names), as a
//! detected change is. It never calls the operator's whole refresh, and the kept-list module still starts no thread:
//! this module's is the job's (`no_timer_writes_a_kept_list` holds both).
//!
//! # What it never writes
//!
//! - **Nothing on a day with no difference**: no file, no stamp, no push, so no reader re-reads anything.
//! - **Nothing of a list shorter than half the kept one** ([`VenueUpdate::Short`]): a venue page that silently answered
//!   fewer rows would otherwise delist what it left out. Said at `warn`; the next day asks again.
//! - **Nothing of a list whose fetch failed** ([`VenueUpdate::Failed`]): the lane answers a whole listing or an error,
//!   so a page refused partway writes nothing for that venue. Said at `warn`; the other venues go on.
//! - **No delisted name from a TRUNCATED listing** (one at the catalog's instrument cap): what fell past the cap was not
//!   seen, so only its changed and new rows are written, and that is said at `warn`.
//! - **No list for a venue that keeps none** ([`VenueUpdate::NoList`]): a list's first write is the operator's refresh,
//!   and the venue is not asked.
//! - **No gridless row over a kept grid** (`crate::instrument_lists::with_kept_grids`, the operator's refresh's rule
//!   too): a listing row that states no tick or lot an order can stand on (IG's states none) keeps the grid the kept row
//!   holds: no price step is no fact. A kept grid the venue's own FACTS stated (recorded for a mount's start or by the
//!   grid watch: decision 0337) keeps every field it states whatever the listing says, the listing's disagreement
//!   noted once on the row.
//!
//! # One run
//!
//! The venues one after another, each at most one fetch (the memo may answer it, a fetch inside the catalog's TTL
//! costing no venue request), and ONE `info` line at its end. It reads no setting: the composition root hands it the
//! minute and the lane (`crates/vike-datahub/src/datahub_cli/lanes.rs`'s `start_catalog_update`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_catalog::{VenueInstrumentList, read_kept_list};
use vike_datahub_client::catalog::CatalogOutcome;
use vike_model::Venue;

use crate::catalog::CatalogLane;
use crate::instrument_lists::{
    RowsUpdate, operator_rows, split_operator_rows, with_kept_grids, with_operator_rows,
};

/// The longest the job sleeps before it reads the clock again, so a clock step moves a run by at most this.
const WAKE: Duration = Duration::from_secs(60);

/// Why the job is not armed: a time row the loader would have refused (the store changed under the boot).
pub const NOT_A_TIME: &str = "config.catalog_update_at_utc is not HH:MM";

/// **The minute of the UTC day the update runs at, from its two rows as booted**: `Ok(None)` when the kill switch is
/// on, the row's minute, else [`vike_config::config::DEFAULT_CATALOG_UPDATE_AT_UTC`]'s. `Err` is a time the loader
/// would have refused, which no stored row is.
///
/// # Errors
/// [`NOT_A_TIME`].
pub fn schedule_of_rows(
    at_utc: Option<&str>,
    off: Option<bool>,
) -> Result<Option<u32>, &'static str> {
    if off == Some(true) {
        return Ok(None);
    }
    let at = at_utc.unwrap_or(vike_config::config::DEFAULT_CATALOG_UPDATE_AT_UTC);
    vike_config::datahub_renew::parse_datahub_renew_at_utc(at).map(Some).ok_or(NOT_A_TIME)
}

/// What one venue's update did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VenueUpdate {
    /// The venue keeps no list here: it was not asked (its first list is the operator's refresh).
    NoList,
    /// The lane answered no listing (a held-session venue no account holds a session of): nothing written.
    NotListed,
    /// The listing differs from the kept list by nothing: nothing written.
    Unchanged,
    /// Differences were written (`crate::instrument_lists::update_rows`' answer).
    Written(RowsUpdate),
    /// The listing holds fewer than half the rows the kept list holds of the venue: refused, nothing written.
    Short { listed: usize, kept: usize },
    /// The fetch failed (a page refused partway, the bucket spent), the listing would store two names as one series, or
    /// a file could not be written: nothing written. The words are why.
    Failed(String),
}

/// What one run did, over every venue it asked.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UpdateTally {
    /// Venues whose listing was read and diffed.
    pub read: usize,
    /// Of those, the venues whose differences were written.
    pub written: usize,
    /// Venues refused (a short listing) or failed: nothing of theirs was written.
    pub refused: usize,
}

/// Where a written difference is pushed (the venue, the moved symbols, the stamp): the strategy lane's `grid_moved`.
pub type CatalogUpdatePush = Box<dyn Fn(Venue, &[String], i64) + Send>;

/// The job: the kept lists' folder, the catalog lane the operator's refresh fetches through, its minute, and the push
/// a written difference is handed to.
pub struct CatalogUpdate {
    /// `<project>/instruments`.
    pub dir: PathBuf,
    /// The settings directory whose database holds the operator's own rows (`None`: no store, the rows the list
    /// carries stand), read at each venue's update as the refresh reads it.
    pub settings_dir: Option<PathBuf>,
    pub lane: Arc<CatalogLane>,
    /// The minute of the UTC day a run starts at ([`schedule_of_rows`]).
    pub at_minute: u32,
    /// The strategy lane's `grid_moved` (the composition root's), the push a detected change takes too.
    pub push: CatalogUpdatePush,
}

impl CatalogUpdate {
    /// **One run**: every venue the lane serves, once each, and the summary line.
    pub fn run_once(&self) -> UpdateTally {
        let started = Instant::now();
        let mut tally = UpdateTally::default();
        for venue in self.lane.table().supported() {
            let update = self.update_venue(venue);
            match &update {
                VenueUpdate::NoList | VenueUpdate::NotListed => continue,
                VenueUpdate::Unchanged => {}
                VenueUpdate::Written(_) => tally.written += 1,
                VenueUpdate::Short { listed, kept } => {
                    tally.refused += 1;
                    tracing::warn!(
                        venue,
                        listed,
                        kept,
                        "vike-datahub catalog update: the venue listed {listed} instruments where {kept} are kept, \
                         fewer than half, so the listing is refused as suspect and nothing of it is written; the \
                         next day's update asks again (`vike-trader data catalog refresh --venue {venue}` writes it \
                         whole now)"
                    );
                    continue;
                }
                VenueUpdate::Failed(why) => {
                    tally.refused += 1;
                    tracing::warn!(
                        venue,
                        "vike-datahub catalog update: nothing of the venue's list is written: {why}; the next day's \
                         update asks again"
                    );
                    continue;
                }
            }
            tally.read += 1;
        }
        tracing::info!(
            read = tally.read,
            written = tally.written,
            refused = tally.refused,
            secs = started.elapsed().as_secs(),
            "vike-datahub catalog update: the daily run finished — {} lists read, {} with differences written, {} \
             refused",
            tally.read,
            tally.written,
            tally.refused
        );
        tally
    }

    /// **One venue's update**: its kept list read, its listing fetched and prepared, the differences written (the
    /// module doc).
    pub fn update_venue(&self, venue: &str) -> VenueUpdate {
        let Some(kept) = read_kept_list(&self.dir, venue) else { return VenueUpdate::NoList };
        let (instruments, truncated) = match crate::server::catalog_outcome(venue, Some(&self.lane))
        {
            Ok(CatalogOutcome::Listed { instruments, truncated, .. }) => (instruments, truncated),
            Ok(CatalogOutcome::NotArmed | CatalogOutcome::Refused(_)) => {
                return VenueUpdate::NotListed;
            }
            Err(why) => return VenueUpdate::Failed(why),
        };
        // The venue's own listing and the operator's rows it carries, judged apart: a hand row is no difference.
        let (listing, carried) = split_operator_rows(Some(kept.clone()));
        let held = listing.as_ref().map_or(0, |l| l.instruments.len());
        if instruments.len().saturating_mul(2) < held {
            return VenueUpdate::Short { listed: instruments.len(), kept: held };
        }
        let fetched = listing.map(|l| VenueInstrumentList { instruments, ..l });
        // The operator's rows as the refresh reads them, from the settings database: a fold takes back every name a
        // hand row lent and lends again only from the rows it is given, and the kept list carries no copy of a hand
        // row that only names a venue's row (the CI box, 2026-12-25: SPX500.CFD, NAS100.CFD and VIX.CFD unnamed).
        let carried =
            operator_rows(self.settings_dir.as_deref(), venue, &carried).unwrap_or(carried);
        let rows = with_operator_rows(fetched, venue, &carried).map(|l| l.instruments);
        let mut rows = vike_catalog::spelled(rows.unwrap_or_default());
        with_kept_grids(&mut rows, &kept.instruments);
        if let Some(why) = crate::instrument_lists::store_collision(venue, &rows) {
            return VenueUpdate::Failed(why);
        }
        let mut changes = vike_catalog::kept_list_diff(venue, &kept.instruments, &rows);
        if truncated && !changes.delisted.is_empty() {
            tracing::warn!(
                venue,
                unseen = changes.delisted.len(),
                "vike-datahub catalog update: the listing stopped at the catalog's instrument cap, so the kept rows \
                 it did not reach are not delisted; its changed and new rows are written"
            );
            changes.delisted.clear();
        }
        if changes.is_empty() {
            return VenueUpdate::Unchanged;
        }
        // The moved rows' user names, a delisted one's from the row it leaves; none named pushes every symbol.
        let symbols: Vec<String> = changes
            .rows
            .iter()
            .chain(kept.instruments.iter().filter(|row| changes.delisted.contains(&row.raw_symbol)))
            .filter_map(|row| vike_catalog::user_name_of_row(row).ok())
            .collect();
        match crate::server::record_changes(&self.dir, venue, changes, &symbols, &*self.push) {
            Ok(RowsUpdate::Unchanged) => VenueUpdate::Unchanged,
            Ok(done) => VenueUpdate::Written(done),
            Err(e) => VenueUpdate::Failed(e.to_string()),
        }
    }

    /// **One look at the clock**: at or past `next` the run, and the next run's time (the first minute of the job's
    /// after `now_ms`); before it, nothing and `next` again.
    fn step(&self, now_ms: i64, next: i64) -> i64 {
        if now_ms < next {
            return next;
        }
        self.run_once();
        crate::renew::next_run_after(now_ms, self.at_minute)
    }
}

/// **Start the job's thread**: it sleeps to its next minute, runs, and sleeps again, for the life of the process (the
/// first run is the first such minute AFTER the start: a restart after it waits for the next day).
///
/// # Errors
/// The thread did not start.
pub fn start(update: CatalogUpdate) -> std::io::Result<()> {
    std::thread::Builder::new().name("dh-catalog-update".into()).spawn(move || {
        let mut next = crate::renew::next_run_after(vike_model::now_ms(), update.at_minute);
        loop {
            next = update.step(vike_model::now_ms(), next);
            let wait = u64::try_from(next - vike_model::now_ms()).unwrap_or(0);
            std::thread::sleep(Duration::from_millis(wait).min(WAKE));
        }
    })?;
    Ok(())
}

#[path = "catalog_update_tests.rs"]
#[cfg(test)]
mod catalog_update_tests;
