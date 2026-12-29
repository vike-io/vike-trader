//! **The `grid_changes` class, the datahub's half** (decision 0337: W3, "a detected change"): the gatewayhub's grid
//! detector hands this daemon every DIFFERENCE it saw between a venue's grid and the kept row, this daemon writes it
//! (`crate::instrument_lists::update_rows`, the differences beside the list, never the list whole) and answers each one
//! it recorded with a `GridRecorded`, which ends the symbol's SUPERSEDED window at the gatewayhub. Then it PUSHES the
//! move to its tradehub followers (`crate::strat::StrategyLane::grid_moved`, a `GridMoved` frame on every strategy-lane
//! session of the venue). The wire is `vike_gatewayhub_client::proto`'s (`proto/grid.rs`'s module doc).
//!
//! * **One held connection** ([`start_grid_changes`]): a thread (`dh-grid-changes`) dials the gatewayhub on the
//!   datahub's Read key and opens the class (`GatewayClient::open_grid_changes`), dialling again
//!   [`GRID_CHANGES_REDIAL`] after it ends. The gatewayhub sends every unrecorded difference again on each new stream,
//!   so a datahub that was down (or restarted mid-write) loses none: an ack is written only after the file is.
//! * **Validated, then diffed** ([`record_grid_change`]): a listed row with no usable tick or lot is REFUSED (not acked,
//!   said once per symbol per stream); a difference the kept row already holds as the facts' (an earlier record wrote
//!   it) is acked with nothing written and nothing pushed. Every row it writes is marked the venue's facts
//!   (`vike_model::Instrument::grid_from_facts`, so the daily update never writes a listing's value over it; a row that
//!   already holds the grid as listed is written once, for the mark). A grid-only difference is written over the kept row;
//!   a symbol the list holds no row of is written from the row the change carries (a mount's auto-fetch, cause
//!   `Start`), and refused without one; a delisted one takes the kept row's name off the list.
//! * **ONE recording path** ([`record_changes`]): a detected change and the daily update (`crate::catalog_update`)
//!   both write through it, so a row either one writes is pushed the same way, the moment it is written.
//! * **The operator's refresh pushes too** ([`moved_by_refresh`]: W1 writes a list whole, so every symbol of each
//!   venue it refreshed moved).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use vike_catalog::KeptListChanges;
use vike_datahub_client::proto::Response;
use vike_gatewayhub_client::client::{GatewayClient, GatewayLink};
use vike_gatewayhub_client::proto::{GridChange, GridChangesDown, GridRecorded, GridStatus};
use vike_hub_protocol::auth::Scope;
use vike_model::Venue;

use crate::instrument_lists::RowsUpdate;
use crate::strat::StrategyLane;

/// How long the holder waits before it dials the gatewayhub again after the class ended; doubled after each dial that
/// would not open it, up to [`GRID_CHANGES_REDIAL_MAX`] (a gatewayhub that is down, or serves no such class).
pub const GRID_CHANGES_REDIAL: Duration = Duration::from_secs(5);

/// The longest wait between two dials that would not open the class.
pub const GRID_CHANGES_REDIAL_MAX: Duration = Duration::from_secs(60);

/// **Write `changes` of `venue` beside its kept list and push the move** (decision 0337's "each write": the
/// differences, their stamp, then the push): the ONE recording path of a detected change and of the daily update. A
/// write that moved anything is handed to `push` (the strategy lane's `grid_moved`) naming `symbols` (empty: every
/// symbol), stamped after the write; an unchanged answer pushes nothing.
///
/// # Errors
/// `update_rows`' (a file could not be written): nothing is pushed.
pub(crate) fn record_changes(
    dir: &Path,
    venue: &str,
    changes: KeptListChanges,
    symbols: &[String],
    push: &dyn Fn(Venue, &[String], i64),
) -> std::io::Result<RowsUpdate> {
    let done = crate::instrument_lists::update_rows(dir, venue, changes)?;
    if done != RowsUpdate::Unchanged
        && let Some(typed) = Venue::from_word(venue)
    {
        push(typed, symbols, vike_model::now_ms());
    }
    Ok(done)
}

