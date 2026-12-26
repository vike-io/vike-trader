//! The Trade window's accounts: venue and account naming, the tier words, the seed, the rows.

use std::collections::HashMap;

use super::reasons::{NOT_LISTED_WHY, NOT_RUNNING_WHY};
use super::window::TradeWindowSources;
use vike_account_window::accounts::not_running_words;
use vike_execution::{CoreSnapshot, VenueBlock};
use vike_model::accounts::account_keys::{AccountRef, UNLABELLED_ACCOUNT_NAME};
use vike_model::{AccountTier, OrderStatus};
use vike_order_entry::trade_window::address::TradeWindowAddress;
use vike_order_entry::trade_window::{TradeWindowAccountPickerRow, TradeWindowStatusLineKind};
use vike_tradehub_client::node_words::{BackendNodeWords, BackendNodeWordsAccountLink};
use vike_tradehub_client::wire::{AccountDirectoryAccountWire, AccountDirectoryWire};

/// A new instrument for a window: the trader's pick, or the window's first-frame seed.
#[derive(Debug, Clone, PartialEq)]
pub struct TradeWindowPick {
    pub venue: String,
    /// The account label, `None` for the venue's default account.
    pub account: Option<String>,
    pub symbol: String,
}

/// A venue's name as the settings database spells it (`venue.title`, the owner's ruling of
/// 2026-09-30), else its key. `dir` is `None` before the node's first `Directory` reply and against
/// a node that predates the verb; the key is honest then, and nothing here invents a spelling.
pub(crate) fn venue_label<'a>(dir: Option<&'a AccountDirectoryWire>, venue: &'a str) -> &'a str {
    dir.and_then(|d| d.venues.iter().find(|v| v.name == venue))
        .and_then(|v| v.title.as_deref())
        .unwrap_or(venue)
}

/// What a picker row shows for an account: its label; else, when `unlabelled_at_venue` accounts of
/// its venue carry no label, the broker's own number (`venue_account_id`) so they can be told
/// apart; else "main".
pub(super) fn account_name(a: &AccountDirectoryAccountWire, unlabelled_at_venue: usize) -> &str {
    match (&a.label, &a.venue_account_id) {
        (Some(label), _) => label,
        (None, Some(book)) if unlabelled_at_venue > 1 => book,
        _ => UNLABELLED_ACCOUNT_NAME,
    }
}

/// Which running engine (an index into `blocks`) each database account runs, by account id; an
/// account the server does not run has no entry. An engine is found by the account's ROUTE KEY, the
/// routing answer (`VenueBlock::route_key`). When two accounts share that key (a venue's demo and
/// live books, both unlabelled — "twins": one venue, one label), the engine belongs to the one whose
/// tier its block names; if neither does (a node that names no tier), to the one with the lower id,
/// so the answer is stable.
///
/// Computed ONCE per frame for the whole directory (M-5 of the final review, slice B): asked per
/// account, the twin scan made the picker's rows quadratic in a list meant to reach fifty accounts
/// per venue — every Trade window, every frame, picker open or not.
pub(super) fn engines_run(
    dir: &AccountDirectoryWire,
    blocks: &[VenueBlock],
) -> HashMap<i64, usize> {
    let mut twins: HashMap<(&str, Option<&str>), Vec<&AccountDirectoryAccountWire>> =
        HashMap::new();
    for a in &dir.accounts {
        twins.entry((a.venue.as_str(), a.label.as_deref())).or_default().push(a);
    }
    let mut engines = HashMap::new();
    for ((venue, label), mut group) in twins {
        let Some(key) = TradeWindowAddress::parse(venue, label, "").and_then(|a| a.route_key())
        else {
            continue;
        };
        let Some(at) = blocks.iter().position(|b| b.route_key == key) else { continue };
        group.sort_by_key(|o| o.id);
        // The engine's tier in its own word (`AccountTier::as_str`); an engine that does not say
        // reads as `paper`.
        let word = blocks[at].tier.map_or(AccountTier::Paper.as_str(), AccountTier::as_str);
        let owner = group.iter().find(|o| o.tier == word).unwrap_or(&group[0]);
        engines.insert(owner.id, at);
    }
    engines
}

/// Why a listed account cannot be picked: `None` when the server runs it. A row the node names as
/// NOT RUNNING says the node's reason (`said`, decision 0156); any other unrun row says
/// [`NOT_RUNNING_WHY`].
pub(super) fn why_not(lists: bool, running: bool, said: Option<&str>) -> Option<&str> {
    if lists { (!running).then_some(said.unwrap_or(NOT_RUNNING_WHY)) } else { Some(NOT_LISTED_WHY) }
}

