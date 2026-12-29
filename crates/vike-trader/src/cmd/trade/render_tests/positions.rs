//! `PositionRow`: `position ls`'s rows, its JSON, the total per currency and the float tail.

use super::*;

// ---- PositionRow ----

fn position_view(symbol: &str, size: f64, avg_px: f64, unrealized: f64) -> PositionViewWire {
    PositionViewWire {
        // Deliberately left blank: `position_row` reads venue off the ENCLOSING block, never off
        // this field, so a fixture that sets it would test nothing extra and could mislead a
        // reader into thinking the row reads it here.
        venue: "".into(),
        symbol: symbol.into(),
        position_side: "BOTH".into(),
        size,
        average_price: avg_px,
        unrealized,
        leverage: 0.0,
        liquidation_price: 0.0,
        mark_source: None,
        shares: Vec::new(),
        lot: None,
    }
}

fn snap_with_venues(venues: Vec<VenueBlockWire>) -> CoreSnapshotWire {
    let mut s = CoreSnapshotWire::empty();
    s.venues = venues;
    s
}

#[test]
fn a_venue_filter_selects_only_that_venues_positions() {
    let s = snap_with_venues(vec![
        venue_block("binance", None, vec![position_view("BTCUSDT", 1.0, 100.0, 5.0)]),
        venue_block("okx", None, vec![position_view("ETHUSDT", 2.0, 200.0, -3.0)]),
    ]);
    let book = crate::cmd::trade::selector::parse("binance").unwrap();
    let rows = position_rows(&s, Some(&book), None);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].venue, "binance");
    assert_eq!(rows[0].symbol, "BTCUSDT");
}

/// The venue filter reaches every account of the venue, each row naming its own off its
/// [`VenueBlockWire`], so an open position on one account cannot hide behind a flat one on another.
/// Narrowing to the account a book names is `position ls`'s `run_ls`, pinned over the shipped binary
/// by `crates/vike-trader/tests/shipped_cli/trade_plane_cli/reads.rs`'s
/// `position_ls_of_a_bare_venue_reads_every_account_and_a_book_narrows`.
#[test]
fn the_venue_filter_reaches_every_account_and_each_row_names_its_own() {
    let s = snap_with_venues(vec![
        venue_block("binance", None, vec![position_view("BTCUSDT", 1.0, 100.0, 5.0)]),
        venue_block("binance", Some("ALT"), vec![position_view("ETHUSDT", 2.0, 200.0, -3.0)]),
        venue_block("okx", None, vec![position_view("SOLUSDT", 3.0, 30.0, 1.0)]),
    ]);
    let book = crate::cmd::trade::selector::parse("BINANCE").unwrap();
    let rows = position_rows(&s, Some(&book), None);
    let read: Vec<_> =
        rows.iter().map(|r| (r.symbol.as_str(), r.account.and_then(|l| l.text()))).collect();
    assert_eq!(read, [("BTCUSDT", None), ("ETHUSDT", Some("ALT"))]);
}

#[test]
fn positions_json_is_flat_and_every_row_carries_its_own_venue_and_account() {
    let s = snap_with_venues(vec![venue_block(
        "binance",
        None,
        vec![position_view("BTCUSDT", 1.0, 100.0, 5.0)],
    )]);
    let rows = position_rows(&s, None, None);
    let v: serde_json::Value = serde_json::from_str(&positions_json(&rows)).unwrap();
    let arr = v.as_array().expect("the document is an ARRAY, never a nesting");
    assert_eq!(arr[0]["venue"], "binance");
    assert!(
        arr[0].get("account").is_some(),
        "the account KEY is always present, null or not: {arr:?}"
    );
    assert!(arr[0]["account"].is_null(), "the unlabelled account is wire-null: {arr:?}");
}

