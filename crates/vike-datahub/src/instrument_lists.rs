//! **The venues' KEPT instrument lists**: one `<venue>.msgpack` per venue under `<project>/instruments`
//! (`vike_paths::state_path::PROJECT_INSTRUMENTS_DIR`), each a `vike_catalog::VenueInstrumentList` in numbers, and its
//! `<venue>.json` in words beside it for a person to read (`crates/vike-catalog/src/kept_list.rs`'s module doc;
//! [`write_list`], [`number_kept_lists`]).
//! This daemon is their ONLY writer (the owner's ruling of 2026-11-12; `docs/decisions/0062`'s amendment). It writes a
//! list WHOLE only when the operator asks, and beside it only DIFFERENCES (decision 0337, which amends the ruling of
//! 2026-11-16 that no timer writes a list; this module starts no thread):
//!
//! * **refresh** — `Request::RefreshInstrumentLists` ([`refresh_instrument_lists_verb`]), one venue or every venue the
//!   catalog lane serves: `vike-trader data catalog refresh [--venue V]` and the Data Manager's Refresh send it. A list a
//!   broker's login hands the gatewayhub (dukascopy's, oanda's, ctrader's) is held there in memory and reaches this
//!   folder only through a refresh; nothing is written at a login.
//! * **differences** — [`update_rows`]: the rows that changed or are new and the names the venue no longer lists, written
//!   as `<venue>.changes.msgpack` beside the list (`vike_catalog::KeptListChanges`, folded over it by every reader), by
//!   the daily update's diff (`crate::catalog_update`, the one scheduled caller, whose thread is its own) and by a change
//!   the gatewayhub detected; never a whole list, but past [`MAX_CHANGED_ROWS`]
//!   (one whole write of the rows already held, no venue asked) and for a venue that had no list yet.
//! * **naming a list an older build wrote** — ONCE, at this daemon's start, before it listens ([`name_older_kept_lists`],
//!   the owner's "make it smart" of 2026-11-17): a file with a row that stores no name is copied aside and written
//!   named; a file whose rows store their names is never rewritten.
//! * **numbering a list written in words** — ONCE, at this daemon's start, as the naming's first step
//!   ([`number_kept_lists`]): the msgpack of each JSON file newer than it is written from it, and the JSON file is left
//!   as it is.
//!
//! Every row it writes carries its decision 0290 USER name (or why the grammar names it not), spelled ONCE at that
//! write and read by everyone after (the owner's ruling «Б» of 2026-11-16, simplified the same day: [`write_list`],
//! over `vike_catalog::spelled`); a naming the venue's catalog stated on a row is kept as stated. The wire name is the
//! row's own fields and the store name the store's rule over the user name, so neither is written. A refresh and an
//! operator's row (`vike-trader data instruments add`) both write through it.
//!
//! A refresh fetches through `crate::server::catalog_outcome`, the `VenueCatalog` verb's own gates, bucket and memo,
//! and so through the gatewayhub (decision 0164: this daemon opens no venue connection). Clients read the lists with
//! `Request::InstrumentLists` ([`instrument_lists_verb`]), which also carries the operator's own credentialed lists from
//! the settings database; a backtesthub reads the rows and splits of the venues a run reads with
//! `Request::KeptRowsOfVenues` ([`kept_rows_verb`]: msgpack, and a stamp per venue it answers "unchanged" to).
//!
//! # The fold, and why it never loses a list
//!
//! [`fold`] is `merge_refresh`'s rule on the server: a listing REPLACES the kept list; a failure, or an EMPTY answer
//! over a list that held instruments, KEEPS it and records why in `last_error`; a routine refusal (`NotArmed`, a
//! venue the lane does not serve) changes nothing at all. Each file is written whole through
//! `vike_utility::atomic_file::write_atomic` (a temp file beside it, then a rename that also replaces an existing file on
//! Windows), and refreshes are serialized by one lock, so two refreshes never interleave a read and a write.
//!
//! # The parsed lists ([`PARSED`])
//!
//! Every backtest run asks for every list (~14 MB of JSON on the CI box), so [`instrument_lists_verb`] answers from the lists
//! as last parsed, and its answer is still what a fresh read of the files answers: [`write_list`], the files' one writer
//! (a refresh, the operator's rows, the start's naming all write through it), drops its venue's parsed list; a file whose
//! length or modification time changed since (an operator's hand edit of the file that answers,
//! `vike_catalog::kept_file_stamp`; one of the JSON beside a msgpack counts at the next start, [`number_kept_lists`])
//! is read again at the next ask. No timer reads a list again (the owner's yes of 2026-12-29): a hand edit that keeps
//! both (a same-length file put back with its old time, `touch -r`, `cp -p`, `rsync -t`) is answered only by a fresh
//! datahub, after a restart. The two readers of one venue's rows per ask
//! (`SeriesGaps`' trading calendar and `StrategySymbolFacts`' kept row) read them the same way
//! ([`parsed_kept_list`]); every other reader of the files reads them as before.
//!
//! The route answers both reads in msgpack (`FEATURE_WIRE_MSGPACK`) with [`instrument_lists_msgpack`]: each venue's ROWS
//! written as msgpack ONCE per parse, beside it (the bytes [`kept_rows_verb`] answers too: ONE spelling of the kept rows,
//! one cache), and put into the reply as those bytes, so an ask neither copies a list nor writes one again (the CI box,
//! binance: 2,211 rows, 0.95 MB of JSON, 6.6 ms of a run's ask before). The operator's lists and the share splits are
//! read and written at every ask (the splits only where an asked venue can list a share: [`stock_splits`]), so a split
//! or an operator's list is answered at once; an operator's ROW is in the kept
//! file, written through [`write_list`]. The bytes are what the value writes, byte for byte. A JSON ask (an older
//! client) is answered the value. Bounded with the parsed lists: one written copy per kept file that parses (11.5 MB of
//! msgpack in all on the CI box once every venue has been asked).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use vike_catalog::{
    KeptListChanges, VenueInstrumentList, kept_changes_file, kept_file, kept_msgpack_file,
    read_kept_list,
};
use vike_datahub_client::catalog::{CatalogOutcome, InstrumentListsReply, VenueRefresh};
use vike_datahub_client::proto::Response;
use vike_model::{Contract, ContractCfdUnderlying, Instrument, InstrumentNaming};

use crate::catalog::CatalogLane;

/// One refresh at a time in this process, so a read-fold-write of one file never interleaves with another's.
static REFRESHING: Mutex<()> = Mutex::new(());

/// **The kept lists as this daemon last parsed them**, by folder and venue (the module doc's "The parsed lists"). A
/// file that is absent or does not parse is never held: it is read at every ask, as before.
static PARSED: Mutex<BTreeMap<(PathBuf, String), Parsed>> = Mutex::new(BTreeMap::new());

/// One venue's file as [`PARSED`] holds it: its length and modification time when read, its list, and its rows
/// as msgpack, made at the first ask that writes them ([`kept_rows_verb`], [`instrument_lists_msgpack`]).
struct Parsed {
    stamp: vike_catalog::KeptFileStamp,
    list: Arc<VenueInstrumentList>,
    rows: Option<Arc<EncodedRows>>,
}

/// Rows as msgpack (`vike_datahub_client::proto::kept_msgpack`) and the hex SHA-256 of those bytes.
struct EncodedRows {
    msgpack: Vec<u8>,
    digest: String,
}

