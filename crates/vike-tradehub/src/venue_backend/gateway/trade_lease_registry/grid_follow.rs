//! **The grid follower** (decision 0337, the spec's §5.2): the core keeps its four grid numbers per symbol, and when
//! the datahub records a venue's new grid this node tells the core in ONE journaled `Command::AdmitSymbol`.
//!
//! * **What wakes it**: the datahub's push (`vike_market_stream::wire::StreamDown::GridMoved` on a strategy-lane feed,
//!   handed here by [`grid_moved`]), a lane session that opened again (a change recorded while the feed was away), and
//!   with no push every `vike_catalog::KEPT_LIST_REREAD` (the kept lists' own re-read, the belt).
//! * **What it reads**: each held symbol's kept row (`vike_catalog::kept_list_now`, then `kept_row_of`), compared with
//!   the row it last saw in the venue's units: an equal row costs nothing, so the belt asks the gatewayhub nothing. A
//!   symbol first seen is judged against the grid it holds (a start, an admission) and, where the two differ in the
//!   venue's units (okx's contracts against the engine's base units), its facts are read once to tell.
//! * **What it sends**, from the facts read again over the account's own lease (`TradeLeaseRegistry::reread`: the
//!   engine's view of the row, the same one the start and the door state), only when they differ from the held grid:
//!   the MOUNTED symbol's grid ALONE (`vike_execution::SymbolAdmission::mount_grid`, which the core applies to the
//!   mount's four numbers and an older build reads as the mounted no-op), a DECLARED leg's the same way (the core
//!   moves the leg's row and keeps it a declared one; the start stated it, `TradeLeaseRegistry::note_leg_grids`),
//!   and for an ADMITTED symbol the full
//!   `AdmitSymbol` refresh it already sends (decision 0174 item 4), now at once instead of on an order 600 s on.
//! * A read that fails is said by `reread` and changes nothing: the next pass asks again. So does a read that still
//!   states the held grid after the row moved (the gatewayhub's listing behind the datahub's row: an operator's refresh
//!   or the daily update wrote it, not the detector's own read), for at most [`GRID_CATCH_UP`].

use std::sync::Condvar;

use super::*;

/// How long a moved row whose facts still state the held grid is asked again at each pass: past the gatewayhub's
/// listing life (`vike_gatewayhub`'s `LISTING_TTL`, ten minutes), after which the row is taken as moving nothing.
pub(crate) const GRID_CATCH_UP: Duration = Duration::from_secs(15 * 60);

/// What the follower last saw of a held symbol's kept row (`TradeLeaseRegistry`'s `grid_seen`).
pub(super) struct GridSeen {
    /// The row's grid, in the venue's units.
    row: vike_model::SymbolProperties,
    /// Since when a newer row's facts still state the held grid ([`GRID_CATCH_UP`]).
    catching_up: Option<Instant>,
}

/// The venues a push named since the follower last looked, and its wake ([`grid_moved`], `wait_moved`).
static MOVED: Mutex<Vec<Venue>> = Mutex::new(Vec::new());
static MOVED_WAKE: Condvar = Condvar::new();

/// **The datahub said `venue`'s kept grid rows moved** (its push, or a lane session that opened again): the follower
/// reads that venue's held symbols at once, and the account watcher looks at once whether an account a missing grid
/// parked can start now (`ArmingBlock::NoGrid`). Cheap and non-blocking: it is called on a feed's reader thread.
pub(crate) fn grid_moved(venue: Venue) {
    let mut moved = MOVED.lock().unwrap_or_else(PoisonError::into_inner);
    if !moved.contains(&venue) {
        moved.push(venue);
    }
    drop(moved);
    MOVED_WAKE.notify_all();
    crate::account_follow::kick();
}

/// The venues pushed since the last call, waiting up to `wait` for one: `None` when none came (every held venue).
fn wait_moved(wait: Duration) -> Option<Vec<Venue>> {
    let moved = MOVED.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut moved, _) = MOVED_WAKE
        .wait_timeout_while(moved, wait, |moved| moved.is_empty())
        .unwrap_or_else(PoisonError::into_inner);
    (!moved.is_empty()).then(|| std::mem::take(&mut *moved))
}