/// The evidence for this task's account-attribution decision: `account` is NOT unconditionally
/// null the way `OrderRow::account` is — a venue block that names a label produces a populated
/// column, because [`VenueBlockWire::account`] genuinely carries one.
#[test]
fn the_account_is_populated_when_the_venue_block_names_one() {
    let s = snap_with_venues(vec![venue_block(
        "binance",
        Some("ALT"),
        vec![position_view("ETHUSDT", 2.0, 200.0, -3.0)],
    )]);
    let rows = position_rows(&s, None, None);
    let v: serde_json::Value = serde_json::from_str(&positions_json(&rows)).unwrap();
    assert_eq!(v[0]["account"], "ALT");
}

/// `position ls` lists OPEN positions: an engine keeps a size-0 entry for every symbol it ever traded, an expired
/// contract's included, and a flat row is no position. ⚠ KILL PROOF: drop the size filter in `position_rows`.
#[test]
fn a_flat_entry_is_not_listed_as_a_position() {
    let s = snap_with_venues(vec![venue_block(
        "bybit",
        Some("DEMO"),
        vec![
            position_view("ETHUSDT-06NOV26", 0.0, 0.0, 0.0),
            position_view("BTCUSDT", 0.5, 100.0, 1.0),
        ],
    )]);
    let rows = position_rows(&s, None, None);
    assert_eq!(rows.iter().map(|r| r.symbol.as_str()).collect::<Vec<_>>(), ["BTCUSDT"]);
    assert!(position_rows(&s, None, Some("ETHUSDT-06NOV26")).is_empty());
}

#[test]
fn positions_an_empty_result_is_an_empty_array_and_not_an_error() {
    let rows = position_rows(&snap_with_venues(vec![]), None, None);
    assert_eq!(positions_json(&rows).trim(), "[]");
}

#[test]
fn positions_table_names_every_column_even_when_there_are_no_rows() {
    let table = positions_table(&[]);
    for header in ["VENUE", "ACCOUNT", "SYMBOL", "SIZE", "AVG PRICE", "UNREALIZED"] {
        assert!(table.contains(header), "the header row must survive an empty result: {table}");
    }
    assert!(!table.contains('\u{03a3}'), "an empty result has nothing to aggregate: {table}");
}

/// `position ls` is the other table the engine's float tails reached (the live node printed a Binance spot
/// position as `0.000010000000000000026`): a size and an average price are `n * step` products one ULP off
/// their decimal, and a Σ of rows adds its own. The table shortens them like the order tables do, while
/// `--json` keeps the engine's exact value (a script parses the same f64 back).
#[test]
fn positions_table_spells_a_grid_multiple_without_its_float_tail_and_json_keeps_the_value() {
    let noisy_px = 8_092_593.0_f64 * 0.01;
    let noisy_size = 7.0_f64 * 0.01 * 0.01;
    let noisy_pnl = 0.1_f64 + 0.2;
    assert_eq!(noisy_px.to_string(), "80925.93000000001", "the fixture is a measured value");
    assert_ne!(noisy_size.to_string(), "0.0007", "…and the size is off by an ULP too");
    assert_eq!(noisy_pnl.to_string(), "0.30000000000000004");
    let rows = vec![PositionRow {
        venue: "okx".into(),
        account: None,
        symbol: "BTC-USDT-SWAP".into(),
        size: noisy_size,
        average_price: noisy_px,
        unrealized: noisy_pnl,
        currency: None,
    }];

    let table = positions_table(&rows);
    let row = table.lines().nth(1).expect("one position row");
    for cell in ["0.0007", "80925.93", "0.3"] {
        assert!(row.split_whitespace().any(|c| c == cell), "{cell} in the row:\n{table}");
    }
    let total = table.lines().last().expect("the Σ line");
    assert!(total.ends_with("balance): 0.3"), "the Σ is shortened too: {total}");
    assert!(!table.contains("0000000"), "no float tail anywhere:\n{table}");

    let v: serde_json::Value = serde_json::from_str(&positions_json(&rows)).unwrap();
    assert_eq!(v[0]["size"].as_f64(), Some(noisy_size), "--json is the engine's value");
    assert_eq!(v[0]["average_price"].as_f64(), Some(noisy_px));
    assert_eq!(v[0]["unrealized"].as_f64(), Some(noisy_pnl));
}