fn encoded_rows<T: serde::Serialize>(rows: &[T]) -> Result<EncodedRows, String> {
    let msgpack = vike_datahub_client::proto::kept_msgpack(rows)?;
    Ok(EncodedRows { digest: vike_hub_protocol::hash::sha256_hex(&msgpack), msgpack })
}

/// **Write one venue's list atomically**: the directory is created on first use, then a temp file and a rename. Each
/// row that stores no names yet is written with them, spelled here once (`vike_catalog::spelled`, decision 0290):
/// no kept file is written unnamed. Two files, the msgpack read back before either is written
/// (`vike_catalog::kept_list_bytes`): the JSON words FIRST (a person's form, and a downgraded build reads it too),
/// then the msgpack, which is so never the older of the two ([`number_kept_lists`] reads a newer JSON as an edit). The
/// venue's parsed list ([`PARSED`]) goes with the write.
pub fn write_list(dir: &Path, list: &VenueInstrumentList) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut named = list.clone();
    named.instruments = vike_catalog::spelled(named.instruments);
    let (msgpack, json) = vike_catalog::kept_list_bytes(&named).map_err(std::io::Error::other)?;
    let written = vike_utility::atomic_file::write_atomic(&kept_file(dir, &list.venue), &json)
        .and_then(|()| {
            vike_utility::atomic_file::write_atomic(&kept_msgpack_file(dir, &list.venue), &msgpack)
        });
    // After the rename: a read racing it holds the lock until it has stored what it read, so this drops that too.
    PARSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&(dir.to_path_buf(), list.venue.clone()));
    written
}

/// **Each of `venues`' kept lists under `dir`, as a fresh read answers it** (`vike_catalog::read_kept_list`), handed to
/// `take`: the parsed list of each venue whose file has the length and modification time it was read at; every other
/// file read now. A venue with no list is skipped. The lock is held across a read, so
/// [`write_list`]'s drop never races a store.
fn parsed_kept<'v, T>(
    dir: &Path,
    venues: impl Iterator<Item = &'v str>,
    mut take: impl FnMut(&mut Parsed) -> T,
) -> Vec<T> {
    let mut parsed = PARSED.lock().unwrap_or_else(PoisonError::into_inner);
    venues
        .filter_map(|venue| {
            let key = (dir.to_path_buf(), venue.to_string());
            let stamp = vike_catalog::kept_file_stamp(dir, venue);
            if let (Some(stamp), Some(held)) = (stamp, parsed.get_mut(&key))
                && held.stamp == stamp
            {
                return Some(take(held));
            }
            parsed.remove(&key);
            let list = Arc::new(read_kept_list(dir, venue)?);
            // A file with no stamp is never held, so its stamp here is never compared.
            let mut read = Parsed { stamp: stamp.unwrap_or_default(), list, rows: None };
            let answer = take(&mut read);
            if stamp.is_some() {
                parsed.insert(key, read);
            }
            Some(answer)
        })
        .collect()
}

/// The roster's venues in order, kept to those `only` names (`None`: every venue).
fn roster(only: Option<&[String]>) -> impl Iterator<Item = &'static str> + '_ {
    vike_model::VENUES
        .iter()
        .copied()
        .filter(move |venue| only.is_none_or(|named| named.iter().any(|v| v == venue)))
}

/// **Every kept list under `dir`, in roster order, as a fresh read answers it** (`vike_catalog::read_kept_lists`),
/// through [`PARSED`] ([`parsed_kept`]). `only` keeps the venues it names (no other file is read or copied); `None` is
/// every venue.
fn parsed_kept_lists(dir: &Path, only: Option<&[String]>) -> Vec<VenueInstrumentList> {
    let lists = parsed_kept(dir, roster(only), |held| Arc::clone(&held.list));
    lists.into_iter().map(Arc::unwrap_or_clone).collect()
}

/// **`venue`'s kept list under `dir`, through [`PARSED`]**: what a fresh `vike_catalog::read_kept_list` answers, by
/// [`parsed_kept`]'s rule. For a reader of one venue's rows per ask (`SeriesGaps`, `StrategySymbolFacts`), which read
/// the whole file at every call before.
pub(crate) fn parsed_kept_list(dir: &Path, venue: &str) -> Option<Arc<VenueInstrumentList>> {
    let mut one = parsed_kept(dir, std::iter::once(venue), |held| Arc::clone(&held.list));
    one.pop()
}

/// **The trading calendar of `venue`'s series `symbol`**: the class its KEPT row under `instruments` states, through
/// [`vike_catalog::trading_calendar`]; `None` for a market open every minute and for one no kept row gives a class.
/// Only a venue whose kept row can name a session class reads its list ([`vike_catalog::session_venue`]). The one rule
/// this daemon reads a series' market by: its stored gaps, its chart's resampled read and a user's CSV of its bars
/// (decision 0329: a bar we cut is cut by that market's day).
pub(crate) fn series_calendar(
    venue: &str,
    symbol: &str,
    instruments: Option<&Path>,
) -> Option<vike_venues::SessionCalendar> {
    if !vike_catalog::session_venue(venue) {
        return None;
    }
    // Through the parsed lists: a Data Manager open asks this of every series that may have gaps.
    let list = instruments.and_then(|dir| parsed_kept_list(dir, venue));
    let row = list
        .as_ref()
        .and_then(|l| vike_catalog::kept_row_of_store_name(&l.instruments, venue, symbol).ok());
    vike_catalog::trading_calendar(venue, row)
}

/// **Fold one attempt's outcome into the kept list** at `now_ms`: `None` when nothing changes (a routine refusal),
/// else the list to write. See the module doc for the rule.
#[must_use]
pub fn fold(
    venue: &str,
    kept: Option<VenueInstrumentList>,
    outcome: &Result<CatalogOutcome, String>,
    now_ms: i64,
) -> Option<VenueInstrumentList> {
    let mut list = kept.unwrap_or_else(|| empty_list(venue));
    list.last_try_ms = Some(now_ms);
    match outcome {
        Ok(CatalogOutcome::Listed { instruments, .. })
            if instruments.is_empty() && !list.instruments.is_empty() =>
        {
            list.last_error = Some(format!(
                "the venue answered with nothing; the {} instruments already kept were kept",
                list.instruments.len()
            ));
        }
        Ok(CatalogOutcome::Listed { instruments, truncated, .. }) => {
            list.instruments.clone_from(instruments);
            list.truncated = *truncated;
            list.refreshed_ms = Some(now_ms);
            list.last_error = None;
        }
        Ok(CatalogOutcome::NotArmed | CatalogOutcome::Refused(_)) => return None,
        Err(why) => list.last_error = Some(why.clone()),
    }
    Some(list)
}

/// A list with nothing in it and no attempt behind it.
fn empty_list(venue: &str) -> VenueInstrumentList {
    VenueInstrumentList {
        venue: venue.to_string(),
        refreshed_ms: None,
        truncated: false,
        last_error: None,
        last_try_ms: None,
        instruments: Vec::new(),
        added_by_operator: Vec::new(),
    }
}

/// **A kept list split into the venue's own listing and the operator's rows it carried** (the rows named in
/// `added_by_operator`), so a fold judges and replaces the listing alone and never a row added by hand.
#[must_use]
pub fn split_operator_rows(
    kept: Option<VenueInstrumentList>,
) -> (Option<VenueInstrumentList>, Vec<Instrument>) {
    let Some(mut list) = kept else { return (None, Vec::new()) };
    let added = std::mem::take(&mut list.added_by_operator);
    let (carried, listing) =
        list.instruments.into_iter().partition(|i| added.contains(&i.raw_symbol));
    list.instruments = listing;
    (Some(list), carried)
}

