//! **The `trade` plane's row renderer — one implementation per row type, each a human table and a
//! flat JSON form.** `crate::cmd::trade::order`'s `ls` was this module's first caller
//! ([`OrderRow`]/[`order_rows`]/[`rows_table`]/[`rows_json`]); `crate::cmd::trade::position`'s `ls`
//! ([`PositionRow`]) and `crate::cmd::trade::strategy`'s `ls` ([`MountRow`]) are Task 6's siblings,
//! each reusing the same SHAPE (a projector feeding a `*_table`/`*_json` pair) rather than growing a
//! per-verb renderer — the same "one implementation, not a family of near-identical ones" argument
//! `crate::cmd::trade::selector`'s own doc makes for the book grammar.
//!
//! # The JSON form is FLAT
//!
//! A top-level ARRAY, one object per row, each row carrying its OWN `venue` and (where the row type
//! has one) `account` — never a nested `{"venue": {"orders": [...]}}` shape. A consumer scripting
//! against this must not have to infer which book a row belongs to from its position in a tree.
//!
//! ⚠ **An [`OrderRow`]'s `account` comes off [`OrderViewWire::account`], whose ABSENCE says two
//! things**: the default account, or a node that predates the field. [`order_account`] tells them
//! apart by the tell that field's doc names, and a row it cannot attribute says so
//! ([`OrderRow::account_known`]), so a `null` beside `account_known: false` is never read as the
//! default account. The order's bare `venue` string cannot stand in for it: two accounts of one venue
//! publish IDENTICAL `venue` strings and different `route_key`s on their
//! [`vike_tradehub_client::wire::VenueBlockWire`]s. The `account` key is present on every row —
//! `null` rather than omitted — because a machine reader must not have to treat "no account" and
//! "this reader forgot to ask" as the same silence.
//!
//! A position lives inside a [`VenueBlockWire`], and that block carries `account`, so
//! [`position_rows`] has no such ambiguity: see [`PositionRow`]'s own doc.
//!
//! # An empty result is an empty array and a surviving header, never an error
//!
//! Every `*_table` function prints its header row even over zero rows; every `*_json` function
//! serializes zero rows as `[]`. Neither is a special case in the code — an empty row slice runs the
//! same rendering path as a populated one.
//!
//! # An aggregate is a rendering, never a row
//!
//! [`positions_table`] appends a Σ-marked total line when it has rows to sum; [`positions_json`]
//! never does, on the same "flat, self-describing rows" argument above — a total row would be a row
//! with no `symbol`, and a human table's total must never share its VENUE/ACCOUNT columns with a real
//! row's, or a summed number reads as one more book's balance. [`MountRow`] carries nothing that
//! sums to a figure with the same failure mode, so [`mounts_table`] has no aggregate at all.

use vike_errors::HubKey;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{Named, OrderAttributes, OrderStatus, OrderStopAdjust, OrderStopAdjustTo, Venue};
use vike_tradehub_client::wire::{
    CoreSnapshotWire, OrderEmulationViewWire, OrderHeldViewWire, OrderReleasePriceWire,
    OrderReleaseViewWire, OrderReleaseWire, OrderViewWire,
};

use super::selector::Book;
use super::{opt_number, side_word};
use vike_utility::number_text::format_number;

pub(super) mod mounts;
pub(super) mod positions;

#[cfg(test)]
use mounts::{mount_mode, mount_rows, mounts_json, mounts_table};
#[cfg(test)]
use positions::{PositionRow, position_rows, positions_json, positions_table};
#[cfg(test)]
use vike_tradehub_client::wire::{MountViewWire, PositionViewWire};
#[cfg(test)]
use vike_tradehub_client::wire::{StrategyStatusWire, VenueBlockWire};

