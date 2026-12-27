//! **A mount starts on the datahub's rows** (decision 0337's AUTO-FETCH, the owner's Q2 of 2026-12-20; for every venue
//! whose grid this daemon reads, the owner's «yes» of 2026-12-22 to "one rule for all venues"): the mounted symbol and
//! every declared leg the datahub's kept list holds no grid of (no row, or a row that states no tick or lot an order can
//! stand on) are read from the venue (the grid detector's own reads, `super::grid_watch`, ALL AT ONCE: one read per
//! whole lane and one per symbol the venue answers alone), handed to the datahub as differences (cause `Start`, on the
//! `grid_changes` class), and the start waits for the datahub's `GridRecorded` of every one of them under ONE
//! deadline, [`START_RECORD_WAIT`], before the adapter starts.
//!
//! * **Which venues** ([`starts_on_datahub_rows`]): the public-list venues the cells are lent for
//!   (`super::grid_cells::lent_venue`, read on their MAINNET list, which a demo account's start reads too), and the
//!   account-read venues (oanda, ig, fxcm, dukascopy, alpaca, ibkr), read through THE STARTING ACCOUNT's own facts
//!   (`super::grid_watch::account_reader`, handed to [`GridCells::grids_at_start_by`]): the venue's own published
//!   numbers, written over the kept row these venues' facts find the instrument by (its listing's or the operator's,
//!   decision 0290). Their engine is then told the datahub's rows alone ([`GridCells::kept_grids`]): the mounted
//!   symbol's, over the bridge's own read of it, and every leg's. dukascopy's facts need the list its sidecar states at
//!   its login, which only this start brings up, so before it they answer a currency pair quoted in USD (the ledger's
//!   money, `vike_model::DEFAULT_CURRENCY`) from its kept row's tick
//!   (`vike_dukascopy::instrument::any_symbol::kept_pair_facts`). ⚠ A metal, a CFD or a pair in another money is
//!   refused "not now" before that login, and that start is asked again WITHOUT END: only a started adapter logs in,
//!   and `data catalog refresh` answers "no session held" (the shortcut at `TradeLaneBridge::dukascopy_symbol_facts`).
//! * **Only a venue that did not answer refuses**, typed, in words naming the symbol, why (the door's refusal, carried)
//!   and the cure that works for the venue ([`cure_of`]: its catalog refresh where the datahub reads its list, else the
//!   operator's row): the read was refused (`VenueRefused`), could not be had now (`VenueNotNow`; a read the facts' own
//!   lookup budget turned away is asked again until the deadline), was not begun before the deadline (`NotReadInTime`),
//!   stated no tick or lot an order can stand on (`NoUsableGrid`), said the venue's live list lists no such symbol
//!   (`VenueNotListed`, in words saying a demo account trades on that list), or the venue answered nothing
//!   (`VenueSilent`); a symbol the datahub keeps no row of is refused (`NoKeptRow`): a row is never built from the facts, which state no
//!   base, quote or contract. A datahub that did not record the rows in time refuses the same way, in words that say so:
//!   the account never starts on a row the one store does not hold, and NEVER on another symbol's grid. A read this
//!   daemon's own REST read budget refused asked the venue nothing, and says so. A declared leg's refusal is the leg's
//!   (`RefusalGatewayhubGridStart::LegNoGrid`, carrying the refusal).
//! * **The block** (`RefusalGatewayhubGridStart::start_block`): a refusal that may pass on a later try (its outcome
//!   `NotNow`: not had now, not read in time, the budget, no answer, a datahub that did not record in time) blocks the
//!   account `vike_model::ArmingBlock::VenueUnreachable`, which the tradehub asks again on its backoff (the next try
//!   finds a row the datahub recorded meanwhile); a final one (the venue refused, no such symbol, no usable grid, no
//!   kept row, a datahub that recorded the change and still holds no grid) blocks it `vike_model::ArmingBlock::NoGrid`,
//!   asked again once the venue's kept list moves (the row landed).
//! * **A start never delists**: a venue that says it lists no such symbol refuses the start, and only the periodic pass
//!   hands a delisting over.
//! * **The differences stay handed over** when the start refuses, so a datahub that comes back records them and the
//!   next start finds the rows.
//! * A venue this table reads no grid of (its bridge keeps its own reads) is not asked: its start is today's.
//! * **A kept row of ibkr is read at the symbol's FIRST start too** ([`reads_kept_at_first_start`]): its stock facts
//!   write the market rule's BANDS into the row (`vike_ibkr::instrument::any_symbol`, "The grid"), so a row kept
//!   without them gets them at once, not at the next pass's start up to `super::grid_watch::GRID_WATCH_EVERY` later.
//!   On a thread of its own (`GridCells::read_at_first_start`): the start does not wait for it, and a failed read
//!   leaves the row to that pass.