/// **A listing row of `rows` keeps its `kept` row's grid where the kept one is a fact** (decision 0337), so neither a
/// whole refresh ([`refresh_venue`]) nor the daily update (`crate::catalog_update`) writes a listing's grid over the one
/// the datahub recorded. Per field, of a gridded kept row:
///
/// * **The venue's facts win** (the owner's rule of 2026-12-22: the real step comes from the venue's facts). A kept row
///   the datahub recorded from a read of the venue (`Instrument::grid_from_facts`: a mount's start, the grid watch) keeps
///   every field it states (finite and above zero) whatever the listing says, and its tiered tick. A listing that
///   states one of them otherwise is noted ONCE on the row (`Instrument::listing_grid`, its own grid as listed), so the
///   same disagreement the next day is no difference, writes nothing and moves no cell.
/// * **A gridless listing row is no fact** (the rule [`with_operator_rows`] applies to a hand row). A row that states
///   no usable tick or lot takes the kept value of each field it states none of, and keeps the fields it does state
///   (dukascopy's tick with no lot keeps its tick and takes the lot). A listing row that states its own grid over a
///   kept row the facts did not state is written as listed.
///
/// A kept grid is not trusted forever: the gatewayhub's watch re-reads every TRADED symbol's grid through the venue's
/// own facts every four hours (`crates/vike-gatewayhub/src/trade/adapters/grid_watch.rs`'s `GRID_WATCH_EVERY`; a grid
/// a start trusted unread at the next pass's start), and a reject re-reads the symbol at once; a difference it hands
/// over is recorded over the kept row ([`update_rows`]). An untraded symbol's facts-grid stands until a mount reads it.
pub(crate) fn with_kept_grids(rows: &mut [Instrument], kept: &[Instrument]) {
    let usable = |x: f64| x.is_finite() && x > 0.0;
    let states_grid =
        |grid: &vike_model::SymbolProperties| usable(grid.tick_size) && usable(grid.step_size);
    let gridded: std::collections::HashMap<(vike_model::Venue, &str), &Instrument> = kept
        .iter()
        .filter(|row| states_grid(&row.properties))
        .map(|row| ((row.venue, row.raw_symbol.as_str()), row))
        .collect();
    for row in rows.iter_mut() {
        let Some(kept) = gridded.get(&(row.venue, row.raw_symbol.as_str())) else {
            continue;
        };
        // A facts row recorded before this mark is unmarked: a listing may swing it once, and its next read heals it.
        let facts = kept.grid_from_facts;
        if !facts && states_grid(&row.properties) {
            continue;
        }
        let (listing, stated) = (row.properties, kept.properties);
        let grid = &mut row.properties;
        let mut disagrees = false;
        for (field, kept) in [
            (&mut grid.tick_size, stated.tick_size),
            (&mut grid.step_size, stated.step_size),
            (&mut grid.min_qty, stated.min_qty),
            (&mut grid.max_qty, stated.max_qty),
            (&mut grid.min_notional, stated.min_notional),
            (&mut grid.contract_size, stated.contract_size),
        ] {
            if facts && usable(kept) {
                disagrees |= usable(*field) && *field != kept;
                *field = kept;
            } else if !usable(*field) {
                *field = kept;
            }
        }
        if facts {
            grid.tick_scheme = stated.tick_scheme.or(grid.tick_scheme);
            row.grid_from_facts = true;
            row.listing_grid = disagrees.then_some(listing);
        } else {
            grid.tick_scheme = grid.tick_scheme.or(stated.tick_scheme);
        }
    }
}

/// **The venue's own listing with the operator's rows folded in** — the one rule: a row added by hand joins the
/// kept list only where the listing has no row of its `raw_symbol` (the venue's own row wins, and the hand row is
/// kept for when the listing drops it), and the joined rows are named in `added_by_operator`. A venue with no
/// listing and no hand row keeps no list (`None`).
///
/// ⚠ A listing row with no price step (zero, or absent and read as zero: a list kept before the venue stated steps)
/// is not a fact, so it never beats a hand row that states one: the hand row takes its place. That listing row is
/// then gone from the kept file until the next listing brings it back (a refresh), and a listing that states a step
/// wins again.
///
/// ⚠ **A hand row NAMES a listing row the grammar cannot name** ([`lent_naming`]): the venue's row stays, with every
/// fact it states, its own base included, and takes the name spelled from the hand row's base. It is not an added row,
/// so it stays in the listing a split gives back. Every fold first takes back every name a hand row lent
/// ([`is_lent`]) and then lends again from the rows it is given, so the operator's rows are the only source of such a
/// name: a hand row added again under another base renames the venue's row at once, and a removed one leaves it
/// unnamed at once (the owner's "fix" of 2026-11-20: one `add`, no `rm`, refresh and `add`). A store that will not read
/// (`operator_rows`'s `None`) keeps the rows the file carried, the names they lend included.
#[must_use]
pub fn with_operator_rows(
    listing: Option<VenueInstrumentList>,
    venue: &str,
    rows: &[Instrument],
) -> Option<VenueInstrumentList> {
    let rows: Vec<&Instrument> = rows.iter().filter(|r| r.venue.word() == venue).collect();
    if listing.is_none() && rows.is_empty() {
        return None;
    }
    let mut list = listing.unwrap_or_else(|| empty_list(venue));
    for listed in list.instruments.iter_mut().filter(|i| is_lent(i)) {
        listed.naming = Some(vike_catalog::spell_naming_of_row(listed));
    }
    let states_step =
        |i: &Instrument| i.properties.tick_size.is_finite() && i.properties.tick_size > 0.0;
    for row in rows {
        if states_step(row) {
            list.instruments.retain(|i| i.raw_symbol != row.raw_symbol || states_step(i));
        }
        match list.instruments.iter_mut().find(|i| i.raw_symbol == row.raw_symbol) {
            Some(listed) => {
                if let Some(naming) = lent_naming(listed, row) {
                    listed.naming = Some(naming);
                }
            }
            None => {
                list.added_by_operator.push(row.raw_symbol.clone());
                list.instruments.push(row.clone());
            }
        }
    }
    Some(list)
}

/// **The name a hand row lends the venue's own row of its `raw_symbol`, or `None`** (decision 0290's O-6; the owner's
/// "SO ADD IT" of 2026-11-18). A CFD on an index, a commodity, a bond or anything else is named from the base its row
/// states, and a venue whose base is no word gives its row no name (dukascopy's `USA500.IDX/USD`, base `USA500.IDX`);
/// the operator's row of it, `vike-trader data instruments add --venue dukascopy USA500.IDX/USD --tick 0.001 --quote USD
/// --asset-class index --point-scale 1000 --base SPX500`, then names it `SPX500.CFD`. Only when both rows are such CFDs, the
/// venue's row has no name of its own (none, or one a hand row lent: [`is_lent`]) and the hand row spells one: a venue
/// row that has a name of its own keeps it, and no other class is named by hand. The `.bi5` dataset and the wire name
/// read `raw_symbol`, never the base, and the venue's row keeps its own base, so all three stay the venue's.
#[must_use]
pub(crate) fn lent_naming(listed: &Instrument, row: &Instrument) -> Option<InstrumentNaming> {
    let naming_of =
        |i: &Instrument| i.naming.clone().unwrap_or_else(|| vike_catalog::spell_naming_of_row(i));
    if !named_by_its_base(listed)
        || !named_by_its_base(row)
        || !(matches!(naming_of(listed), InstrumentNaming::Unnamed(_)) || is_lent(listed))
    {
        return None;
    }
    match naming_of(row) {
        naming @ InstrumentNaming::User(_) => Some(naming),
        InstrumentNaming::Unnamed(_) => None,
    }
}