impl TradeLeaseRegistry {
    /// **One pass of the follower over `venues`' held symbols** (`None`: every venue): the commands to send the core,
    /// each a journaled `AdmitSymbol` (the module doc).
    pub fn follow_grids(&self, venues: Option<&[Venue]>) -> Vec<Command> {
        let wanted = |venue: Venue| venues.is_none_or(|named| named.contains(&venue));
        // The mounted symbols, then the declared legs (`true`): each held on the grid its start stated.
        let mut mounts: Vec<(AccountRef, String, SymbolGrid, bool)> = self
            .own_grids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(key, _)| wanted(key.venue))
            .map(|(key, (symbol, grid))| (*key, symbol.clone(), grid.clone(), false))
            .collect();
        mounts.extend(
            self.leg_grids
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|((key, _), _)| wanted(key.venue))
                .map(|((key, leg), grid)| (*key, leg.clone(), grid.clone(), true)),
        );
        let admitted: Vec<(AccountRef, String)> = self
            .admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(key, _)| wanted(key.venue))
            .cloned()
            .collect();
        // Each venue's list looked at NOW, once: the push may have come before this process's minute re-read.
        let mut looked: HashSet<Venue> = HashSet::new();
        for venue in mounts.iter().map(|m| m.0.venue).chain(admitted.iter().map(|a| a.0.venue)) {
            if looked.insert(venue) {
                let _ = vike_catalog::kept_list_now(venue.word());
            }
        }
        let mut out = Vec::new();
        for (route_key, symbol, held, leg) in mounts {
            let Some(fresh) = self.moved_grid(route_key, &symbol, Some(&held)) else { continue };
            let grid = fresh.grid;
            if grid.tick_size.is_none() || grid.lot_size.is_none() {
                continue;
            }
            let what = if leg { "a declared leg" } else { "the mounted symbol" };
            tracing::info!(
                %route_key, %symbol, tick = ?grid.tick_size, lot = ?grid.lot_size,
                "the datahub recorded a new grid of {what}: the engine takes it now"
            );
            if leg {
                // Only a leg still held: an engine stopped meanwhile holds none.
                if let Some(held) = self
                    .leg_grids
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_mut(&(route_key, symbol.clone()))
                {
                    *held = grid.clone();
                }
            } else {
                self.own_grids
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(route_key, (symbol.clone(), grid.clone()));
            }
            out.push(Command::AdmitSymbol(Box::new(SymbolAdmission::mount_grid(
                route_key, symbol, grid,
            ))));
        }
        for (route_key, symbol) in admitted {
            let held = self
                .answers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&(route_key, symbol.clone()))
                .map(|(_, admission)| admission.grid.clone());
            let Some(fresh) = self.moved_grid(route_key, &symbol, held.as_ref()) else { continue };
            tracing::info!(
                %route_key, %symbol, tick = ?fresh.grid.tick_size, lot = ?fresh.grid.lot_size,
                "the datahub recorded a new grid of an admitted symbol: the engine is told at once"
            );
            out.push(Command::AdmitSymbol(Box::new(fresh)));
        }
        out
    }

    /// The facts of `symbol` read again when its kept row moved since it was last seen (or, first seen, when the row
    /// does not read as `held`) AND they state another grid than `held`; `None` otherwise (the module doc).
    fn moved_grid(
        &self,
        route_key: AccountRef,
        symbol: &str,
        held: Option<&SymbolGrid>,
    ) -> Option<SymbolAdmission> {
        let row = vike_catalog::kept_row_of(route_key.venue.word(), symbol)?;
        let key = (route_key, symbol.to_string());
        let moved = {
            let mut seen = self.grid_seen.lock().unwrap_or_else(PoisonError::into_inner);
            match seen.get_mut(&key) {
                Some(last) if last.row == row.properties => {
                    last.catching_up = None;
                    return None;
                }
                Some(_) => true,
                None if held.is_none_or(|h| *h == SymbolGrid::from_properties(&row.properties)) => {
                    seen.insert(key, GridSeen { row: row.properties, catching_up: None });
                    return None;
                }
                None => false,
            }
        };
        let fresh = self.reread(route_key, symbol)?;
        let mut seen = self.grid_seen.lock().unwrap_or_else(PoisonError::into_inner);
        if moved && held == Some(&fresh.grid) {
            // The facts still state the held grid: the gatewayhub's listing may be behind the datahub's row. The row
            // last seen stays, so the next pass asks again, until `GRID_CATCH_UP` has passed.
            if let Some(last) = seen.get_mut(&key) {
                let since = *last.catching_up.get_or_insert_with(Instant::now);
                if since.elapsed() < GRID_CATCH_UP {
                    return None;
                }
            }
        }
        seen.insert(key, GridSeen { row: row.properties, catching_up: None });
        (held != Some(&fresh.grid)).then_some(fresh)
    }

    /// **The follower, on a thread of its own** (`lease-grid-follow`) while this registry lives (it holds a `Weak`): a
    /// pass at each push ([`grid_moved`]) and every `vike_catalog::KEPT_LIST_REREAD` with none, each command handed to
    /// `send` (the core's lossless lane). It waits out the boot window, as the rate timer does.
    pub fn spawn_grid_follower(self: &Arc<Self>, mut send: impl FnMut(Command) + Send + 'static) {
        let weak = Arc::downgrade(self);
        let spawned =
            std::thread::Builder::new().name("lease-grid-follow".into()).spawn(move || {
                loop {
                    let moved = wait_moved(vike_catalog::KEPT_LIST_REREAD);
                    let Some(registry) = weak.upgrade() else { return };
                    if registry.boot_open() {
                        continue;
                    }
                    for command in registry.follow_grids(moved.as_deref()) {
                        send(command);
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the grid follower ({e}); a grid the datahub records reaches an admitted symbol at its \
                 next order past the refresh age, and the mounted symbol at its next start"
            );
        }
    }
}

#[cfg(test)]
#[path = "grid_follow_tests.rs"]
mod grid_follow_tests;