use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{GridChangeCause, SymbolPropertiesRefusalCode};
use vike_marketdata::Symbol;
use vike_model::{ArmingBlock, SymbolProperties, Venue};
use vike_utility::errors::FailureOutcome;

use super::grid_cells::{GridCells, lent_venue};
use super::grid_watch::{GridReadFailed, VenueGridReader, start_slots_of};
use super::symbol_facts::LOOKUP_REFILL;
use crate::refusals::{NoteGatewayhubGridCure, RefusalGatewayhubGridStart};

/// The most a start waits for the datahub to record the rows it read for it, all of them under one deadline: under the
/// tradehub's own bound on the start (`config.gatewayhub_connect_wait_ms`, a minute by default), so the refusal is this
/// one's words, not a timeout.
// shortcut: a fixed wait; carry the tradehub's bound on `AdapterStart` if a box sets that row below it.
pub const START_RECORD_WAIT: Duration = Duration::from_secs(10);

/// How often the start looks whether the datahub recorded it.
const RECORD_POLL: Duration = Duration::from_millis(25);

/// **Whether a mount of `venue` starts on the datahub's rows** (the module doc): the lent public-list venues and the
/// account-read ones. Not ctrader, whose mounted symbol and legs are its session's own symbol map, read at its login
/// (`GridSource::InHand`; its grid reader is that running session, which the start opens).
#[must_use]
pub fn starts_on_datahub_rows(venue: Venue) -> bool {
    // shortcut: polymarket starts on its bridge's own read (the owner's standing rule: no polymarket trading until he
    // says); put it here when he opens it.
    lent_venue(venue) || reads_the_account(venue)
}

/// **Whether a start of `venue` reads its grids through the starting account's own facts** (the module doc): oanda, ig,
/// fxcm, dukascopy, alpaca and ibkr. An explicit list, so a venue the start reads no grid of (polymarket) is never given
/// a reader.
#[must_use]
pub fn reads_the_account(venue: Venue) -> bool {
    matches!(
        venue,
        Venue::Oanda | Venue::Ig | Venue::Fxcm | Venue::Dukascopy | Venue::Alpaca | Venue::Ibkr
    )
}

/// **Whether a start of `venue` reads the kept rows it trusts at once, once a process** (the module doc): ibkr, whose
/// facts write a stock's price bands into the row.
#[must_use]
pub fn reads_kept_at_first_start(venue: Venue) -> bool {
    venue == Venue::Ibkr
}

/// **The cure a refusal of `venue` names**: its catalog refresh where the datahub reads the venue's list
/// (`vike_catalog::CatalogAvailability::is_served`), else the operator's row (alpaca, ibkr: decision 0290's O-10).
#[must_use]
pub fn cure_of(venue: Venue) -> NoteGatewayhubGridCure {
    if vike_catalog::catalog_availability(venue.word()).is_served() {
        NoteGatewayhubGridCure::CatalogRefresh { venue }
    } else {
        NoteGatewayhubGridCure::OperatorRow { venue }
    }
}

/// The refusal of a symbol the datahub recorded and still holds no grid of.
fn no_row(venue: Venue, symbol: &str) -> RefusalGatewayhubGridStart {
    RefusalGatewayhubGridStart::RecordedNoRow {
        symbol: Symbol::new(symbol),
        venue,
        cure: cure_of(venue),
    }
}

/// `refusal` of `symbol`, the leg's own when it is not the `mount`.
fn of_symbol(
    mount: &str,
    symbol: &str,
    refusal: RefusalGatewayhubGridStart,
) -> RefusalGatewayhubGridStart {
    if symbol == mount {
        refusal
    } else {
        RefusalGatewayhubGridStart::LegNoGrid {
            leg: Symbol::new(symbol),
            refusal: Box::new(refusal),
        }
    }
}

impl RefusalGatewayhubGridStart {
    /// The block a start refused with this puts the account under (the module doc): `ArmingBlock::VenueUnreachable`
    /// when the refusal's outcome (a leg's, its own refusal's) is `NotNow`, which the tradehub asks again on its
    /// backoff; else `ArmingBlock::NoGrid`.
    #[must_use]
    pub fn start_block(&self) -> ArmingBlock {
        if let Self::LegNoGrid { refusal, .. } = self {
            return refusal.start_block();
        }
        if self.id().failure_outcome() == FailureOutcome::NotNow {
            ArmingBlock::VenueUnreachable
        } else {
            ArmingBlock::NoGrid
        }
    }
}