/// Whether the grammar names `i` by the base its row states (decision 0290's O-6): a CFD on an index, a commodity, a
/// bond or anything else.
fn named_by_its_base(i: &Instrument) -> bool {
    matches!(&i.contract, Contract::Cfd(cfd) if matches!(
        cfd.underlying_kind,
        ContractCfdUnderlying::Index
            | ContractCfdUnderlying::Commodity
            | ContractCfdUnderlying::Bond
            | ContractCfdUnderlying::Other
    ))
}

/// **Whether the user name `listed` stores is one a hand row LENT it** ([`lent_naming`]): a CFD named by its base whose
/// own base names nothing (dukascopy's `VOL.IDX`) and which stores a user name all the same, on a venue whose catalog
/// does not name its own rows ([`NAMED_BY_THEIR_CATALOG`]: IG's stated names are its own). Only a fold of an operator's
/// row writes such a name, so [`with_operator_rows`] takes it back before it lends again.
pub(crate) fn is_lent(listed: &Instrument) -> bool {
    !NAMED_BY_THEIR_CATALOG.contains(&listed.venue.word())
        && named_by_its_base(listed)
        && matches!(listed.naming, Some(InstrumentNaming::User(_)))
        && matches!(vike_catalog::spell_naming_of_row(listed), InstrumentNaming::Unnamed(_))
}

/// **A kept list with nothing the operator wrote by hand**: the venue's own listing ([`split_operator_rows`]: no row
/// added by hand), every name a hand row lent taken back ([`with_operator_rows`] over no row). What a `backtester`
/// reads of a kept list (the research cloud's row 9.3; `crate::server`'s `backtester_view`).
pub(crate) fn venue_own_rows(list: VenueInstrumentList) -> VenueInstrumentList {
    let venue = list.venue.clone();
    let (listing, _) = split_operator_rows(Some(list));
    with_operator_rows(listing, &venue, &[]).unwrap_or_else(|| empty_list(&venue))
}

/// **The kept lists as a `backtester` reads them** ([`instrument_lists_verb`]'s answer, `response`): each list its
/// venue's own rows ([`venue_own_rows`]) and none of the operator's own credentialed lists. The share splits stay: a
/// split is a fact of the stock, which a backtest's adjusted prices need, not the operator's. A refusal is the verb's.
pub(crate) fn venue_instrument_lists(response: Response) -> Response {
    match response {
        Response::InstrumentLists(mut reply) => {
            reply.operator.clear();
            reply.venues = reply.venues.into_iter().map(venue_own_rows).collect();
            Response::InstrumentLists(reply)
        }
        other => other,
    }
}

/// **The operator's rows of `venue`**, read from the settings database, or `None` when they cannot be known (no
/// store, or one that will not read: logged): the caller then keeps the rows the file carried, never drops them. A
/// row of `venue` that does not read (a field a newer build types) is said at `error` with its cure, and the row the
/// file `carried` under its `raw_symbol` is kept in its place, so the fold drops no row it never read.
pub(crate) fn operator_rows(
    settings_dir: Option<&Path>,
    venue: &str,
    carried: &[Instrument],
) -> Option<Vec<Instrument>> {
    match vike_secrets::operator_instrument::read_operator_instruments(settings_dir?) {
        Ok((rows, unread)) => {
            let rows: Vec<Instrument> = rows.into_iter().map(|r| r.instrument).collect();
            Some(operator_rows_of(rows, &unread, venue, carried))
        }
        Err(e) => {
            tracing::warn!(venue, error = %e, "the operator's own instruments could not be read; the kept ones stay");
            None
        }
    }
}

/// [`operator_rows`]' fold over a read already made: the readable `rows` of `venue`, then the copy `carried` holds of
/// each of its rows that did not read (each said at `error`), so a fold drops no row it never read.
pub(crate) fn operator_rows_of(
    rows: Vec<Instrument>,
    unread: &[vike_model::InstrumentRowUnread],
    venue: &str,
    carried: &[Instrument],
) -> Vec<Instrument> {
    let unread: Vec<_> = unread.iter().filter(|u| u.venue.as_deref() == Some(venue)).collect();
    unread.iter().for_each(|row| say_unread_operator_row(row));
    let kept = carried
        .iter()
        .filter(|c| unread.iter().any(|u| u.raw_symbol.as_deref() == Some(c.raw_symbol.as_str())));
    rows.into_iter().filter(|i| i.venue.word() == venue).chain(kept.cloned()).collect()
}

/// **Say one instrument the operator added by hand that does not read** (`read_operator_instruments` hands it back,
/// logging nothing): at `error`, with its venue, its row and the cure. A fold keeps the copy the kept list carried.
pub(crate) fn say_unread_operator_row(row: &vike_model::InstrumentRowUnread) {
    let venue = row.venue.as_deref().unwrap_or_default();
    let raw_symbol = row.raw_symbol.as_deref().unwrap_or("<RAW_SYMBOL>");
    tracing::error!(
        venue,
        row = %row,
        "an instrument the operator added by hand does not read, so it is left out (a kept list keeps the copy it \
         carried): remove it (`vike-trader config operator-instrument rm --venue {venue} {raw_symbol}`) and add it \
         again (`vike-trader data instruments add`)"
    );
}

/// **Write the msgpack file of every kept list whose JSON file is NEWER than it** (the owner's numbers on disk,
/// 2026-12-19): ONCE, at this daemon's start, as the first step of [`name_older_kept_lists`] (under its lock, so the
/// boot still calls one thing of the kept lists) and before it listens, so every reader reads the list in numbers. A
/// JSON with no msgpack is a list a build before wrote; one newer than its msgpack was written by a build downgraded
/// past this one, or edited by hand ([`write_list`] writes the msgpack last). The JSON list
/// (`vike_catalog::read_kept_json`, row by row) is written as msgpack, read back before the write
/// (`vike_catalog::kept_list_bytes`), and the JSON file is left as it is, byte for byte. A JSON file that does not read
/// leaves the msgpack as it is. The answer is the venues written; a failure is logged and leaves the files as they were.
fn number_kept_lists(dir: &Path) -> Vec<&'static str> {
    let written = |path: PathBuf| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut numbered = Vec::new();
    for venue in vike_model::VENUES {
        let Some(words) = written(kept_file(dir, venue)) else { continue };
        if written(kept_msgpack_file(dir, venue)).is_some_and(|numbers| numbers >= words) {
            continue;
        }
        let Some(list) = vike_catalog::read_kept_json(dir, venue) else { continue };
        let kept = vike_catalog::kept_list_bytes(&list).and_then(|(msgpack, _)| {
            vike_utility::atomic_file::write_atomic(&kept_msgpack_file(dir, venue), &msgpack)
                .map_err(|e| e.to_string())
        });
        PARSED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(dir.to_path_buf(), (*venue).to_string()));
        match kept {
            Ok(()) => {
                tracing::info!(
                    venue,
                    rows = list.instruments.len(),
                    "the kept list is written in numbers \
                    (msgpack) from its newer JSON, which is kept as it is"
                );
                numbered.push(*venue);
            }
            Err(why) => {
                tracing::error!(venue, %why, "the kept list could not be written in numbers from \
                its newer JSON; both files stay as they were until a refresh writes them")
            }
        }
    }
    numbered
}