/// **Record one difference the gatewayhub detected** in the kept list under `dir` ([`record_changes`], a write
/// pushed to `push`): `Ok(true)` when this wrote it, `Ok(false)` when the list already held it (acked all the same),
/// `Err` (in words, NOT acked) when it cannot be written: a listed row with no usable tick or lot, a symbol the list
/// holds no row of and the change carries none, or a file that could not be written.
///
/// # Errors
/// See above.
pub fn record_grid_change(
    dir: &Path,
    change: &GridChange,
    push: &dyn Fn(Venue, &[String], i64),
) -> Result<bool, String> {
    let venue = change.venue.word();
    let list = vike_catalog::read_kept_list(dir, venue);
    let rows = list.as_ref().map_or(&[][..], |l| l.instruments.as_slice());
    let raw = change.row.as_ref().map(|row| row.raw_symbol.as_str());
    let kept = vike_catalog::kept_row_of_user_name(rows, venue, &change.symbol)
        .ok()
        .or_else(|| {
            let raw = raw?;
            rows.iter().find(|row| row.venue == change.venue && row.raw_symbol == raw)
        })
        .cloned();
    let changes = match change.status {
        GridStatus::Delisted => match kept {
            Some(kept) => KeptListChanges { delisted: vec![kept.raw_symbol], ..Default::default() },
            None => return Ok(false),
        },
        GridStatus::Listed => {
            let grid = change.properties;
            if !(usable(grid.tick_size) && usable(grid.step_size)) {
                // not-a-refusal: the gatewayhub's detector refuses such a grid before it hands it over, so this is a
                // peer's bug for the log, never answered to a person
                return Err(format!(
                    "{venue} {}: the venue's grid states no usable tick ({}) or lot ({}), so it is not written",
                    change.symbol, grid.tick_size, grid.step_size
                ));
            }
            let contract_type = change.row.as_ref().map(|row| row.contract_type.clone());
            let row = match (kept, &change.row) {
                (Some(mut kept), _) => {
                    let same_contract =
                        contract_type.as_ref().is_none_or(|c| *c == kept.contract_type);
                    // A grid the kept row holds as listed is marked as the facts' once, so the daily update keeps it.
                    if kept.properties == grid && same_contract && kept.grid_from_facts {
                        return Ok(false);
                    }
                    kept.properties = grid;
                    kept.grid_from_facts = true;
                    if let Some(contract_type) = contract_type {
                        kept.contract_type = contract_type;
                    }
                    kept
                }
                (None, Some(given)) if given.venue == change.venue => {
                    let mut row = given.clone();
                    row.properties = grid;
                    row.grid_from_facts = true;
                    row
                }
                (None, _) => {
                    // not-a-refusal: the detector hands a symbol with no kept row over only with its venue's row, so
                    // this is a peer's bug for the log, never answered to a person
                    return Err(format!(
                        "{venue} {}: the kept list holds no row of the symbol and the change carries none of this \
                         venue to write",
                        change.symbol
                    ));
                }
            };
            KeptListChanges { rows: vec![row], ..Default::default() }
        }
    };
    record_changes(dir, venue, changes, std::slice::from_ref(&change.symbol), push)
        .map(|done| done != RowsUpdate::Unchanged)
        // The file's own error; the follow's line names the venue and the symbol.
        .map_err(|e| e.to_string())
}