/// One row of the rendered order set — the flat, JSON-friendly projection [`rows_table`] and
/// [`rows_json`] share.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OrderRow {
    pub order_client_id: String,
    pub venue: String,
    /// The labelled account the order rests in, as the wire read it; `None` for the default account, or for one the
    /// frame cannot name, which [`Self::account_known`] tells apart.
    pub account: Option<AccountLabel>,
    /// Whether the frame says whose order this is ([`order_account`]). `false` only on a node that
    /// predates `OrderViewWire::account`.
    pub account_known: bool,
    pub symbol: String,
    pub side: &'static str,
    pub qty: f64,
    pub order_type: String,
    pub price: Option<f64>,
    /// The order's status as the node named it (a word this build does not read kept, NOT terminal); `None` on a row
    /// the node HOLDS ([`held_row`]), shown as [`HELD`].
    pub status: Option<Named<OrderStatus>>,
    pub filled_qty: f64,
    /// WHY the node refused the order, as it travels (`OrderViewWire::error`), which the table puts into words
    /// (SPEC_NO_TEXT §5: an order carries no words of its own). `None` for an order that was not refused and from
    /// a producer that states none. A gate veto has no order row at all, so it never shows here.
    pub error: Option<vike_errors::ErrorCode>,
    /// WHEN the node sends an order it HOLDS (`OrderHeldViewWire::release`, with the venue its price condition
    /// reads, `OrderHeldViewWire::release_venue`, folded back in); on an order at a venue, the time release that
    /// venue holds itself (`OrderViewWire::release`). `None` on every other order.
    pub release: Option<OrderReleaseWire>,
    /// Why a HELD order whose time came still waits (`OrderHeldViewWire::waiting`: no fresh price), in the
    /// node's words; never in [`Self::error`], which is a refusal's. `None` on every other row.
    pub waiting: Option<String>,
    /// A trailing order's trail (`OrderViewWire::trail`); `None` on every other kind, whose row keeps its bytes.
    pub trail: Option<f64>,
    /// A trailing order's trail as a percent (`OrderViewWire::trail_percent`), in place of [`Self::trail`].
    pub trail_percent: Option<f64>,
    /// A trailing-limit order's limit offset (`OrderViewWire::limit_offset`).
    pub limit_offset: Option<f64>,
    /// A trailing order's activation, its trigger price; `None` on every other kind (a stop's trigger is not this).
    pub activation: Option<f64>,
    /// A resting limit order's attributes (`OrderViewWire::attributes`).
    pub attributes: Option<OrderAttributes>,
    /// A resting stop's adjustment not yet made (`OrderViewWire::adjust`).
    pub adjust: Option<OrderStopAdjust>,
    /// The quantity the order shows at its venue (`OrderViewWire::display_quantity`); only zero (HIDDEN) is said.
    pub display_quantity: Option<f64>,
    /// The emulated order this one is the live CHILD of (`OrderEmulationViewWire::child`, decision 0275): the plain
    /// limit a chase or an iceberg keeps resting. `None` on every other row.
    pub child_of: Option<String>,
}

impl OrderRow {
    /// The STATUS cell: the node's word, [`HELD`] for a row the node holds.
    pub(crate) fn status_word(&self) -> String {
        self.status.as_ref().map_or_else(|| HELD.to_string(), ToString::to_string)
    }

    /// The ACCOUNT the row names, as the JSON and the table print it: the label, `DEFAULT` for a node that wrote that
    /// word; `None` for the default account (or one the frame cannot name).
    fn account_word(&self) -> Option<String> {
        self.account.as_ref().map(ToString::to_string)
    }

    /// The refusal as a person reads it, in the words of the catalog `key` picks (`vike_errors_table::shown_of`):
    /// [`Self::error`]'s words; `None` without one.
    fn refusal_words(&self, key: HubKey) -> Option<String> {
        self.error.as_ref().map(|e| vike_errors_table::shown_of(key, e))
    }

    /// A HELD row's last cell: what it waits for ([`held_words`]), then its terms ([`Self::terms`]) when it states
    /// any, then why it still waits when the node says (`waiting: <words>`, `OrderHeldViewWire::waiting`). `None` on
    /// a row at a venue. The ONE rendering `trade order ls` and the REPL's `orders` share.
    pub(crate) fn held_cell(&self) -> Option<String> {
        let release = self.release.as_ref().filter(|_| self.status.is_none())?;
        let mut cell = held_words(release);
        if let Some(terms) = self.terms() {
            cell.push(' ');
            cell.push_str(&terms);
        }
        if let Some(why) = &self.waiting {
            cell.push_str("; waiting: ");
            cell.push_str(why);
        }
        Some(cell)
    }