/// What an older kept file is kept as beside the one this daemon names (`<venue>.json.before-names`): the file as the
/// older build wrote it, byte for byte, so a person can put it back. No reader reads it.
pub const OLDER_FILE_SUFFIX: &str = ".before-names";

/// **The venues whose kept rows only their own catalog names** (decision 0290 item 6: IG names itself,
/// `crates/bridges/ig/src/catalog.rs`'s `naming_of`, which this daemon cannot run: it links no bridge). The shared
/// grammar would misname their rows (an IG standard lot `CS.D.EURUSD.CFD.IP` states no base and quote, a share epic's
/// ticker is its third word), so [`name_older_kept_lists`] leaves such a file to the refresh after the start, which
/// reaches the venue's catalog through the gatewayhub; until then its symbols stay refused in words.
const NAMED_BY_THEIR_CATALOG: &[&str] = &["ig"];

/// **Name, ONCE, every kept list an older build wrote** (decision 0290; the owner's ruling «Б» of 2026-11-16 and his
/// "make it smart" of 2026-11-17): at this daemon's start, BEFORE it listens, so every hub that waits for that listen
/// (the tradehub: the entrypoint starts it once the gatewayhub AND this daemon listen) reads names. A venue's file
/// with a row that stores no naming is copied aside first (`<venue>.json` + [`OLDER_FILE_SUFFIX`]; a copy that fails
/// leaves the file as it is), then folded with the settings database's operator rows as a refresh folds them (a row
/// the operator deleted leaves it; a store that will not read keeps the rows the file carried) and written ONCE
/// through [`keep`], which names each row by the refresh's own naming (`vike_catalog::spelled`). A file whose every row
/// stores its naming is only read: nothing is spelled at a later start. A venue in [`NAMED_BY_THEIR_CATALOG`] is left
/// to its refresh. The answer is the venues it named; a failure is logged and leaves that file as it was. Its first
/// step writes the msgpack of every JSON newer than it ([`number_kept_lists`]), so it names the newest list.
pub fn name_older_kept_lists(dir: &Path, settings_dir: Option<&Path>) -> Vec<&'static str> {
    let _one_at_a_time = REFRESHING.lock().unwrap_or_else(|e| e.into_inner());
    // A JSON newer than its msgpack first, so the naming below reads the newest list.
    number_kept_lists(dir);
    let mut named = Vec::new();
    for venue in vike_model::VENUES {
        let Some(on_disk) = read_kept_list(dir, venue) else { continue };
        if on_disk.instruments.iter().all(|row| row.naming.is_some()) {
            continue;
        }
        if NAMED_BY_THEIR_CATALOG.contains(venue) {
            tracing::warn!(
                venue,
                "the kept list an older build wrote stores no names, and only the venue's own \
                catalog names its rows: `vike-trader data catalog refresh --venue {venue}` once the hubs are up names it"
            );
            continue;
        }
        let file = kept_file(dir, venue);
        let mut older = file.clone().into_os_string();
        older.push(OLDER_FILE_SUFFIX);
        if let Err(e) = std::fs::copy(&file, &older) {
            tracing::error!(venue, error = %e, "the kept list an older build wrote could not be copied aside, so it is \
                left unnamed and its symbols stay refused; refresh it once this daemon listens");
            continue;
        }
        let (listing, carried) = split_operator_rows(Some(on_disk.clone()));
        let rows = operator_rows(settings_dir, venue, &carried).unwrap_or(carried);
        match keep(dir, venue, Some(&on_disk), with_operator_rows(listing, venue, &rows), true) {
            Ok(()) => {
                let older = Path::new(&older).display().to_string();
                tracing::info!(venue, rows = on_disk.instruments.len(), %older, "the kept list an older build wrote \
                    is named, once (decision 0290); the older file is kept beside it");
                named.push(*venue);
            }
            Err(why) => {
                tracing::error!(venue, %why, "the kept list an older build wrote was not named")
            }
        }
    }
    named
}

/// Write `list` when it differs from `on_disk` (or `always`), the error as the answer's words. Its rows are named
/// first (decision 0290, the owner's ruling «Б» of 2026-11-16): each row that stores no naming yet (the venue's fresh
/// listing, an operator's row, a row of a file written before names were stored) is spelled once here
/// (`vike_catalog::spelled`), so the list compared with `on_disk` is the one [`write_list`] writes, and no reader
/// spells it again. An old file is therefore named by any refresh asked for it, a refused one included, its listing
/// untouched. A list two of whose user names would be stored under one series ([`store_collision`]) is not written at
/// all: the old file stands and the answer says which rows.
fn keep(
    dir: &Path,
    venue: &str,
    on_disk: Option<&VenueInstrumentList>,
    list: Option<VenueInstrumentList>,
    always: bool,
) -> Result<(), String> {
    let Some(mut list) = list else { return Ok(()) };
    list.instruments = vike_catalog::spelled(list.instruments);
    if let Some(why) = store_collision(venue, &list.instruments) {
        tracing::warn!(venue, %why, "instrument list refused; the kept file is unchanged");
        return Err(why);
    }
    if !always && on_disk == Some(&list) {
        return Ok(());
    }
    write_list(dir, &list).map_err(|e| {
        tracing::warn!(venue, error = %e, "instrument list could not be written; the kept file is unchanged");
        format!("the list of `{venue}` could not be kept: {e}")
    })
}

/// **Two different user names of `venue` that one store path would hold** (the owner's ruling «Б», 2026-11-16): the
/// store files a series under `vike_paths::store_path::store_name_of_user_name` of its user name, so `XYZ:TSLAUSDC.P`
/// and `XYZ-TSLAUSDC.P` would write one series as two instruments. `Some` is the refusal naming both rows and both
/// user names. One user name on two rows is not this (it is one store path for one name, and a lookup refuses the
/// name as naming two rows).
pub(crate) fn store_collision(venue: &str, rows: &[Instrument]) -> Option<String> {
    let mut seen: std::collections::HashMap<String, (&str, &str)> =
        std::collections::HashMap::new();
    for row in rows.iter().filter(|row| row.venue.word() == venue) {
        let Some(vike_model::InstrumentNaming::User(user)) = &row.naming else { continue };
        let store = vike_paths::store_path::store_name_of_user_name(user);
        match seen.get(&store) {
            Some((first_raw, first_user)) if *first_user != user.as_str() => {
                return Some(format!(
                    "the list of `{venue}` was not kept: `{first_raw}` (user name `{first_user}`) and `{}` (user name \
                     `{user}`) would both be stored as `{store}` (the store writes a user name's `:` as `-`, decision \
                     0290), so one series would hold two instruments; the kept list stands as it was",
                    row.raw_symbol
                ));
            }
            Some(_) => {}
            None => {
                seen.insert(store, (row.raw_symbol.as_str(), user.as_str()));
            }
        }
    }
    None
}