impl GridCells {
    /// [`Self::grids_at_start_by`] through the reader installed for `venue`.
    ///
    /// # Errors
    /// As [`Self::grids_at_start_by`].
    pub fn grids_at_start(
        &self,
        venue: Venue,
        mount: &str,
        legs: &[&str],
        wait: Duration,
    ) -> Result<(), RefusalGatewayhubGridStart> {
        self.grids_at_start_by(None, venue, mount, legs, wait)
    }

    /// **Whether a mount of `mount` with the declared `legs` on `venue` may start on the datahub's rows** (the module
    /// doc), each missing one read through `reader` (the starting account's own; `None`: the one installed for
    /// `venue`): `Ok` when the kept list holds a grid of every one, when the venue's reads of the missing ones were all
    /// recorded within `wait`, or when there is no reader of `venue`.
    ///
    /// # Errors
    /// The first refusal: the read budget refused a read, the venue did not answer (refused, not now, not read in time,
    /// no such symbol, no usable grid, nothing), the datahub keeps no row of it, or the datahub did not record it; a
    /// leg's as
    /// `RefusalGatewayhubGridStart::LegNoGrid`.
    pub(super) fn grids_at_start_by(
        &self,
        reader: Option<VenueGridReader>,
        venue: Venue,
        mount: &str,
        legs: &[&str],
        wait: Duration,
    ) -> Result<(), RefusalGatewayhubGridStart> {
        let Some(reader) = reader.or_else(|| self.reader_of(venue)) else {
            return Ok(());
        };
        let deadline = Instant::now() + wait;
        let missing: Vec<&str> = std::iter::once(mount)
            .chain(legs.iter().copied())
            .filter(|symbol| self.kept_grid(venue, symbol).is_none())
            .collect();
        // What the start trusts unread is read at the next pass's start (the owner's every four hours per traded symbol).
        let trusted: Vec<&str> = std::iter::once(mount)
            .chain(legs.iter().copied())
            .filter(|symbol| !missing.contains(symbol))
            .collect();
        self.read_first(venue, &trusted);
        let cure = cure_of(venue);
        let failed = self.start_reads(&reader, venue, &missing, deadline).map_err(|symbol| {
            let budget = RefusalGatewayhubGridStart::BudgetRefused {
                symbol: Symbol::new(&symbol),
                venue,
                cure: cure.clone(),
            };
            of_symbol(mount, &symbol, budget)
        })?;
        let unanswered = missing.iter().find(|symbol| {
            !self.waits_for_the_datahub(venue, symbol) && self.kept_grid(venue, symbol).is_none()
        });
        if let Some(&symbol) = unanswered {
            let named = Symbol::new(symbol);
            let refusal = match failed.iter().find(|(s, _)| s == symbol).map(|(_, why)| why) {
                Some(Some(GridReadFailed::Refused(why))) if why.code.is_transient() => {
                    RefusalGatewayhubGridStart::VenueNotNow {
                        symbol: named,
                        venue,
                        why: why.carried(),
                        cure,
                    }
                }
                Some(Some(GridReadFailed::Refused(why))) => {
                    RefusalGatewayhubGridStart::VenueRefused {
                        symbol: named,
                        venue,
                        why: why.carried(),
                        cure,
                    }
                }
                Some(Some(GridReadFailed::NoUsableGrid)) => {
                    RefusalGatewayhubGridStart::NoUsableGrid { symbol: named, venue, cure }
                }
                Some(Some(GridReadFailed::NotListed)) => {
                    RefusalGatewayhubGridStart::VenueNotListed { symbol: named, venue, cure }
                }
                Some(None) => RefusalGatewayhubGridStart::NotReadInTime {
                    symbol: named,
                    venue,
                    secs: wait.as_secs(),
                    cure,
                },
                // The read answered a grid alone and the datahub keeps no row to write it over.
                None if self.kept_row(venue, symbol, None).is_none() => {
                    RefusalGatewayhubGridStart::NoKeptRow { symbol: named, venue, cure }
                }
                None => RefusalGatewayhubGridStart::VenueSilent { symbol: named, venue, cure },
            };
            return Err(of_symbol(mount, symbol, refusal));
        }
        // A read that ended at the deadline gets one look at the datahub's record before the start refuses.
        let record_deadline = deadline.max(Instant::now() + RECORD_POLL);
        while let Some(&symbol) =
            missing.iter().find(|symbol| self.waits_for_the_datahub(venue, symbol))
        {
            if Instant::now() >= record_deadline {
                let late = RefusalGatewayhubGridStart::NotRecorded {
                    symbol: Symbol::new(symbol),
                    venue,
                    secs: wait.as_secs(),
                    cure,
                };
                return Err(of_symbol(mount, symbol, late));
            }
            std::thread::sleep(RECORD_POLL);
        }
        match missing.iter().find(|symbol| self.kept_grid(venue, symbol).is_none()) {
            Some(&symbol) => Err(of_symbol(mount, symbol, no_row(venue, symbol))),
            None => Ok(()),
        }
    }