    /// A RESTING order's terms past its price, in the words the order tables share: a trailing order's
    /// (`trail=<price>` or `trail=<p>%`, then `offset=` and `activation=` when it states them), a limit order's
    /// attributes and a stop's adjustment ([`attribute_words`]), `hidden` for a display of zero, and the time
    /// release its venue holds (`releases at <t>`). `None` when it states none, so a plain row keeps its bytes.
    pub(crate) fn terms(&self) -> Option<String> {
        let mut words = Vec::new();
        let trail = match (self.trail, self.trail_percent) {
            (Some(t), _) => Some(format_number(t)),
            (None, Some(p)) => Some(format!("{}%", format_number(p))),
            (None, None) => None,
        };
        if let Some(trail) = trail {
            words.push(format!("trail={trail}"));
            for (word, v) in [("offset", self.limit_offset), ("activation", self.activation)] {
                if let Some(v) = v {
                    words.push(format!("{word}={}", format_number(v)));
                }
            }
        }
        words.extend(attribute_words(self.attributes.as_ref(), self.adjust.as_ref()));
        // an iceberg's slice above zero says nothing new, so its row keeps its bytes
        if self.display_quantity == Some(0.0) {
            words.push("hidden".to_string());
        }
        if self.status.is_some()
            && let Some(r) = &self.release
        {
            // a venue holds a TIME release only: a price condition is always the node's to hold
            words
                .push(format!("releases at {}", vike_model::time::epoch_ms_to_utc_timestamp(r.at)));
        }
        (!words.is_empty()).then(|| words.join(" "))
    }
}

/// A limit order's attributes (`all-or-none`, `sweep-to-fill`, `discretion=<d>`) and a stop's adjustment
/// (`adjust at <x> to stop <s>`, `to stop-limit <s> limit <l>`, `to trailing from <s> by <t>` or `<p>%`), one
/// entry each, in the words the order tables and the preview line share; empty when it states none.
pub(crate) fn attribute_words(
    attributes: Option<&OrderAttributes>,
    adjust: Option<&OrderStopAdjust>,
) -> Vec<String> {
    let mut words = Vec::new();
    if let Some(a) = attributes {
        for (on, word) in [(a.all_or_none, "all-or-none"), (a.sweep_to_fill, "sweep-to-fill")] {
            if on {
                words.push(word.to_string());
            }
        }
        if let Some(d) = a.discretionary_amount {
            words.push(format!("discretion={}", format_number(d)));
        }
    }
    if let Some(adj) = adjust {
        let to = match adj.to {
            OrderStopAdjustTo::Stop { stop } => format!("stop {}", format_number(stop)),
            OrderStopAdjustTo::StopLimit { stop, limit } => {
                format!("stop-limit {} limit {}", format_number(stop), format_number(limit))
            }
            OrderStopAdjustTo::Trailing { stop, trail, trail_percent } => {
                let by = trail
                    .map(format_number)
                    .or_else(|| trail_percent.map(|p| format!("{}%", format_number(p))))
                    .unwrap_or_default();
                format!("trailing from {} by {by}", format_number(stop))
            }
        };
        words.push(format!("adjust at {} to {to}", format_number(adj.at)));
    }
    words
}