/// **Refresh one venue now**: fetch through the lane's gates, fold the venue's own listing, fold the operator's rows
/// back in ([`with_operator_rows`]: a refresh never erases a row added by hand), keep each recorded grid under a listing
/// row that states none (`with_kept_grids`, the daily update's rule), write. The answer is what the attempt did, with
/// an empty answer over a list reported as the error it kept the list for.
pub fn refresh_venue(
    dir: &Path,
    settings_dir: Option<&Path>,
    lane: Option<&CatalogLane>,
    venue: &str,
    now_ms: i64,
) -> VenueRefresh {
    let _one_at_a_time = REFRESHING.lock().unwrap_or_else(|e| e.into_inner());
    let outcome = crate::server::catalog_outcome(venue, lane);
    let mut answer =
        VenueRefresh { venue: venue.to_string(), outcome: outcome.clone(), splits: None };
    let on_disk = read_kept_list(dir, venue);
    let (listing, carried) = split_operator_rows(on_disk.clone());
    let folded = fold(venue, listing.clone(), &outcome, now_ms);
    if let (Ok(CatalogOutcome::Listed { .. }), Some(Some(kept))) =
        (&outcome, folded.as_ref().map(|l| &l.last_error))
    {
        answer.outcome = Err(kept.clone());
    }
    let changed = folded.is_some();
    let rows = operator_rows(settings_dir, venue, &carried).unwrap_or(carried);
    let mut merged = with_operator_rows(folded.or(listing), venue, &rows);
    if let (Some(list), Some(kept)) = (merged.as_mut(), on_disk.as_ref()) {
        with_kept_grids(&mut list.instruments, &kept.instruments);
    }
    if let Err(why) = keep(dir, venue, on_disk.as_ref(), merged, changed) {
        answer.outcome = Err(why);
    }
    answer
}

/// The most differences [`update_rows`] keeps beside a whole list: past it they are folded into one whole write of the
/// list this daemon already holds (no venue is asked), and the file of differences is gone again.
pub const MAX_CHANGED_ROWS: usize = 1024;

/// What [`update_rows`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowsUpdate {
    /// Every difference was already the list's (or already written): nothing was written, no reader re-reads.
    Unchanged,
    /// The differences beside the list were written, this many in all (0: a difference went back to the list's own
    /// row, and the file of differences was removed).
    Written(usize),
    /// The list was written WHOLE: past [`MAX_CHANGED_ROWS`] the differences were folded into it, or the venue had no
    /// list yet and these rows are its list.
    Whole,
}

/// **Write `changes` as DIFFERENCES of `venue`'s kept list** (decision 0337): the daily update's diff and a change the
/// gatewayhub detected write through this, never a whole list (the operator's refresh, [`refresh_venue`], is the one
/// whole writer). The differences are merged over those already beside the list (`KeptListChanges::merge`, written
/// over the same whole list), each row spelled as a whole write spells it, and a difference that is the list's own row
/// again, or a delisted name the list does not hold or the operator added by hand, is dropped. Nothing that changes no
/// reader's answer is written ([`RowsUpdate::Unchanged`]). Past [`MAX_CHANGED_ROWS`] they are folded into one whole
/// write of the list, and a venue with no list yet gets these rows as its list. One write at a time with every other
/// write of a kept list ([`REFRESHING`]); the venue's parsed list goes with it.
///
/// # Errors
/// A file could not be written (the list and its differences are then what they were).
pub fn update_rows(
    dir: &Path,
    venue: &str,
    changes: KeptListChanges,
) -> std::io::Result<RowsUpdate> {
    let _one_at_a_time = REFRESHING.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(whole) = vike_catalog::read_kept_list_whole(dir, venue) else {
        if changes.rows.is_empty() {
            return Ok(RowsUpdate::Unchanged);
        }
        let list = VenueInstrumentList {
            venue: venue.to_string(),
            refreshed_ms: None,
            truncated: false,
            last_error: None,
            last_try_ms: None,
            instruments: changes.rows,
            added_by_operator: Vec::new(),
        };
        write_list(dir, &list)?;
        return Ok(RowsUpdate::Whole);
    };
    let base = whole.refreshed_ms;
    // Differences written over another whole list are stale: these start afresh.
    let before = vike_catalog::read_kept_changes(dir, venue)
        .filter(|kept| kept.base_refreshed_ms == base)
        .unwrap_or(KeptListChanges { base_refreshed_ms: base, ..KeptListChanges::default() });
    let mut kept = before.clone();
    kept.merge(KeptListChanges {
        base_refreshed_ms: base,
        rows: vike_catalog::spelled(changes.rows),
        delisted: changes.delisted,
    });
    kept.rows.retain(|row| !whole.instruments.contains(row));
    kept.delisted.retain(|name| {
        !whole.added_by_operator.contains(name)
            && whole.instruments.iter().any(|r| r.venue.word() == venue && r.raw_symbol == *name)
    });
    if kept == before {
        return Ok(RowsUpdate::Unchanged);
    }
    let file = kept_changes_file(dir, venue);
    if kept.len() > MAX_CHANGED_ROWS {
        // The same `refreshed_ms`, so a crash before the removal folds these again into a list that holds them.
        write_list(dir, &kept.folded_over(whole))?;
        remove_present(&file)?;
        return Ok(RowsUpdate::Whole);
    }
    let written = if kept.is_empty() {
        remove_present(&file)
    } else {
        let bytes = vike_catalog::kept_changes_bytes(&kept).map_err(std::io::Error::other)?;
        vike_utility::atomic_file::write_atomic(&file, &bytes)
    };
    PARSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&(dir.to_path_buf(), venue.to_string()));
    written.map(|()| RowsUpdate::Written(kept.len()))
}

/// Remove `path`, which may not be there.
fn remove_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// **Fold the operator's rows of `venue` into its kept list now** (`Request::OperatorInstruments`, after a row was
/// added or removed): the venue's own listing as it is kept, asked nothing. A list that would not change is not
/// written.
///
/// # Errors
/// The operator's rows could not be read (the file is left as it is), or the file could not be written.
pub(crate) fn keep_operator_rows(
    dir: &Path,
    settings_dir: &Path,
    venue: &str,
) -> Result<(), String> {
    let _one_at_a_time = REFRESHING.lock().unwrap_or_else(|e| e.into_inner());
    let on_disk = read_kept_list(dir, venue);
    let (listing, carried) = split_operator_rows(on_disk.clone());
    let rows = operator_rows(Some(settings_dir), venue, &carried).ok_or_else(|| {
        format!("the operator's own instruments could not be read, so the list of `{venue}` was left as it is")
    })?;
    keep(dir, venue, on_disk.as_ref(), with_operator_rows(listing, venue, &rows), false)
}

/// `Request::InstrumentLists`: the kept lists, the operator's own lists and the operator's share splits
/// (`vike_secrets::stock_split`, read at each ask, so a split `vike-trader data splits add` wrote reaches the next backtest
/// with no restart). No `dir` (a datahub with no project) keeps no list and refuses in words, never an empty answer that
/// reads as "every venue keeps an empty list" (it does not advertise the verb either: `crate::server`'s
/// `served_features`); no settings store answers none of the other two. `venues` is
/// `Request::InstrumentListsOfVenues`: the same answer with only those venues' parts (`InstrumentListsReply::of_venues`),
/// and no other venue's kept list is copied.
pub(crate) fn instrument_lists_verb(
    dir: Option<&Path>,
    settings: Option<&vike_secrets::CredentialStore>,
    venues: Option<&[String]>,
) -> Response {
    let Some(dir) = dir else {
        return Response::Error(NO_PROJECT.to_string());
    };
    match settings_rows(settings, venues) {
        Ok(reply) => Response::InstrumentLists(with_kept_lists(reply, dir, venues)),
        Err(why) => Response::Error(why),
    }
}