    /// **The engine's grids of a mount whose start [`Self::grids_at_start`] let through**: the mounted symbol's and each
    /// leg's, from the datahub's row ([`Self::kept_grid`]), so the core is told no grid the one store does not hold.
    ///
    /// # Errors
    /// A symbol the datahub holds no grid of now (a refresh dropped its row since): `RecordedNoRow`, a leg's as the
    /// leg's.
    pub fn kept_grids(
        &self,
        venue: Venue,
        mount: &str,
        legs: &[&str],
    ) -> Result<(SymbolProperties, Vec<(String, SymbolProperties)>), RefusalGatewayhubGridStart>
    {
        let grid = |symbol: &str| {
            self.kept_grid(venue, symbol)
                .ok_or_else(|| of_symbol(mount, symbol, no_row(venue, symbol)))
        };
        let mounted = grid(mount)?;
        let legs = legs
            .iter()
            .map(|leg| grid(leg).map(|g| ((*leg).to_string(), g)))
            .collect::<Result<_, _>>()?;
        Ok((mounted, legs))
    }

    /// **The start's reads of `symbols` through `reader`, all at once** (one budget token a read): each symbol's
    /// failure, `None` for one the window ended before it was asked. A read the facts' own lookup budget turned away
    /// (`Busy`: the venue was not asked) is asked again every `LOOKUP_REFILL` while that still ends before `deadline`,
    /// spending no second token (the first one bought a read the venue never got).
    /// `Err` names the symbol whose read this daemon's REST read budget refused.
    // shortcut: a read already begun runs to its own bound (IG's `vike_ig::FACTS_LOOKUP_WAIT`) past `deadline`, and is
    // never cancelled; it converges, because the start is asked again on the tradehub's backoff and the rows read so
    // far stay recorded, so the next try reads only what is left; carry the deadline into `GridReadOf` if a venue's
    // bound must give way to the start's.
    fn start_reads(
        &self,
        reader: &VenueGridReader,
        venue: Venue,
        symbols: &[&str],
        deadline: Instant,
    ) -> Result<Vec<(String, Option<GridReadFailed>)>, String> {
        let mut asked: Vec<String> = symbols.iter().map(|s| (*s).to_string()).collect();
        let (mut failed, mut spend) = (Vec::new(), true);
        while !asked.is_empty() {
            let names: Vec<&str> = asked.iter().map(String::as_str).collect();
            let mut busy = Vec::new();
            for slot in start_slots_of(reader, venue, &names) {
                if Instant::now() >= deadline {
                    failed.extend(slot.symbols.into_iter().map(|symbol| (symbol, None)));
                    continue;
                }
                let Some(failures) =
                    self.read_slot_by(Some(reader), &slot, GridChangeCause::Start, spend)
                else {
                    return Err(slot.symbols.first().cloned().unwrap_or_default());
                };
                for (symbol, why) in failures {
                    let turned_away = matches!(
                        &why,
                        GridReadFailed::Refused(r) if r.code == SymbolPropertiesRefusalCode::Busy
                    );
                    if turned_away && Instant::now() + LOOKUP_REFILL < deadline {
                        busy.push(symbol);
                    } else {
                        failed.push((symbol, Some(why)));
                    }
                }
            }
            if !busy.is_empty() {
                std::thread::sleep(LOOKUP_REFILL);
            }
            (asked, spend) = (busy, false);
        }
        Ok(failed)
    }

    /// Whether a difference of `symbol` waits for the datahub's record.
    fn waits_for_the_datahub(&self, venue: Venue, symbol: &str) -> bool {
        self.unrecorded(0)
            .iter()
            .any(|(_, change)| change.venue == venue && change.symbol == symbol)
    }
}

#[cfg(test)]
#[path = "grid_start_tests.rs"]
mod grid_start_tests;
