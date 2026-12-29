//! **What a `backtester` is answered where another role's answer carries the operator's own** (the research cloud's
//! rows 9.3 and 9.4; decision 0288's amendment of 2026-12-11). The command table
//! (`vike_datahub_client::proto::command_roles`) decides WHICH verbs a `backtester` may send; [`answer`] decides what
//! eleven of them answer it, cut ON THE SERVER, so a client that cuts nothing shows no more:
//!
//! - **the store's catalog** (`ListSeries`, `Inventory`, `InventoryOf`): the market series alone. An account series
//!   (fills, orders, funding payments, equity, forecasts: `vike_model::StorePlane::Account`) is the operator's own
//!   activity, every read of which the table closes to a `backtester`; until this row only the readers withheld it, on the client
//!   (`crates/vike-mcp/src/data_tools.rs`'s `series_answer`, `vike-trader data history ls`). `Coverage` lines up the tick
//!   kinds alone (`vike_data::store::coverage::TICK_KINDS`, every one a market kind), so no plane is cut from it.
//! - **the venues' kept instrument lists** (`InstrumentLists`, `InstrumentListsOfVenues`, `KeptRowsOfVenues`): no row
//!   the operator added by hand, no name such a row lent, and none of the operator's own credentialed lists
//!   (`crate::instrument_lists::venue_instrument_lists`).
//! - **`VenueCatalog`**: from what the server holds, never the venue (`super::venue_catalog`'s
//!   `held_venue_catalog_verb`, which carries the refresh rule).
//! - **a series named by its id or its kind** (`SeriesFacts`, `SeriesGaps`, `SeriesDays`): an account kind is refused
//!   (`RefusalDatahub::BacktesterAccountSeries`), whatever the box's rule, so a guessed `(venue, symbol)` reads no first
//!   or last fill, row count or gap of the operator's own. The other reads of this role name a fixed market kind
//!   (`LoadBars` bars, `PropertiesAsOf` and `ScanProperties` properties, `TradeOrdinal` trades, each scan its own), so none reaches an account
//!   series.
//!
//! **Nothing listed that the connection's rule closes** (`config.backtester_closed_data`, the owner's question of
//! 2026-12-14: why see a closed source at all): the catalog, the coverage report and the kept lists leave out a closed
//! kind's and a closed provider's series, rows and lists, by the one decision every read is judged by
//! (`vike_datahub_client::data_rule`'s `lists`, `lists_venue`, `coverage_listed`). A read that names one is still
//! refused by the loop (`vike_datahub_client::data_rule::judge`): a profile can name what it was never listed.
//!
//! Every other verb of a `backtester`, and every verb of every other role and of a key-less server, is answered by
//! `super::route`'s `dispatch`, unchanged.

use vike_data::{HistoryStore, SeriesId};
use vike_datahub_client::data_rule::{coverage_listed, lists, lists_venue};
use vike_datahub_client::proto::{Request, Response, request_kind};
use vike_datahub_client::refusals::RefusalDatahub;
use vike_hub_protocol::access::Role;
use vike_model::{DataRule, StoreKindId, StorePlane};

use super::connection::ServerLanes;
use super::route::{kept_rows_step, store_refused};
use super::step::Step;
use super::venue_catalog::held_venue_catalog_verb;
use crate::instrument_lists::{instrument_lists_verb, venue_instrument_lists};

/// `role`'s answer to `request` where a `backtester`'s differs (the module doc's eleven verbs), `None` where it does
/// not: `dispatch` answers that. `rule` is the connection's (`vike_datahub_client::data_rule::connection_rule`).
pub(super) fn answer(
    role: Option<Role>,
    rule: &DataRule,
    request: &Request,
    store: &dyn HistoryStore,
    lanes: &ServerLanes,
) -> Option<Step> {
    if role != Some(Role::Backtester) {
        return None;
    }
    let (dir, settings) = (lanes.instruments.as_deref(), lanes.settings_store.as_ref());
    let listed = |id: &SeriesId| id.kind.plane() == StorePlane::Market && lists(rule, id);
    let response = match request {
        Request::ListSeries => match store.list_series() {
            Ok(series) => Response::SeriesList(series.into_iter().filter(listed).collect()),
            Err(e) => store_refused(&e),
        },
        Request::Inventory => match store.inventory() {
            Ok(rows) => {
                Response::Inventory(rows.into_iter().filter(|(id, _)| listed(id)).collect())
            }
            Err(e) => store_refused(&e),
        },
        Request::InventoryOf { kinds, venues } => match store.inventory_of(kinds, venues) {
            Ok(rows) => {
                Response::Inventory(rows.into_iter().filter(|(id, _)| listed(id)).collect())
            }
            Err(e) => store_refused(&e),
        },
        Request::Coverage => match store.coverage_report() {
            Ok(report) => Response::Coverage(coverage_listed(rule, report)),
            Err(e) => store_refused(&e),
        },
        Request::InstrumentLists => {
            open_venues(rule, venue_instrument_lists(instrument_lists_verb(dir, settings, None)))
        }
        Request::InstrumentListsOfVenues { venues } => {
            let kept = instrument_lists_verb(dir, settings, Some(venues.as_slice()));
            open_venues(rule, venue_instrument_lists(kept))
        }
        Request::KeptRowsOfVenues { venues, known, names } => {
            let venues: Vec<String> =
                venues.iter().filter(|venue| lists_venue(rule, venue)).cloned().collect();
            return Some(kept_rows_step(lanes, &venues, known, names, true));
        }
        Request::VenueCatalog { venue } => {
            held_venue_catalog_verb(venue, lanes.catalog.as_deref(), dir)
        }
        Request::SeriesFacts { id } | Request::SeriesGaps { id }
            if id.kind.plane() != StorePlane::Market =>
        {
            account_refused(request, id.kind)
        }
        Request::SeriesDays { kind: Some(kind), .. } if kind.plane() != StorePlane::Market => {
            account_refused(request, *kind)
        }
        _ => return None,
    };
    Some(Step::reply(response))
}

/// A `backtester`'s read of an account kind's series, refused by id: nothing is read.
fn account_refused(request: &Request, kind: StoreKindId) -> Response {
    let verb = request_kind(request);
    Response::Refused(RefusalDatahub::BacktesterAccountSeries { verb, kind }.into())
}

/// `response` (a kept-lists answer) without a venue `rule` closes: its list and its share splits.
fn open_venues(rule: &DataRule, response: Response) -> Response {
    match response {
        Response::InstrumentLists(mut reply) => {
            reply.venues.retain(|list| lists_venue(rule, &list.venue));
            reply.splits.retain(|split| lists_venue(rule, &split.venue));
            Response::InstrumentLists(reply)
        }
        other => other,
    }
}