/// [`instrument_lists_verb`]'s answer as its plain msgpack (`rmp_serde`'s named encoding, the route's; `Err` is a reply
/// to write as a value): each venue's ROWS written ONCE per parse of its file ([`Parsed`]'s `rows`, [`kept_rows_verb`]'s
/// bytes), its list written around them with none, the operator's lists and the share splits written at each ask, as
/// they are read at each ask. Byte for byte what msgpack writes of [`instrument_lists_verb`]'s value: that value written
/// with no kept list, its empty `venues` replaced by the lists, each list written with no row and its empty
/// `instruments` replaced by its rows. A value or a list that does not write, or one without that empty array, is
/// answered as the value.
pub(crate) fn instrument_lists_msgpack(
    dir: Option<&Path>,
    settings: Option<&vike_secrets::CredentialStore>,
    venues: Option<&[String]>,
) -> Result<Vec<u8>, Box<Response>> {
    let Some(dir) = dir else {
        return Err(Box::new(Response::Error(NO_PROJECT.to_string())));
    };
    let reply = settings_rows(settings, venues).map_err(|why| Box::new(Response::Error(why)))?;
    let lists = parsed_kept(dir, roster(venues), |held| {
        if held.rows.is_none() {
            held.rows = encoded_rows(&held.list.instruments).ok().map(Arc::new);
        }
        let list = &held.list;
        // Every field but the rows, so the rows are never copied to be written.
        let rowless = VenueInstrumentList {
            venue: list.venue.clone(),
            refreshed_ms: list.refreshed_ms,
            truncated: list.truncated,
            last_error: list.last_error.clone(),
            last_try_ms: list.last_try_ms,
            instruments: Vec::new(),
            added_by_operator: list.added_by_operator.clone(),
        };
        let rows = held.rows.clone()?;
        splice_empty_array(&msgpack_of(&rowless)?, INSTRUMENTS_KEY, &rows.msgpack)
    });
    let response = Response::InstrumentLists(match venues {
        Some(named) => reply.of_venues(named),
        None => reply,
    });
    let spliced = lists.into_iter().collect::<Option<Vec<_>>>().and_then(|lists| {
        let mut array = msgpack_array_head(lists.len());
        lists.iter().for_each(|list| array.extend_from_slice(list));
        splice_empty_array(&msgpack_of(&response)?, VENUES_KEY, &array)
    });
    spliced.ok_or_else(|| Box::new(as_value(response, dir, venues)))
}

/// A list's `instruments` and a reply's `venues` as `rmp_serde` names them: a fixstr head (`0xa0` and the length), the
/// name. Each is followed by `0x90`, the empty array, in the value written with none.
const INSTRUMENTS_KEY: &[u8] = b"\xabinstruments";
const VENUES_KEY: &[u8] = b"\xa6venues";

/// `value`'s plain msgpack: its reply frame less its four reserved bytes and its magic.
fn msgpack_of(value: &impl serde::Serialize) -> Option<Vec<u8>> {
    use vike_hub_protocol::frame::{BodyCodec, encode_reply};
    encode_reply(BodyCodec::Msgpack, value).ok().map(|frame| frame[8..].to_vec())
}

/// `msgpack` with the empty array after its first `key` replaced by `array` (one whole msgpack array). `None` when the
/// key is not followed by an empty array. The pair cannot sit inside a string: `0x90` after an ASCII letter is no UTF-8.
fn splice_empty_array(msgpack: &[u8], key: &[u8], array: &[u8]) -> Option<Vec<u8>> {
    let at = msgpack
        .windows(key.len() + 1)
        .position(|w| w[..key.len()] == *key && w[key.len()] == 0x90)?;
    let value = at + key.len();
    Some([&msgpack[..value], array, &msgpack[value + 1..]].concat())
}

/// The head of a msgpack array of `n` elements, as `rmp` writes it (the shortest form).
fn msgpack_array_head(n: usize) -> Vec<u8> {
    match n {
        0..=15 => vec![0x90 | n as u8],
        16..=0xffff => [&[0xdc][..], &(n as u16).to_be_bytes()].concat(),
        _ => [&[0xdd][..], &(n as u32).to_be_bytes()].concat(),
    }
}

/// [`instrument_lists_msgpack`]'s `response`, which holds no kept list, with them: [`instrument_lists_verb`]'s value.
fn as_value(response: Response, dir: &Path, venues: Option<&[String]>) -> Response {
    match response {
        Response::InstrumentLists(reply) => {
            Response::InstrumentLists(with_kept_lists(reply, dir, venues))
        }
        other => other,
    }
}

/// `reply` with `dir`'s kept lists, kept to `venues` when it names them (`InstrumentListsReply::of_venues`).
fn with_kept_lists(
    mut reply: InstrumentListsReply,
    dir: &Path,
    venues: Option<&[String]>,
) -> InstrumentListsReply {
    reply.venues = parsed_kept_lists(dir, venues);
    match venues {
        Some(named) => reply.of_venues(named),
        None => reply,
    }
}

/// The two parts of the answer the settings database holds, read at each ask: the share splits of `venues` (`None`:
/// every venue; [`stock_splits`]), then the operator's own lists, in a reply with no kept list. No store answers none
/// of either; one that will not read is the refusal, in words. An instrument of a list that does not read is left out
/// and said at `error` with its cure; the rest is served.
fn settings_rows(
    settings: Option<&vike_secrets::CredentialStore>,
    venues: Option<&[String]>,
) -> Result<InstrumentListsReply, String> {
    let splits = stock_splits(settings, venues)?;
    let operator = match settings.and_then(vike_secrets::CredentialStore::location) {
        None => Vec::new(),
        Some(at) => {
            let (lists, unread) =
                vike_secrets::operator_instrument_list::read_operator_instrument_lists(
                    at.settings_dir(),
                )
                .map_err(|e| format!("the operator's own lists could not be read: {e}"))?;
            for row in &unread {
                let venue = row.venue.as_deref().unwrap_or_default();
                tracing::error!(
                    venue,
                    row = %row,
                    "an instrument of the operator's own list does not read, so it is left out and the rest is \
                     served: record the list again (`vike-backend catalog refresh {venue}`)"
                );
            }
            lists
                .into_iter()
                .map(|r| vike_catalog::InstrumentList {
                    venue: r.venue,
                    fetched: r.fetched,
                    qualifier: r.qualifier,
                    instruments: r.instruments,
                })
                .collect()
        }
    };
    Ok(InstrumentListsReply { venues: Vec::new(), operator, splits })
}

/// **The operator's share splits (`vike_secrets::stock_split`) of the venues whose kept list can carry a share**
/// (`vike_venues::venue_shares::shares_listed_for`; a word that names no venue keeps its splits), read now; none with
/// no settings store. An ask of `venues` (`None`: every venue) none of which can carry a share reads NOTHING (the
/// owner's yes of 2026-12-29: a binance run read the settings store at every ask, for no split), and a split of such a
/// venue is served to nobody, so a venue is answered the same splits whichever venues are asked beside it.
fn stock_splits(
    settings: Option<&vike_secrets::CredentialStore>,
    venues: Option<&[String]>,
) -> Result<Vec<vike_model::StockSplit>, String> {
    let shares = |word: &str| {
        vike_model::Venue::from_word(word).is_none_or(vike_venues::venue_shares::shares_listed_for)
    };
    if venues.is_some_and(|asked| !asked.iter().any(|word| shares(word))) {
        return Ok(Vec::new());
    }
    let Some(at) = settings.and_then(vike_secrets::CredentialStore::location) else {
        return Ok(Vec::new());
    };
    let mut splits = vike_secrets::stock_split::read_stock_splits(at.settings_dir())
        .map_err(|e| format!("the operator's share splits could not be read: {e}"))?;
    splits.retain(|split| shares(&split.venue));
    Ok(splits)
}

