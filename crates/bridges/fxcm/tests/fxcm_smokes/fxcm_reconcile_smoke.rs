//! Live demo RECONCILE smoke — proves the real `ReconcileClientFxcm` (`vike_fxcm::reconcile`, the
//! ReconFactory seam) actually logs in, snapshots the ForexConnect Orders/Trades tables over the
//! native FFI, AND parses them — not just the literal fixture bodies `tests/fxcm_reconcile_parse.rs`
//! exercises offline. Built through the SAME `recon_client(&config, symbol, sessions)` factory a live start
//! would call (its OWN dedicated session thread for reconcile reads, isolated from the exec side).
//!
//! ```text
//! # Needs the vendored ForexConnect SDK so the native shim (incl. forex_connect_orders/forex_connect_trades) is built in:
//! set FCSDK_DIR=C:\path\to\vendor\fcsdk               # Windows
//! export FCSDK_DIR=<repo>/vendor/fcsdk/linux           # Linux (or rely on the default)
//! cargo test -p vike-fxcm --features fxcm --test fxcm_smokes -- --ignored --nocapture fxcm_reconcile_smoke::
//! ```
//!
//! READ-ONLY — safe to run any time, never places an order. Triple-gated like the other `*_smoke.rs`:
//! 1. `#[ignore]` — never runs in the normal suite.
//! 2. Self-skips (a printed note, then an early `return`) when the credential store holds no
//!    DEMO fxcm account with its `USER` / `PASSWORD`: the active default row, else the one inactive demo
//!    row (`tests/common/mod.rs`'s `demo_config`), so it reads while the daemon's account is deactivated.
//! 3. Self-skips when the factory returns `None` — a box with no shim loaded (no SDK, so `forex_connect_login`
//!    is `Unavailable`; the "STUB build" before #1720) OR a failed/rotated demo login — so a
//!    cred-less or SDK-less rig sees a clean
//!    skip, never a red. Calls all four `ReconcileClient` methods, asserting each succeeds and parses into
//!    plausible, internally consistent values: every returned row carries `venue == "fxcm"` and the
//!    engine symbol, and the position report is never empty (FXCM omits a symbol once flat, so
//!    `parse_positions` synthesizes the flat `BOTH` row `recon::diff` needs — a load-bearing contract).

use vike_fxcm::recon_client;

use crate::common;

/// The engine canonical symbol every returned report row must carry. EUR/USD is on the FXCM demo;
/// the read-only order/fill/position/balance snapshots don't depend on market hours.
const SYMBOL: &str = "EURUSD";

#[test]
#[ignore = "live demo; needs the ForexConnect SDK (--features fxcm) + a demo fxcm account's credentials — read-only, run manually (see module doc)"]
fn fxcm_reconcile_fetch_smoke() {
    vike_log::test_init();
    let Some(c) = common::demo_config() else {
        eprintln!("skip: no demo fxcm account credentials");
        return;
    };
    // The production seam: a dedicated session thread for reconcile reads. `None` means one of two
    // things that used to be reported identically — and reporting them identically is the defect:
    // a box with no shim loaded (no SDK staged, so `forex_connect_login` cannot run — a "STUB build" before
    // #1720) is a legitimate skip, while a box whose shim DID load failing here means the demo
    // LOGIN FAILED and the test must redden.
    let sessions = vike_order_sessions::test_support::table();
    let Some(client) = recon_client(&c, SYMBOL, &sessions) else {
        assert!(
            !vike_fxcm::sdk_available(),
            "FXCM credentials are configured and the ForexConnect SDK IS linked, yet the reconcile \
             client could not be built — the demo login FAILED. This used to print a skip note and \
             return, which reported an unreachable venue as a GREEN test. See \
             `vike_fxcm::sdk_available()`.\n\n\
             ⚠ The reason is NOT in this message and does not need guessing at any more: the \
             reconcile session thread logs it at `error` on the `vike_fxcm` target the moment the \
             login fails, carrying the SDK's own words (`crates/bridges/fxcm/src/reconcile/mod.rs`'s \
             `run_session`). Re-run with `--nocapture` and read that line; \
             `docs/ops/fxcm-forexconnect.md`'s triage table says what each answer means."
        );
        eprintln!("skip: STUB build without the ForexConnect SDK");
        return;
    };

    // Demo account balance isn't a documented funding contract — accept `Some`/`None`, but a `Some`
    // must be a real, finite number.
    let balance = client.fetch_balance().expect("fetch_balance");
    println!("account balance: {balance:?}");
    if let Some(b) = balance {
        assert!(b.is_finite(), "implausible account balance: {b}");
    }

    let orders = client.fetch_order_status_reports(0).expect("fetch_order_status_reports");
    println!("resting orders for {SYMBOL}: {}", orders.len());
    for o in &orders {
        assert_eq!(o.venue, vike_model::Venue::Fxcm);
        assert_eq!(o.symbol, SYMBOL, "orders are filtered to the mounted symbol");
    }

    let fills = client.fetch_fill_reports(0).expect("fetch_fill_reports");
    println!("open-trade fills for {SYMBOL}: {}", fills.len());
    for f in &fills {
        assert_eq!(f.venue, vike_model::Venue::Fxcm);
        assert_eq!(f.symbol, SYMBOL, "fills are filtered to the mounted symbol");
    }

    // FXCM omits a symbol from the Trades table once flat — `parse_positions` synthesizes ONE flat
    // `BOTH` row so the reconcile diff can still detect a stale local position. Asserting it live
    // pins the trait dispatch, not just the offline parser.
    let positions = client.fetch_position_status_reports().expect("fetch_position_status_reports");
    assert!(!positions.is_empty(), "position report must never be empty (flat row is synthesized)");
    assert_eq!(positions[0].venue, vike_model::Venue::Fxcm);
    assert_eq!(positions[0].symbol, SYMBOL);
    // One direction is ONE `BOTH` row (it matches BOTH-keyed local state); a locked pair on the hedging
    // demo is a `LONG` and a `SHORT` row (`parse_positions`' doc).
    use vike_model::events::PositionSide;
    let sides: Vec<PositionSide> = positions.iter().map(|p| p.position_side).collect();
    assert!(
        sides == [PositionSide::Both] || sides == [PositionSide::Long, PositionSide::Short],
        "FXCM reports one BOTH row, or a LONG and a SHORT row for a locked pair: {sides:?}"
    );
    println!(
        "position for {SYMBOL}: qty={} average_price={} side={:?}",
        positions[0].qty, positions[0].average_price, positions[0].position_side
    );

    println!(
        "fxcm reconcile fetch smoke green: balance+orders+fills+positions all fetched & parsed live"
    );
}