// The two tests below are this task's brief, verbatim (Step 1) — they exercise `positions_table`
// / `positions_json` directly over hand-built rows, so they need no wire fixture at all.

#[test]
fn a_total_row_is_marked_as_a_total_and_never_styled_as_one_books_number() {
    let rows = vec![
        PositionRow {
            venue: "binance".into(),
            account: None,
            symbol: "BTCUSDT".into(),
            size: 0.42,
            average_price: 61_204.0,
            unrealized: 182.40,
            currency: None,
        },
        PositionRow {
            venue: "okx".into(),
            account: None,
            symbol: "ETHUSDT".into(),
            size: -3.10,
            average_price: 2_988.0,
            unrealized: -44.10,
            currency: None,
        },
    ];
    let table = positions_table(&rows);
    assert!(
        table.contains('\u{03a3}'),
        "an aggregate must be visually marked as an aggregate - a summed number that looks like \
             one book's balance is a new way to misread a position: {table}"
    );
    assert_eq!(table.matches('\u{03a3}').count(), 1, "one currency: the one line it always had");
    assert!(!table.contains("CCY"), "one currency: no currency column: {table}");
}

/// ⚠ **A Σ line adds ONE currency** (decision 0183, item 13): a position of a EUR account and a dollar one
/// are two sums, each named by its code, and each row says which it is in. The JSON row names the currency
/// only off the dollar.
#[test]
fn the_total_unrealized_is_one_line_per_currency_never_a_sum_across_them() {
    let row = |venue: &str, symbol: &str, unrealized: f64, currency_value: &str| PositionRow {
        venue: venue.into(),
        account: None,
        symbol: symbol.into(),
        size: 1.0,
        average_price: 1.0,
        unrealized,
        currency: vike_model::Asset::from_word(currency_value),
    };
    let rows = vec![
        row("binance", "BTCUSDT", 100.0, ""),
        row("fxcm", "EURUSD", -30.0, "EUR"),
        row("okx", "ETHUSDT", 50.0, ""),
        row("fxcm", "GBPUSD", -20.0, "EUR"),
    ];
    let table = positions_table(&rows);
    assert!(table.contains("CCY"), "{table}");
    assert!(table.contains("across 2 rows in USD (NOT one account's balance): 150"), "{table}");
    assert!(table.contains("across 2 rows in EUR (NOT one account's balance): -50"), "{table}");
    assert!(!table.contains("balance): 100"), "never the raw sum of all four rows: {table}");

    let json: serde_json::Value = serde_json::from_str(&positions_json(&rows)).unwrap();
    assert!(
        json[0].get("ledger_currency").is_none(),
        "the dollar row is the row it always was: {json}"
    );
    assert_eq!(json[1]["ledger_currency"], "EUR");
}

/// The block's `ledger_currency` reaches the row (the node's own key, EMPTY for the dollar group).
#[test]
fn a_position_row_carries_its_blocks_currency_group() {
    let mut eur = venue_block("fxcm", None, vec![position_view("EURUSD", 1.0, 1.1, 5.0)]);
    eur.ledger_currency = vike_model::Asset::from_word("EUR");
    let usd = venue_block("oanda", None, vec![position_view("EURUSD", 1.0, 1.1, 5.0)]);
    let rows = position_rows(&snap_with_venues(vec![eur, usd]), None, None);
    assert_eq!(
        rows.iter().map(|r| r.currency.as_ref().map_or("", |c| c.word())).collect::<Vec<_>>(),
        ["EUR", ""]
    );
}

#[test]
fn the_json_form_carries_no_total_row() {
    let rows = vec![PositionRow {
        venue: "binance".into(),
        account: None,
        symbol: "BTCUSDT".into(),
        size: 0.42,
        average_price: 61_204.0,
        unrealized: 182.40,
        currency: None,
    }];
    let v: serde_json::Value = serde_json::from_str(&positions_json(&rows)).unwrap();
    assert_eq!(
        v.as_array().unwrap().len(),
        1,
        "a total is a RENDERING, never a row a machine folds"
    );
}