/// `Request::KeptRowsOfVenues` (the owner's "yes both" of 2026-11-19): for each asked venue, once and in the order
/// asked, its STAMP and, unless `known` holds that stamp, the rows and splits [`instrument_lists_verb`] answers it (its
/// kept list's instruments, its share splits) as msgpack, in one binary body
/// (`vike_datahub_client::proto::encode_kept_rows`). Refused in [`instrument_lists_verb`]'s words.
///
/// ⚠ **The stamp is DERIVED from the bytes it would answer**: the hex SHA-256 of the rows' own SHA-256 and the
/// splits' msgpack. So it moves with every writer and no writer has to move it: a refresh, the operator's rows and the
/// start's naming all write the file through [`write_list`], which drops the parsed list; a hand edit that moves the
/// file's length or time is read again at the next ask ([`parsed_kept`]); a split, whoever writes it
/// (`vike-trader data splits`, a refresh's Yahoo pass), is read at each ask. Equal bytes answer equal stamps, across a
/// restart too, so a reader's held rows are exactly what a fresh answer would carry. A list's rows are encoded and
/// hashed once per parse of its file, beside it in [`PARSED`], the bytes [`instrument_lists_msgpack`] answers too; each
/// ask encodes and hashes only its venues' splits.
///
/// `venue_rows_only` answers each list's venue's own rows ([`venue_own_rows`]: a `backtester`'s, row 9.3), encoded and
/// hashed at each ask and never held, so their stamp is their own.
///
/// **A venue `names` keys is answered only the rows its names are looked up in** (`vike_catalog::kept_rows_of_names`,
/// the owner's yes of 2026-12-29: a run of one symbol was handed its venue's ~2,200 rows, decoded by its hub's door and
/// again by its sandboxed child), found in the list held parsed here and encoded at each ask, its stamp their own.
///
/// ⚠ **Each word is answered once, found in a set** (a word this datahub does not know too: a newer reader's, answered
/// with no rows, as always), and a request is held to [`KEPT_ROWS_ASKED_MAX`] words before it reaches here
/// (`crates/vike-datahub/src/server/route.rs`'s `kept_rows_step`): one frame of fresh words cost a hash and a pass over
/// the splits each, and the dedup a pass over the answer each.
pub(crate) fn kept_rows_verb(
    dir: Option<&Path>,
    settings: Option<&vike_secrets::CredentialStore>,
    venues: &[String],
    known: &BTreeMap<String, String>,
    names: &BTreeMap<String, Vec<String>>,
    venue_rows_only: bool,
) -> Result<Vec<u8>, String> {
    use vike_datahub_client::proto::{KeptRowsOfVenue, encode_kept_rows, kept_msgpack};
    let dir = dir.ok_or_else(|| NO_PROJECT.to_string())?;
    let mut asked = std::collections::HashSet::new();
    let venues: Vec<String> =
        venues.iter().filter(|&v| asked.insert(v.as_str())).cloned().collect();
    let splits = stock_splits(settings, Some(venues.as_slice()))?;
    let held = parsed_kept(dir, roster(Some(&venues[..])), |held| {
        let named = names.get(&held.list.venue);
        if venue_rows_only || named.is_some() {
            let own =
                venue_rows_only.then(|| venue_own_rows(VenueInstrumentList::clone(&held.list)));
            let rows = &own.as_ref().unwrap_or(&held.list).instruments;
            let rows = match named {
                Some(names) => {
                    encoded_rows(&vike_catalog::kept_rows_of_names(rows, &held.list.venue, names))
                }
                None => encoded_rows(rows),
            };
            return (held.list.venue.clone(), rows.ok().map(Arc::new));
        }
        if held.rows.is_none() {
            held.rows = encoded_rows(&held.list.instruments).ok().map(Arc::new);
        }
        (held.list.venue.clone(), held.rows.clone())
    });
    let none = Arc::new(encoded_rows::<Instrument>(&[])?);
    let mut answer: Vec<KeptRowsOfVenue> = Vec::with_capacity(venues.len());
    for venue in &venues {
        // shortcut: a file whose `venue` names another venue (only a hand edit writes one) is answered under the venue
        // it names, the first such file alone, where the JSON verb keeps every one; a hand edit that does it is wrong
        // anyway.
        let rows = match held.iter().find(|(of, _)| of == venue) {
            Some((_, Some(rows))) => Arc::clone(rows),
            Some((_, None)) => {
                return Err(format!("the kept rows of `{venue}` could not be encoded"));
            }
            None => Arc::clone(&none),
        };
        let of_venue: Vec<&vike_model::StockSplit> =
            splits.iter().filter(|s| s.venue == *venue).collect();
        let split_bytes = kept_msgpack(&of_venue)?;
        let stamp = vike_hub_protocol::hash::sha256_hex(
            &[rows.digest.as_bytes(), split_bytes.as_slice()].concat(),
        );
        let changed = (known.get(venue) != Some(&stamp))
            .then(|| vike_data::EncodedKept { rows: rows.msgpack.clone(), splits: split_bytes });
        answer.push(KeptRowsOfVenue { venue: venue.clone(), stamp, changed });
    }
    Ok(encode_kept_rows(&answer))
}

/// What both verbs answer a datahub with no project folder.
const NO_PROJECT: &str = "this datahub resolved no project folder, so it keeps no instrument lists";

/// The most words a `KeptRowsOfVenues` request may ask, and the most stamps it may send in `known` (one per word it
/// asked): a reader asks each venue and provider it knows once, and four times this datahub's words leaves a newer
/// reader room. Past it the request is refused before anything is read
/// (`crates/vike-datahub/src/server/route.rs`'s `kept_rows_step`).
pub(crate) const KEPT_ROWS_ASKED_MAX: usize = 4 * vike_model::SeriesOrigin::WORDS.len();

/// `Request::RefreshInstrumentLists`: one venue, or every venue the lane serves (`None`).
pub(crate) fn refresh_instrument_lists_verb(
    dir: Option<&Path>,
    settings: Option<&vike_secrets::CredentialStore>,
    lane: Option<&CatalogLane>,
    venue: Option<&str>,
) -> Response {
    let Some(dir) = dir else {
        return Response::Error(NO_PROJECT.to_string());
    };
    let venues: Vec<String> = match (venue, lane) {
        (Some(v), _) => vec![v.to_string()],
        (None, Some(lane)) => lane.table().supported().iter().map(|v| (*v).to_string()).collect(),
        (None, None) => Vec::new(),
    };
    let now_ms = vike_model::now_ms();
    let settings_dir = settings.and_then(vike_secrets::CredentialStore::location);
    let settings_dir = settings_dir.as_ref().map(|at| at.settings_dir());
    Response::InstrumentListsRefreshed(
        venues.iter().map(|v| refresh_venue(dir, settings_dir, lane, v, now_ms)).collect(),
    )
}

#[path = "instrument_lists_tests.rs"]
#[cfg(test)]
mod instrument_lists_tests;