/// An account the node says it does NOT run, and why (decision 0156: an account runs at the tier
/// its row states, or not at all): one entry of `CoreSnapshot::not_running`, with the sentence the
/// window says for it ([`not_running_words`], the Account window's Trading cell's). Built once per
/// frame ([`not_running_rows`]), because a picker row and the strip BORROW the sentence.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TradeWindowNotRunningRow {
    /// The routing key the account's orders would carry (`TradeWindowAddress::route_key`), read once
    /// (`ArmingNotRunningView::account_key`): `None` for an account this build cannot name, which no window
    /// addresses.
    pub(crate) route_key: Option<AccountRef>,
    /// The tier its account row states; `None` when the node names none (no row).
    pub(crate) tier: Option<AccountTier>,
    /// The sentence: [`NOT_RUNNING_WHY`]'s words, then the TYPED block's (the node's own sentence
    /// only where it names no block).
    pub(crate) why: String,
}

/// [`TradeWindowNotRunningRow`]s for every account the snapshot names as not running.
pub(crate) fn not_running_rows(snapshot: &CoreSnapshot) -> Vec<TradeWindowNotRunningRow> {
    snapshot
        .not_running
        .iter()
        .map(|n| TradeWindowNotRunningRow {
            route_key: n.account_key(),
            tier: n.tier,
            why: not_running_words(n).2,
        })
        .collect()
}

/// The not-running entry for a directory account, by its route key alone (`CoreSnapshotWire::stopped_row`'s
/// rule): a tier change lists the account under its NEW tier while what else the window reads may
/// still carry the OLD one.
fn said_for<'a>(
    not_running: &'a [TradeWindowNotRunningRow],
    a: &AccountDirectoryAccountWire,
) -> Option<&'a TradeWindowNotRunningRow> {
    let key = TradeWindowAddress::parse(&a.venue, a.label.as_deref(), "")?.route_key()?;
    not_running.iter().find(|n| n.route_key == Some(key))
}

/// What a picker row says of a running account whose way to its venue is lost (`BackendNodeWords::lost`), its
/// block's typed key matched with the frame's lost rows.
fn lost_badge(words: &BackendNodeWords, route_key: AccountRef) -> Option<(&str, &str)> {
    match words.link_of(&route_key.into()) {
        BackendNodeWordsAccountLink::Lost(lost) => Some((lost.word, lost.why.as_str())),
        BackendNodeWordsAccountLink::Up | BackendNodeWordsAccountLink::NotKnown => None,
    }
}

/// The tier a database tier word reads as, for a row the server does not run. The wire carries the
/// word (decision 0091 §3); THIS is the edge where it becomes a tier, through the one parser
/// (`vike_model::AccountTier`, decision 0129). A word it refuses is `None` (drawn `MODE ?`), never
/// PAPER. (It was `mode_of_tier`, beside a `mode_of` that mapped an engine's own mode enum; with the
/// window's tier the one tier type, decision 0156, a running block's tier needs no mapping at all.)
fn tier_of(word: &str) -> Option<AccountTier> {
    word.parse().ok()
}

/// How the status strip reads an order's status. Every variant is named, so a new [`OrderStatus`] does not compile
/// until it is given a colour (it used to match the `as_str` words, and a new status fell silently to Info).
pub(crate) fn status_of(status: OrderStatus) -> TradeWindowStatusLineKind {
    match status {
        OrderStatus::Filled => TradeWindowStatusLineKind::Ok,
        OrderStatus::Rejected
        | OrderStatus::Denied
        | OrderStatus::Expired
        | OrderStatus::Liquidated => TradeWindowStatusLineKind::Error,
        OrderStatus::Initialized
        | OrderStatus::Submitted
        | OrderStatus::Accepted
        | OrderStatus::Triggered
        | OrderStatus::PartiallyFilled
        | OrderStatus::Canceled
        | OrderStatus::PendingCancel
        | OrderStatus::Emulated
        | OrderStatus::Released => TradeWindowStatusLineKind::Info,
    }
}

/// A new window's instrument: the most recently used window's, else the backend's primary market
/// on the PRIMARY engine's own account (spec §3.11; C1). `None` while there is nothing honest to
/// open: before the node has named a primary market, while it publishes no primary BLOCK (a core
/// that faulted while publishing, the observer's placeholder).
///
/// ⚠ The account is the primary block's, read from its typed route key. A node whose primary engine is a
/// labelled account runs NO default account on that venue, so a window on "default" there would
/// name a book the server does not run (`vike_order_entry::dispatch::tradable` refuses it). Without the block
/// the account is unknown, and a seed that guessed "default" would stay there after the real,
/// perhaps labelled, primary appeared.
pub(crate) fn seed(
    snapshot: &CoreSnapshot,
    last: Option<&TradeWindowPick>,
) -> Option<TradeWindowPick> {
    if let Some(last) = last {
        return Some(last.clone());
    }
    // The snapshot's venue is typed: none said (a placeholder) seeds nothing.
    let venue = snapshot.venue?;
    if snapshot.symbol.is_empty() {
        return None;
    }
    let primary = snapshot.portfolio.venues.first().filter(|b| b.venue == venue)?;
    Some(TradeWindowPick {
        venue: venue.word().to_owned(),
        account: primary.route_key.label.text().map(str::to_string),
        symbol: snapshot.symbol.as_str().to_owned(),
    })
}

