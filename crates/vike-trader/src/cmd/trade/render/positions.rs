//! POSITION rows: [`PositionRow`], the projection of every venue block's positions, and its table and JSON forms.

use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{Asset, ledger_label};
use vike_tradehub_client::wire::{CoreSnapshotWire, PositionViewWire, VenueBlockWire};
use vike_utility::number_text::format_number;

use super::col_width;
use crate::cmd::trade::selector::Book;

// -------------------------------------------------------------------------------------------
// POSITION rows
// -------------------------------------------------------------------------------------------

/// One row of the rendered position set — the flat, JSON-friendly projection [`positions_table`] and
/// [`positions_json`] share.
///
/// ⚠ **`account` is unambiguous here, unlike [`OrderRow::account`].** [`PositionViewWire`]
/// itself carries no account field — but the enclosing [`VenueBlockWire`] DOES (`account: None` for
/// the unlabelled account, `Some(label)` for a named one), and every position in
/// [`CoreSnapshotWire::venues`] sits inside exactly one such block. [`position_rows`] reads the label
/// off the BLOCK, so this column is `None` only while the wire itself says "the unlabelled
/// account" — never as a placeholder for "nowhere to look".
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PositionRow {
    pub venue: String,
    /// The block's label as the wire read it; `None` for the unlabelled account.
    pub account: Option<AccountLabel>,
    pub symbol: String,
    pub size: f64,
    pub average_price: f64,
    pub unrealized: f64,
    /// The currency GROUP the row's `unrealized` is in: its enclosing block's `VenueBlockWire::ledger_currency`,
    /// `None` for the dollar group. Only rows of one group may be added together ([`positions_table`]), compared typed.
    pub currency: Option<Asset>,
}

impl PositionRow {
    /// The ACCOUNT cell: the label, `-` for the unlabelled account.
    fn account_cell(&self) -> String {
        self.account.as_ref().map_or_else(|| "-".to_string(), ToString::to_string)
    }
}

/// A currency group's key as text ([`ledger_label`]'s input): empty for the dollar group.
fn group_key(currency: Option<&Asset>) -> &str {
    currency.map_or("", Asset::word)
}

/// Project every venue block's positions into rows, optionally narrowed to one `book` and/or one
/// `symbol` (case-insensitive, exact match).
///
/// ⚠ **Walks [`CoreSnapshotWire::venues`], never the top-level [`CoreSnapshotWire::positions`].** That
/// top-level list is documented as the mirror of `venues[0].positions` — the PRIMARY venue only — so
/// a multi-venue node's second and later venue blocks would be silently invisible to a reader that
/// took the flat shortcut. Walking `venues` reaches every block, and each block already carries the
/// `account` label its positions have nowhere else to borrow (see [`PositionRow::account`]).
///
/// ⚠ **The book filter narrows by VENUE only, as [`order_rows`]'s does**: a bare venue lists every
/// account of it, each row naming its own. A book that names an account narrows further in
/// `crate::cmd::trade::position`'s `run_ls`, over these rows, and no book is ever refused: a
/// position's venue BLOCK carries the account, where `order ls` can still meet a row it cannot
/// attribute (`selector::refuse_an_unaddressable_book`).
pub(crate) fn position_rows(
    snap: &CoreSnapshotWire,
    book: Option<&Book>,
    symbol: Option<&str>,
) -> Vec<PositionRow> {
    snap.venues
        .iter()
        .filter(|v| book.is_none_or(|b| v.venue.to_string().eq_ignore_ascii_case(&b.venue)))
        .flat_map(|v| {
            v.positions
                .iter()
                .filter(|p| p.size != 0.0)
                .filter(|p| symbol.is_none_or(|s| p.symbol.eq_ignore_ascii_case(s)))
                .map(move |p| position_row(v, p))
        })
        .collect()
}

fn position_row(block: &VenueBlockWire, p: &PositionViewWire) -> PositionRow {
    PositionRow {
        venue: block.venue.to_string(),
        account: block.account,
        symbol: p.symbol.to_string(),
        size: p.size,
        average_price: p.average_price,
        unrealized: p.unrealized,
        currency: block.ledger_currency,
    }
}