/// Project `snap`'s orders into rows, optionally narrowed to one `book`'s venue and/or one `symbol`
/// (case-insensitive, exact match — the same rule `crate::cmd::trade`'s own REPL tables use). The orders the
/// node HOLDS until a release follow, status `HELD` ([`held_row`]); a held bracket exit stays out, as before.
///
/// ⚠ **The book filter narrows by VENUE only**: a bare venue lists every account of it, each row naming
/// its own. A book that names an account narrows further in `crate::cmd::trade::order`'s `run_ls`,
/// over these rows.
pub(crate) fn order_rows(
    key: HubKey,
    snap: &CoreSnapshotWire,
    book: Option<&Book>,
    symbol: Option<&str>,
) -> Vec<OrderRow> {
    // The operator's book and symbol are display filters over the words the frame's values print as.
    let shown = |venue: &Named<Venue>, symbol_name: &str| {
        book.is_none_or(|b| venue.to_string().eq_ignore_ascii_case(&b.venue))
            && symbol.is_none_or(|s| symbol_name.eq_ignore_ascii_case(s))
    };
    let held = snap
        .held_exits
        .iter()
        .filter(|h| h.release.is_some() && shown(&h.venue, h.symbol.as_str()));
    snap.orders
        .iter()
        .filter(|o| shown(&o.venue, o.symbol.as_str()))
        .map(|o| order_row(snap, o))
        .chain(held.map(|h| held_row(key, h)))
        .collect()
}

/// An order the node HOLDS until its release, as a row: status `HELD`, nothing filled, the release beside it
/// with the venue its price condition reads folded back in, and its terms. A node that writes the release names
/// accounts, so the row's account is known (absent = the default one).
pub(crate) fn held_row(key: HubKey, h: &OrderHeldViewWire) -> OrderRow {
    OrderRow {
        order_client_id: super::said(h.order_client_id),
        venue: h.venue.to_string(),
        account: h.account,
        account_known: true,
        symbol: h.symbol.to_string(),
        side: side_word(h.side),
        qty: h.qty,
        order_type: h.order_type.to_string(),
        price: h.price.or(h.trigger_price),
        status: None,
        filled_qty: 0.0,
        release: h.release.as_ref().map(|r| release_of(r, h.release_venue.as_ref())),
        waiting: h.waiting_words(key),
        trail: None,
        trail_percent: h.trail_percent,
        limit_offset: None,
        activation: None,
        attributes: h.attributes,
        adjust: h.adjust,
        display_quantity: h.display_quantity,
        child_of: None,
        error: None,
    }
}

/// The status word of an order the node holds ([`held_row`]).
pub(crate) const HELD: &str = "HELD";

/// A row's release in the shape [`held_words`] and the `--json` row read ([`OrderReleaseWire`], the request's): the
/// wire's lenient view with the venue its price condition reads folded back in.
fn release_of(r: &OrderReleaseViewWire, venue: Option<&Named<Venue>>) -> OrderReleaseWire {
    OrderReleaseWire {
        at: r.at,
        price: r.price,
        symbol: r.symbol.map(|s| s.to_string()),
        venue: venue.map(ToString::to_string),
    }
}

/// `held until <instant>`, with the price condition when it states one (and its symbol when it reads another than
/// the order's own); `releases at <instant> once <SYMBOL> on <venue> is at or above <price>` when the condition
/// reads another venue ([`OrderReleaseWire::venue`]): what a held order waits for, in the words the order tables and
/// the preview line share.
pub(crate) fn held_words(r: &OrderReleaseWire) -> String {
    let at = vike_model::time::epoch_ms_to_utc_timestamp(r.at);
    let (side, px) = match r.price {
        None => return format!("held until {at}"),
        Some(OrderReleasePriceWire::Above(px)) => ("above", format_number(px)),
        Some(OrderReleasePriceWire::Below(px)) => ("below", format_number(px)),
    };
    match &r.venue {
        // a price read on another venue names its symbol (the doors refuse one that does not)
        Some(venue) => format!(
            "releases at {at} once {} on {venue} is at or {side} {px}",
            r.symbol.as_deref().unwrap_or("the price")
        ),
        None => {
            let of = r.symbol.as_deref().map(|s| format!(" of {s}")).unwrap_or_default();
            format!("held until {at} and the price{of} at or {side} {px}")
        }
    }
}