/// **Follow one opened stream** until it ends: each difference recorded ([`record_grid_change`]), acked by `ack`, and
/// a written one handed to `push` (the venue, the symbols, the stamp: the strategy lane's push). `read` is the
/// stream's next frame. A refusal is said once per symbol of this stream and not acked, so the gatewayhub keeps the
/// symbol superseded and sends it again on the next stream.
pub fn follow_grid_changes(
    dir: &Path,
    mut read: impl FnMut() -> std::io::Result<GridChangesDown>,
    mut ack: impl FnMut(GridRecorded) -> std::io::Result<()>,
    push: &dyn Fn(Venue, &[String], i64),
) {
    let mut refused: HashSet<(Venue, String)> = HashSet::new();
    loop {
        let change = match read() {
            Ok(GridChangesDown::Heartbeat) => continue,
            Ok(GridChangesDown::Change(change)) => change,
            Err(e) => {
                tracing::info!(error = %e, "vike-datahub grid changes: the stream ended");
                return;
            }
        };
        match record_grid_change(dir, &change, push) {
            Ok(written) => {
                let stamp = vike_model::now_ms();
                tracing::info!(
                    venue = %change.venue,
                    symbol = %change.symbol,
                    cause = ?change.cause,
                    status = ?change.status,
                    written,
                    "vike-datahub grid changes: the venue's grid is recorded in the kept list"
                );
                let recorded =
                    GridRecorded { venue: change.venue, symbol: change.symbol.clone(), stamp };
                if let Err(e) = ack(recorded) {
                    tracing::info!(error = %e, "vike-datahub grid changes: the ack could not be written");
                    return;
                }
            }
            Err(why) => {
                if refused.insert((change.venue, change.symbol.clone())) {
                    tracing::warn!(
                        venue = %change.venue,
                        symbol = %change.symbol,
                        error = %why,
                        "vike-datahub grid changes: a difference is NOT recorded, so the gatewayhub keeps the symbol \
                         superseded (only an order on the venue's new grid is signed)"
                    );
                }
            }
        }
    }
}

/// **The operator's refresh wrote each refreshed venue's list WHOLE** (W1): every symbol of it moved, pushed to the
/// strategy lane's sessions of the venue.
pub(crate) fn moved_by_refresh(lane: Option<&StrategyLane>, answer: &Response) {
    let (Some(lane), Response::InstrumentListsRefreshed(refreshed)) = (lane, answer) else {
        return;
    };
    let stamp = vike_model::now_ms();
    for venue in refreshed.iter().filter(|r| r.outcome.is_ok()) {
        if let Some(typed) = Venue::from_word(&venue.venue) {
            lane.grid_moved(typed, &[], stamp);
        }
    }
}

/// **Hold the `grid_changes` class open** on a thread of its own (`dh-grid-changes`): the kept lists under `dir` are
/// written, and each move pushed to `lane`'s sessions. A gatewayhub that is down, or does not serve the class (no
/// trade lane, an older build), is dialled again, the wait doubling up to [`GRID_CHANGES_REDIAL_MAX`], said once per
/// cause.
///
/// # Errors
/// The thread could not start.
pub fn start_grid_changes(
    link: GatewayLink,
    dir: PathBuf,
    lane: Option<Arc<StrategyLane>>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("dh-grid-changes".into())
        .spawn(move || {
            let push = |venue: Venue, symbols: &[String], stamp: i64| {
                if let Some(lane) = &lane {
                    lane.grid_moved(venue, symbols, stamp);
                }
            };
            let mut said: Option<String> = None;
            let mut ladder = vike_venues::reconnect::ReconnectBackoff::new(
                GRID_CHANGES_REDIAL,
                GRID_CHANGES_REDIAL_MAX,
            );
            loop {
                let wait = match GatewayClient::connect(&link, Scope::Read)
                    .and_then(GatewayClient::open_grid_changes)
                {
                    Ok(mut stream) => {
                        said = None;
                        ladder.reset();
                        tracing::info!(
                            "vike-datahub grid changes: holding the gatewayhub's grid differences (decision 0337)"
                        );
                        let stream = std::cell::RefCell::new(&mut stream);
                        follow_grid_changes(
                            &dir,
                            || stream.borrow_mut().read(),
                            |recorded| stream.borrow_mut().recorded(recorded),
                            &push,
                        );
                        GRID_CHANGES_REDIAL
                    }
                    Err(e) => {
                        let why = e.to_string();
                        if said.as_deref() != Some(why.as_str()) {
                            tracing::warn!(
                                error = %why,
                                "vike-datahub grid changes: the gatewayhub's grid differences cannot be held now, so \
                                 none is recorded until it answers (dialled again, every {}s at most)",
                                GRID_CHANGES_REDIAL_MAX.as_secs()
                            );
                            said = Some(why);
                        }
                        ladder.failed()
                    }
                };
                std::thread::sleep(wait);
            }
        })
        .map(|_| ())
}

/// Whether a tick or lot is one an order can stand on.
fn usable(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

#[cfg(test)]
#[path = "grid_changes_tests.rs"]
mod grid_changes_tests;
