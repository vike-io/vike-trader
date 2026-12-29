//! Live sandbox RECONCILE smoke — proves the real `ReconcileClientAlpaca`
//! (`vike_alpaca::reconcile`, the factory the ReconFactory seam wires up) actually fetches AND
//! parses against the live Alpaca Broker sandbox — not just the literal fixture bodies
//! `tests/reconcile_client_parse.rs` exercises offline (no network). Built through the SAME
//! `recon_client(&config, symbol)` factory a live start would call (fresh OAuth `TokenSource`/
//! `AlpacaTransport` dedicated to reconcile reads), so this exercises the production construction path,
//! not a hand-rolled client.
//!
//!     cargo test -p vike-alpaca --test alpaca_reconcile_smoke -- --ignored --nocapture
//!
//! READ-ONLY — safe to run any time, never places an order. Double-gated exactly like every other
//! `*_smoke.rs` in this crate (see `alpaca_live_smoke.rs`): network + a DEMO alpaca account's
//! credentials in the store, self-skip (a printed note, then an early `return`) when creds are
//! absent, so CI and a cred-less rig see a clean skip, never a failure. Calls all four
//! `ReconcileClient` methods
//! (`fetch_order_status_reports`/`fetch_fill_reports`/`fetch_position_status_reports`/
//! `fetch_balance`), asserting each succeeds and parses into plausible, internally-consistent
//! values: every returned row carries `venue == "alpaca"` and the started vike symbol, and the
//! position report is never empty — Alpaca omits a symbol once flat, so `parse_positions`
//! synthesizes the flat row `recon::diff::diff` needs (a load-bearing contract, see
//! `reconcile/mod.rs`'s module doc — asserting it live pins the trait dispatch, not just the pure
//! parser).

mod common;
use common::kept_rows;

use vike_alpaca::load_alpaca_config_from;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;

/// The started vike-side symbol every returned report row must carry (equity; the read-only
/// order/fill/position/balance fetches are independent of US market hours).
const SYMBOL: &str = "AAPL";

/// Same config gate `alpaca_live_smoke.rs` uses: the credential store's default DEMO alpaca
/// account; `None` (→ self-skip) when it is absent or incomplete. No CREDENTIAL is ever swept out
/// of the process env — this repo keeps them only in the store. The one variable read here names
/// the store's DIRECTORY, which is what lets this smoke run from a lane at all: the Alpaca hosts
/// are unreachable from the Windows dev box, and a lane's checkout has no credential store of its
/// own (`settings/` is gitignored).
fn config() -> Option<vike_alpaca::AlpacaConfig> {
    // The reads name the user name's kept-row spelling; this process reads no project folder.
    kept_rows::hold_kept_rows();
    let dir = vike_secrets::smoke_directory();
    let creds = dir.credentials_for("alpaca", &AccountLabel::Default, AccountTier::Demo);
    load_alpaca_config_from(
        AccountTier::Demo,
        &creds,
        &vike_venues::venue_urls::VenueUrls::seed("alpaca"),
    )
    .map(|c| c.expect("the seed's sandbox rows"))
}

#[test]
#[ignore = "live sandbox; needs a demo alpaca account's credentials — read-only, run manually (see module doc)"]
fn alpaca_reconcile_fetch_smoke() {
    let Some(c) = config() else {
        eprintln!("skip: no demo alpaca account credentials");
        return;
    };
    // The production seam: a fresh OAuth client-credentials lifecycle dedicated to reconcile reads.
    // Construction is pure/infallible (no network) → always `Some`; the OAuth handshake happens
    // lazily on the first fetch below.
    let client = vike_alpaca::recon_client(&c, SYMBOL, &vike_order_sessions::test_support::table())
        .expect("recon_client factory always Some");

    // Sandbox account cash isn't a documented funding contract — accept `Some`/`None`, but a
    // `Some` must be a real, finite number (Alpaca's `cash` can be NEGATIVE on margin, so no
    // non-negativity assert — see `parse_balance`'s `-23140.2` fixture).
    let balance = client.fetch_balance().expect("fetch_balance");
    println!("account cash: {balance:?}");
    if let Some(b) = balance {
        assert!(b.is_finite(), "implausible account cash: {b}");
    }

    let orders = client.fetch_order_status_reports(0).expect("fetch_order_status_reports");
    println!("open/historical orders for {SYMBOL}: {}", orders.len());
    for o in &orders {
        assert_eq!(o.venue, vike_model::Venue::Alpaca);
        assert_eq!(o.symbol, SYMBOL, "orders endpoint is symbol-filtered server-side");
    }

    let fills = client.fetch_fill_reports(0).expect("fetch_fill_reports");
    println!("recent fills for {SYMBOL}: {}", fills.len());
    for f in &fills {
        assert_eq!(f.venue, vike_model::Venue::Alpaca);
        assert_eq!(f.symbol, SYMBOL, "fills are filtered client-side to the mounted symbol");
    }

    // Alpaca omits a symbol entirely once flat — `parse_positions` synthesizes ONE flat row so the
    // reconcile diff can still detect a stale local position. Asserting it live pins the trait
    // dispatch, not just the offline parser.
    let positions = client.fetch_position_status_reports().expect("fetch_position_status_reports");
    assert!(!positions.is_empty(), "position report must never be empty (flat row is synthesized)");
    assert_eq!(positions[0].venue, vike_model::Venue::Alpaca);
    assert_eq!(positions[0].symbol, SYMBOL);
    println!(
        "position for {SYMBOL}: qty={} avg_px={} side={:?}",
        positions[0].qty, positions[0].average_price, positions[0].position_side
    );

    println!(
        "alpaca reconcile fetch smoke green: balance+orders+fills+positions all fetched & parsed live"
    );
}