/// Whose book `o` rests in, as the frame says it, by the rule of `OrderViewWire::account`'s doc:
/// `Some(Some(label))` a labelled account, `Some(None)` the default one, `None` the frame cannot say.
///
/// A named order is that account's. An unnamed one is the default account's once any block carries a
/// `tier` (presence, not value: such a node names its orders' accounts, and a tier word this build does not read is
/// still present); on a node older than that it is the account of the one block its venue has (the two venues compared
/// typed), and with several it is UNKNOWN, never the default.
fn order_account(snap: &CoreSnapshotWire, o: &OrderViewWire) -> Option<Option<AccountLabel>> {
    if o.account.is_some() || snap.venues.iter().any(|b| b.tier.is_some()) {
        return Some(o.account);
    }
    let mut blocks = snap.venues.iter().filter(|b| b.venue == o.venue);
    match (blocks.next(), blocks.next()) {
        (Some(only), None) => Some(only.account),
        _ => None,
    }
}

/// An order at a venue, as a row (`trade order ls` and the REPL's `orders` both read one).
pub(crate) fn order_row(snap: &CoreSnapshotWire, o: &OrderViewWire) -> OrderRow {
    let account = order_account(snap, o);
    OrderRow {
        order_client_id: super::said(o.order_client_id),
        venue: o.venue.to_string(),
        account: account.flatten(),
        account_known: account.is_some(),
        symbol: o.symbol.to_string(),
        side: side_word(o.side),
        qty: o.qty,
        order_type: o.order_type.to_string(),
        price: o.price,
        status: Some(o.status),
        filled_qty: o.filled_qty,
        // a live code of the kept words, for this one render (`OrderViewWire::error`)
        error: o.error.as_ref().map(vike_errors::KeptError::code),
        release: o.release.as_ref().map(|r| release_of(r, None)),
        waiting: None,
        trail: o.trail,
        trail_percent: o.trail_percent,
        limit_offset: o.limit_offset,
        activation: o.trigger_price.filter(|_| o.trail.is_some() || o.trail_percent.is_some()),
        attributes: o.attributes,
        adjust: o.adjust,
        display_quantity: o.display_quantity,
        // O-1: the child's key against the order's, both the frame's (one table's), compared as keys.
        child_of: snap
            .emulated_orders
            .iter()
            .find(|e| e.child == Some(o.order_client_id))
            .map(|e| super::said(e.id)),
    }
}

/// The ACCOUNT cell: the label, `-` for the default account as every table of this plane prints it,
/// `?` for an order the frame cannot attribute.
fn account_cell(r: &OrderRow) -> String {
    r.account_word().unwrap_or_else(|| if r.account_known { "-" } else { "?" }.to_string())
}

