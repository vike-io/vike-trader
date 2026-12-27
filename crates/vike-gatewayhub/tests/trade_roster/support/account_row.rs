//! The `account`-row fixture of `book_identity_table.rs` and `shared_book_report.rs`, declared once by the
//! `trade_roster` group's `main.rs`.

use vike_secrets::AccountRow;

/// One ACTIVE `account` row. `book` is what the VENUE answered — or what an operator read off the
/// venue's own page and wrote with `vike-trader account set-book`.
pub fn account(
    id: i64,
    venue: &str,
    tier: &str,
    label: Option<&str>,
    book: Option<&str>,
) -> AccountRow {
    AccountRow {
        id,
        venue: venue.to_string(),
        tier: tier.parse().expect("a tier"),
        label: label.map(str::to_string),
        venue_account_id: book.map(str::to_string),
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    }
}