/// The human table form, plus a Σ-marked aggregate line summed over `unrealized` when there is at
/// least one row.
///
/// ⚠ **The aggregate is a SEPARATE line, never one more table row.** A summed `unrealized` sharing
/// the VENUE/ACCOUNT columns with real rows would present as one more book's number — the exact
/// misreading this line exists to rule out. So it names itself as a SUM over N rows and carries no
/// venue/account cell of its own; the Σ prefix is the visual mark a reader (and this crate's own
/// test) can key on. Omitted entirely for zero rows: there is nothing to sum, and printing "Σ ...: 0"
/// over an empty book would itself look like a balance rather than an absence.
///
/// ⚠ **One Σ line per CURRENCY group** (decision 0183, item 13): a row's `unrealized` is in its account's
/// ledger currency, and a EUR figure added to a dollar one is no money. A table whose rows are all in one
/// group, which is every node of one currency, prints the one line it always did; with several, each row
/// gains a `CCY` cell and each group its own Σ line, in the order the groups first appear.
pub(crate) fn positions_table(rows: &[PositionRow]) -> String {
    let w_venue = col_width("VENUE", rows.iter().map(|r| r.venue.as_str()));
    let accounts: Vec<String> = rows.iter().map(PositionRow::account_cell).collect();
    let w_account = col_width("ACCOUNT", accounts.iter().map(String::as_str));
    let w_symbol = col_width("SYMBOL", rows.iter().map(|r| r.symbol.as_str()));
    let mut sums: Vec<(Option<Asset>, f64, usize)> = Vec::new();
    for r in rows {
        match sums.iter_mut().find(|(currency, ..)| *currency == r.currency) {
            Some((_, total, n)) => {
                *total += r.unrealized;
                *n += 1;
            }
            // `0.0 + x`, not `x`: the fold the line always had starts at +0.0, so a `-0.0` still prints `0`.
            None => sums.push((r.currency, 0.0 + r.unrealized, 1)),
        }
    }
    let multi = sums.len() > 1;

    let mut out = format!(
        "{:<w_venue$} {:<w_account$} {:<w_symbol$} {:>12} {:>12} {:>12}{}",
        "VENUE",
        "ACCOUNT",
        "SYMBOL",
        "SIZE",
        "AVG PRICE",
        "UNREALIZED",
        if multi { " CCY" } else { "" }
    );
    if rows.is_empty() {
        out.push_str("\n  (none)");
        return out;
    }
    // ⚠ Through `format_number`, like the order tables: the engine's size and average price are `n * step`
    // products one ULP off their decimal (a spot position of `0.00001` printed `0.000010000000000000026`),
    // and a Σ of several rows adds its own tail. `--json` stays exact ([`positions_json`]).
    for (r, account) in rows.iter().zip(&accounts) {
        out.push('\n');
        out.push_str(&format!(
            "{:<w_venue$} {:<w_account$} {:<w_symbol$} {:>12} {:>12} {:>12}{}",
            r.venue,
            account,
            r.symbol,
            format_number(r.size),
            format_number(r.average_price),
            format_number(r.unrealized),
            if multi {
                format!(" {}", ledger_label(group_key(r.currency.as_ref())))
            } else {
                String::new()
            },
        ));
    }
    for (currency, total, n) in sums {
        out.push_str(&format!(
            "\n  \u{03a3} total unrealized across {n} row{}{} (NOT one account's balance): {}",
            if n == 1 { "" } else { "s" },
            if multi {
                format!(" in {}", ledger_label(group_key(currency.as_ref())))
            } else {
                String::new()
            },
            format_number(total),
        ));
    }
    out
}

/// The flat JSON form — see this module's doc for why it is an array of self-describing rows.
///
/// ⚠ **No total row, ever — a total is a RENDERING, not a row a machine folds.** A JSON consumer that
/// wants the aggregate sums the `unrealized` field itself; baking a total into the array would be a
/// row with no `symbol` a strict schema could not distinguish from a real position, and exactly the
/// kind of machine-shaped footgun [`positions_table`]'s human-only aggregate line avoids.
pub(crate) fn positions_json(rows: &[PositionRow]) -> String {
    let arr: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let mut row = serde_json::json!({
                "venue": r.venue,
                "account": r.account.as_ref().map(ToString::to_string),
                "symbol": r.symbol,
                "size": r.size,
                "average_price": r.average_price,
                "unrealized": r.unrealized,
            });
            // The currency the row's figure is in, only off the dollar: a row of a node of one currency is
            // the row it always was.
            if let Some(currency) = &r.currency {
                row["ledger_currency"] = serde_json::Value::String(currency.word().to_string());
            }
            row
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::Value::Array(arr))
        .expect("every field is a String/f64/Option; serialization is total")
}