/// The human table form. The header row survives an empty `rows` — an operator asking "what is
/// working" must see the COLUMNS even when the answer is "nothing", never a blank screen.
pub(crate) fn rows_table(key: HubKey, rows: &[OrderRow]) -> String {
    let w_order_client_id =
        col_width("ORDER_CLIENT_ID", rows.iter().map(|r| r.order_client_id.as_str()));
    let w_venue = col_width("VENUE", rows.iter().map(|r| r.venue.as_str()));
    let accounts: Vec<String> = rows.iter().map(account_cell).collect();
    let statuses: Vec<String> = rows.iter().map(OrderRow::status_word).collect();
    let w_account = col_width("ACCOUNT", accounts.iter().map(String::as_str));
    let w_symbol = col_width("SYMBOL", rows.iter().map(|r| r.symbol.as_str()));
    let w_side = col_width("SIDE", rows.iter().map(|r| r.side));
    let w_type = col_width("TYPE", rows.iter().map(|r| r.order_type.as_str()));
    let w_status = col_width("STATUS", statuses.iter().map(String::as_str));
    // A v2 id's words beside it (`describe.rs`'s `order_client_id_words`; the ACCOUNT column names the label), a column only a
    // table holding one has: a table of v1 or foreign ids reads as it always did.
    let words: Vec<Option<String>> = rows
        .iter()
        .map(|r| super::describe::order_client_id_words(&r.order_client_id, None))
        .collect();
    let w_words = words
        .iter()
        .any(Option::is_some)
        .then(|| super::width_of("WORDS", words.iter().flatten().map(String::as_str), None));
    let lead = |order_client_id: &str, said: Option<&str>| match w_words {
        None => format!("{order_client_id:<w_order_client_id$}"),
        Some(w) => format!("{order_client_id:<w_order_client_id$} {:<w$}", said.unwrap_or("-")),
    };

    let mut out = format!(
        "{} {:<w_venue$} {:<w_account$} {:<w_symbol$} {:<w_side$} {:>10} {:<w_type$} \
         {:>10} {:<w_status$} {:>10}",
        lead("ORDER_CLIENT_ID", Some("WORDS")),
        "VENUE",
        "ACCOUNT",
        "SYMBOL",
        "SIDE",
        "QTY",
        "TYPE",
        "PRICE",
        "STATUS",
        "FILLED"
    );
    out.push_str(" REASON");
    if rows.is_empty() {
        out.push_str("\n  (none)");
        return out;
    }
    for (((r, said), account), status) in rows.iter().zip(&words).zip(&accounts).zip(&statuses) {
        out.push('\n');
        out.push_str(&format!(
            "{} {:<w_venue$} {:<w_account$} {:<w_symbol$} {:<w_side$} {:>10} \
             {:<w_type$} {:>10} {:<w_status$} {:>10}",
            lead(&r.order_client_id, said.as_deref()),
            r.venue,
            account,
            r.symbol,
            r.side,
            format_number(r.qty),
            r.order_type,
            opt_number(&r.price),
            status,
            format_number(r.filled_qty),
        ));
        out.push(' ');
        let refusal = r.refusal_words(key);
        // An emulated order's live child names its parent first (the EMULATED block lists the parent).
        if let Some(parent) = &r.child_of {
            out.push_str("child of ");
            out.push_str(parent);
            if refusal.is_none() && r.terms().is_none() {
                continue;
            }
            out.push_str("; ");
        }
        // A held order has no venue words yet: what it waits for goes in their place, and why it
        // still waits when the node says.
        if let Some(cell) = r.held_cell() {
            out.push_str(&cell);
            continue;
        }
        // Free text from a venue: one line per order, whatever it sent, after the refusal's id when it has one.
        let one_line = refusal.as_deref().unwrap_or("-").replace(['\r', '\n'], " ");
        // A resting order's terms lead the cell (a trailing order's price column is empty: it states none).
        if let Some(terms) = r.terms() {
            out.push_str(&terms);
            if refusal.is_some() {
                out.push_str("; ");
                out.push_str(&one_line);
            }
            continue;
        }
        out.push_str(&one_line);
    }
    out
}

/// Width for one column: wide enough for the header and every cell.
fn col_width<'a>(header: &str, cells: impl Iterator<Item = &'a str>) -> usize {
    cells.map(str::len).max().unwrap_or(0).max(header.len())
}