/// The lane-twin row's `picker_name` (`vike_venues::LANE_TWINS`) for `engine`, when it is its venue's
/// lane twin: the table's label AND a mount symbol on the twin's lane, the door's own test (an operator's
/// account spelling the label elsewhere is not it). The twin is derived in memory over the default
/// account's row, so no directory row names it: the picker lists its engine as an unclaimed block.
fn lane_twin_name(engine: &VenueBlock, label: Option<&str>) -> Option<&'static str> {
    let twin = vike_venues::lane_twin(engine.venue.word())?;
    if label != Some(twin.label) || !twin.on_lane(&engine.symbol) {
        return None;
    }
    Some(twin.picker_name)
}

/// The venue · account picker's rows (spec §3.3): the settings database's accounts on every venue
/// that lists the instrument, running or not, plus any engine the server runs that no database row
/// claims; against a node with no `Directory` the snapshot's running accounts alone, by their keys.
/// The default account first within each venue, venues in the order they first appear. Linear in
/// the directory: every per-venue answer is counted once per frame ([`engines_run`], M-5).
pub(super) fn account_rows<'a>(
    src: &TradeWindowSources<'a>,
) -> Vec<TradeWindowAccountPickerRow<'a>> {
    let blocks = &src.snapshot.portfolio.venues;
    let mut rows: Vec<TradeWindowAccountPickerRow<'a>> = Vec::new();
    let mut claimed = vec![false; blocks.len()];
    if let Some(dir) = src.directory {
        let engines = engines_run(dir, blocks);
        // Each venue's unlabelled accounts, counted once: per row it would be quadratic in a list
        // that is meant to reach fifty accounts per venue.
        let mut unlabelled_at: Vec<(&str, usize)> = Vec::new();
        for a in dir.accounts.iter().filter(|a| a.label.is_none()) {
            match unlabelled_at.iter().position(|(v, _)| *v == a.venue) {
                Some(k) => unlabelled_at[k].1 += 1,
                None => unlabelled_at.push((&a.venue, 1)),
            }
        }
        for a in &dir.accounts {
            let at = engines.get(&a.id).copied();
            if let Some(i) = at {
                claimed[i] = true;
            }
            let opens = src.opens(&a.venue);
            let unlabelled =
                unlabelled_at.iter().find(|(v, _)| *v == a.venue).map_or(0, |(_, n)| *n);
            rows.push(TradeWindowAccountPickerRow {
                venue: &a.venue,
                venue_label: venue_label(Some(dir), &a.venue),
                product: if opens.is_some() { src.product(&a.venue) } else { "" },
                account: a.label.as_deref(),
                symbol: opens.unwrap_or(""),
                name: account_name(a, unlabelled),
                mode: at.map_or_else(|| tier_of(&a.tier), |i| blocks[i].tier),
                why_not: why_not(
                    opens.is_some(),
                    at.is_some(),
                    said_for(src.not_running, a).map(|n| n.why.as_str()),
                ),
                lost: at.and_then(|i| lost_badge(src.node_words, blocks[i].route_key)),
            });
        }
    }
    for (b, _) in blocks.iter().zip(&claimed).filter(|(_, c)| !**c) {
        let opens = src.opens(b.venue.word());
        // A row's account is a ROUTING answer (picking the row addresses orders to it), so it is
        // read from the route key, as `seed` reads it. A block whose label did not survive the wire
        // (the observe bridge drops a malformed one and keeps the route key) offers no row: shown
        // as "main" it would address the default account. The block's label is kept only when it
        // is the route key's.
        let routed = b.route_key.label;
        if b.account.unwrap_or_default() != routed {
            continue;
        }
        let label = routed.text();
        rows.push(TradeWindowAccountPickerRow {
            venue: b.venue.word(),
            venue_label: venue_label(src.directory, b.venue.word()),
            product: if opens.is_some() { src.product(b.venue.word()) } else { "" },
            account: label,
            symbol: opens.unwrap_or(""),
            name: lane_twin_name(b, label).or(label).unwrap_or(UNLABELLED_ACCOUNT_NAME),
            mode: b.tier,
            why_not: opens.is_none().then_some(NOT_LISTED_WHY),
            lost: lost_badge(src.node_words, b.route_key),
        });
    }
    let mut venues: Vec<&str> = Vec::new();
    for r in &rows {
        if !venues.contains(&r.venue) {
            venues.push(r.venue);
        }
    }
    rows.sort_by_key(|r| (venues.iter().position(|v| *v == r.venue), r.account.is_some()));
    rows
}