/// The flat JSON form — see this module's doc for why it is an array of self-describing rows rather
/// than a nested document.
///
/// ⚠ Built with `serde_json::json!` rather than a `#[derive(Serialize)]` on [`OrderRow`]: this crate
/// depends on `serde_json` only (no direct `serde`), and the macro reaches `Serialize` impls that
/// already exist for `String`/`f64`/`Option<_>`/`&str` through `serde_json`'s own dependency —
/// exactly how `crate::cmd::trade::status`'s `json_body` builds its document.
///
/// The EMULATED orders follow the order rows in the SAME flat array, one row each ([`emulated_value`]), each marked
/// by its `emulated` kind word: a reader tells them apart by that key, never by position.
pub(crate) fn rows_json(
    key: HubKey,
    rows: &[OrderRow],
    emulated: &[&OrderEmulationViewWire],
) -> String {
    let arr: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            // A refusal is its `error` (SPEC_NO_TEXT §5): its words and id are the table's, under `key`'s catalog.
            let reason = r.error.as_ref().map(|e| vike_errors_table::words_of(key, e));
            let refusal_id = r
                .error
                .as_ref()
                .and_then(|e| vike_errors_table::entry_of(key, e.id))
                .map(|entry| entry.word);
            let mut row = serde_json::json!({
                "order_client_id": r.order_client_id,
                "venue": r.venue,
                "account": r.account_word(),
                "account_known": r.account_known,
                "symbol": r.symbol,
                "side": r.side,
                "qty": r.qty,
                "order_type": r.order_type,
                "price": r.price,
                "status": r.status_word(),
                "filled_qty": r.filled_qty,
                "reason": reason,
            });
            // Only on a row whose refusal carried an id, so every other row keeps its bytes.
            if let Some(refusal_id) = refusal_id {
                row["refusal_id"] = serde_json::json!(refusal_id);
            }
            // Only on a row whose id is a v2 one (`describe.rs`'s `order_client_id_words`), so a v1 or foreign row keeps its bytes.
            if let Some(words) = super::describe::order_client_id_words(&r.order_client_id, None) {
                row["words"] = serde_json::json!(words);
            }
            // Only on a HELD row (the wire's `{"at": .., "price": ..}`, and `venue` when its condition reads
            // another) and on a row whose venue holds its release, so every other row keeps its bytes.
            if let Some(release) = &r.release {
                row["release"] = serde_json::json!(release);
            }
            // Only on a HELD row that still waits, in its own key (never `reason`, a refusal's).
            if let Some(waiting) = &r.waiting {
                row["waiting"] = serde_json::json!(waiting);
            }
            // Only on a TRAILING row (`trail_percent` only when it trails by one), so every other row keeps
            // its bytes.
            if r.trail.is_some() || r.trail_percent.is_some() {
                row["trail"] = serde_json::json!(r.trail);
                row["limit_offset"] = serde_json::json!(r.limit_offset);
                row["activation"] = serde_json::json!(r.activation);
                if let Some(p) = r.trail_percent {
                    row["trail_percent"] = serde_json::json!(p);
                }
            }
            // The wire's own shapes, each only on a row that states it.
            if let Some(a) = &r.attributes {
                row["attributes"] = serde_json::json!(a);
            }
            if let Some(adj) = &r.adjust {
                row["adjust"] = serde_json::json!(adj);
            }
            // Only for a display of zero: an iceberg's slice adds no key.
            if r.display_quantity == Some(0.0) {
                row["hidden"] = serde_json::Value::Bool(true);
            }
            // Only on an emulated order's live child: the id of the order it works for.
            if let Some(parent) = &r.child_of {
                row["child_of"] = serde_json::json!(parent);
            }
            row
        })
        .chain(emulated.iter().map(|e| emulated_value(key, e)))
        .collect();
    serde_json::to_string_pretty(&serde_json::Value::Array(arr))
        .expect("every field is a String/f64/Option/&str; serialization is total")
}

// -------------------------------------------------------------------------------------------
// EMULATED orders
// -------------------------------------------------------------------------------------------

/// The orders the node EMULATES (`CoreSnapshotWire::emulated_orders`, decision 0275), narrowed as [`order_rows`]
/// narrows (a book by VENUE, a symbol exactly, case-insensitive). ONE list for every kind: a core-held stop is
/// one of its rows, so the CLI lists each emulated order once.
pub(crate) fn emulated_rows<'a>(
    snap: &'a CoreSnapshotWire,
    book: Option<&Book>,
    symbol: Option<&str>,
) -> Vec<&'a OrderEmulationViewWire> {
    snap.emulated_orders
        .iter()
        .filter(|e| book.is_none_or(|b| e.venue.to_string().eq_ignore_ascii_case(&b.venue)))
        .filter(|e| symbol.is_none_or(|s| e.symbol.eq_ignore_ascii_case(s)))
        .collect()
}

/// An emulated order's terms in the order tables' words: `trigger=`, `price=`, `trail=`, `peg=<anchor><offset>`,
/// `visible=` and `reduce-only`, each only when the kind states it.
fn emulated_terms(e: &OrderEmulationViewWire) -> String {
    let mut words: Vec<String> = [("trigger", e.trigger), ("price", e.price), ("trail", e.trail)]
        .into_iter()
        .filter_map(|(word, v)| v.map(|v| format!("{word}={}", format_number(v))))
        .collect();
    if let Some(p) = &e.peg {
        let sign = if p.offset < 0.0 { "" } else { "+" };
        words.push(format!("peg={}{sign}{}", p.anchor, format_number(p.offset)));
    }
    if let Some(v) = e.display_quantity {
        words.push(format!("visible={}", format_number(v)));
    }
    if e.reduce_only {
        words.push("reduce-only".to_string());
    }
    if words.is_empty() { "-".to_string() } else { words.join(" ") }
}

/// The EMULATED block `trade order ls` and the REPL's `orders` print below the orders: a title line saying what
/// these are, a header, and a row per emulated order (its kind, id, account, terms, filled size at its average,
/// live child and waiting words). The callers print it only when a row exists, so a node that emulates nothing
/// renders as before.
pub(crate) fn emulated_table(key: HubKey, rows: &[&OrderEmulationViewWire]) -> String {
    let account = |e: &OrderEmulationViewWire| {
        e.account.as_ref().map_or_else(|| "-".to_string(), ToString::to_string)
    };
    let filled = |e: &OrderEmulationViewWire| {
        if e.filled > 0.0 {
            format!("{} @ {}", format_number(e.filled), format_number(e.average_price))
        } else {
            format_number(e.filled)
        }
    };
    let cells: Vec<[String; 10]> = rows
        .iter()
        .map(|e| {
            [
                super::said(e.id),
                e.kind.to_string(),
                e.venue.to_string(),
                account(e),
                e.symbol.to_string(),
                side_word(e.side).to_string(),
                format_number(e.qty),
                emulated_terms(e),
                filled(e),
                e.child.map_or_else(|| "-".to_string(), super::said),
            ]
        })
        .collect();
    let header =
        ["ID", "KIND", "VENUE", "ACCOUNT", "SYMBOL", "SIDE", "QTY", "TERMS", "FILLED", "CHILD"];
    let widths: Vec<usize> = (0..header.len())
        .map(|i| col_width(header[i], cells.iter().map(|c| c[i].as_str())))
        .collect();
    let line = |cells: [&str; 10], state: &str| {
        let mut out = String::new();
        for (cell, &w) in cells.iter().zip(&widths) {
            out.push_str(&format!("{cell:<w$} "));
        }
        out.push_str(state);
        out
    };
    let mut out = format!(
        "EMULATED (the node holds or works each itself, not the venue; `trade order cancel <ID>` cancels one)\n{}",
        line(header, "STATE")
    );
    for (e, c) in rows.iter().zip(&cells) {
        let mut state = match &e.waiting_words(key) {
            Some(why) => format!("waiting: {}", why.replace(['\r', '\n'], " ")),
            None => "working".to_string(),
        };
        if e.rearms > 0 {
            state.push_str(&format!(
                ", re-armed {}x after a refused or part-filled close",
                e.rearms
            ));
        }
        out.push('\n');
        out.push_str(&line(c.each_ref().map(String::as_str), &state));
    }
    out
}

/// One emulated order as a flat JSON row of `trade order ls --json`: its `emulated` kind word, its `id` (what a
/// cancel names: an arm id or an order client id), its book and terms, each optional term only when stated.
fn emulated_value(key: HubKey, e: &OrderEmulationViewWire) -> serde_json::Value {
    let mut row = serde_json::json!({
        "emulated": e.kind,
        "id": super::said(e.id),
        "venue": e.venue,
        "account": e.account.as_ref().map(ToString::to_string),
        "account_known": true,
        "symbol": e.symbol,
        "side": side_word(e.side),
        "qty": e.qty,
        "reduce_only": e.reduce_only,
        "filled_qty": e.filled,
        "average_price": e.average_price,
    });
    for (key, v) in [
        ("trigger", e.trigger),
        ("price", e.price),
        ("trail", e.trail),
        ("display_quantity", e.display_quantity),
    ] {
        if let Some(v) = v {
            row[key] = serde_json::json!(v);
        }
    }
    if let Some(p) = &e.peg {
        row["peg"] = serde_json::json!(p);
    }
    if let Some(child) = e.child {
        row["child"] = serde_json::json!(super::said(child));
    }
    if let Some(why) = e.waiting_words(key) {
        row["waiting"] = serde_json::json!(why);
    }
    if e.rearms > 0 {
        row["rearms"] = serde_json::json!(e.rearms);
    }
    row
}

#[path = "render_tests.rs"]
#[cfg(test)]
mod render_tests;
