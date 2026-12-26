//! Live demo RECONCILE smoke — proves the real `ReconcileClientIg` (`vike_ig::reconcile`, the
//! factory the ReconFactory seam wires up) actually fetches AND parses against the live IG demo
//! gateway, not just the literal fixture bodies `tests/offline/reconcile_client_parse.rs` exercises offline (no
//! network). Built through the SAME `recon_client(&config, epic)` factory a live start would call (a
//! fresh logged-in `IgSession` dedicated to reconcile reads), so this exercises the production
//! construction path, not a hand-rolled client.
//!
//!     cargo test -p vike-ig --test ig_smokes -- --ignored --nocapture ig_reconcile_smoke::
//!
//! READ-ONLY — safe to run any time, never places an order. Double-gated like every other
//! `*_smoke.rs`: network + a demo ig account's credentials in the credential store, self-skip (a
//! printed note, then an early `return`) when creds are absent OR the demo login fails (a rotated
//! demo password must not turn into a CI failure), so a cred-less rig sees a clean skip, never a
//! red. Calls all four `ReconcileClient` methods, asserting each succeeds and parses into plausible,
//! internally consistent values: every returned row carries `venue == Venue::Ig` and the engine's user name,
//! and the position report is never empty — IG omits an epic once flat, so `parse_positions`
//! synthesizes the flat `BOTH` row `recon::diff` needs (a load-bearing contract, see
//! `reconcile/mod.rs`'s module doc — asserting it live pins the trait dispatch, not just the pure
//! parser).

use crate::common;

use common::{SYMBOL, config};

#[test]
#[ignore = "live demo; needs a demo ig account's credentials — read-only, run manually (see module doc)"]
fn ig_reconcile_fetch_smoke() {
    let Some(c) = config() else {
        eprintln!("skip: no demo ig account credentials");
        return;
    };
    // The production seam: a fresh session dedicated to reconcile reads. `connect` logs in, so a
    // `None` here means the demo login failed (stale password / gateway down) — a skip, not a red. It is told
    // the USER name and reads the epic of its kept row (decision 0290).
    common::hold_kept_list();
    let Some(client) = vike_ig::recon_client(&c, SYMBOL) else {
        eprintln!("skip: IG demo login failed (creds present but session not established)");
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
    println!("resting working orders for {SYMBOL}: {}", orders.len());
    for o in &orders {
        assert_eq!(o.venue, vike_model::Venue::Ig);
        assert_eq!(o.symbol, SYMBOL, "working orders are filtered to the mounted epic");
        assert_eq!(
            o.status,
            vike_model::OrderStatus::Accepted,
            "a resting working order is ACCEPTED"
        );
    }

    let fills = client.fetch_fill_reports(0).expect("fetch_fill_reports");
    println!("recent executed deals for {SYMBOL}: {}", fills.len());
    for f in &fills {
        assert_eq!(f.venue, vike_model::Venue::Ig);
        assert_eq!(f.symbol, SYMBOL, "fills are filtered client-side to the mounted epic");
    }

    // IG omits an epic entirely once flat — `parse_positions` synthesizes ONE flat `BOTH` row so
    // the reconcile diff can still detect a stale local position. Asserting it live pins the trait
    // dispatch, not just the offline parser.
    let positions = client.fetch_position_status_reports().expect("fetch_position_status_reports");
    assert!(!positions.is_empty(), "position report must never be empty (flat row is synthesized)");
    assert_eq!(positions[0].venue, vike_model::Venue::Ig);
    assert_eq!(positions[0].symbol, SYMBOL);
    // Deals in one direction are ONE `BOTH` row (it matches BOTH-keyed local state); side-by-side deals
    // are a `LONG` and a `SHORT` row (`parse_positions`' doc).
    use vike_model::events::PositionSide;
    let sides: Vec<PositionSide> = positions.iter().map(|p| p.position_side).collect();
    assert!(
        sides == [PositionSide::Both] || sides == [PositionSide::Long, PositionSide::Short],
        "IG reports one BOTH row, or a LONG and a SHORT row for side-by-side deals: {sides:?}"
    );
    println!(
        "position for {SYMBOL}: qty={} avg_px={} side={:?}",
        positions[0].qty, positions[0].average_price, positions[0].position_side
    );

    println!(
        "ig reconcile fetch smoke green: balance+orders+fills+positions all fetched & parsed live"
    );
}

/// The PAGED fills read (an epic admitted) over a window long enough to need more than one page, against the
/// live demo gateway: IG refuses its own `next` link when the window's start falls in UK summer time (the
/// offset it writes into `from`), and the read follows it with OUR `from` instead
/// (`reconcile/mod.rs`'s `next_activity_query`). Run BY NAME, never in the nightly lane (it spends a login and
/// reads up to ten pages):
///
///     cargo test -p vike-ig --test ig_smokes ig_reconcile_smoke::ig_activity_paging_smoke -- --ignored --nocapture
///
/// READ-ONLY. The windows are tried widest first: one that holds more than ten pages fails the pass by design
/// (a short report is never passed off as the whole window), so a narrower one is tried; any OTHER failure
/// (a refused next link) fails the test at once, as does a report with no id. It prints how many reports are
/// keyed on a close's `dealReference` (`trade_id == venue_order_id`): the closes the account's history holds.
#[test]
#[ignore = "live demo; needs a demo ig account's credentials — read-only, run by name (see doc)"]
fn ig_activity_paging_smoke() {
    let Some(c) = config() else {
        eprintln!("skip: no demo ig account credentials");
        return;
    };
    common::hold_kept_list();
    let Some(client) = vike_ig::recon_client(&c, SYMBOL) else {
        eprintln!("skip: IG demo login failed (creds present but session not established)");
        return;
    };
    client.admit_symbol("GBPUSD"); // a second symbol: the read is paged only then
    let day_ms = 24 * 60 * 60 * 1000_i64;
    let mut last = String::new();
    for days in [120, 60, 30, 14] {
        match client.fetch_fill_reports(vike_model::now_ms() - days * day_ms) {
            Ok(fills) => {
                let closes =
                    fills.iter().filter(|f| f.trade_id == f.venue_order_id.as_str()).count();
                println!(
                    "ig activity paging smoke green: {} day window, {} fill reports, {closes} keyed on a close's reference",
                    days,
                    fills.len()
                );
                assert!(
                    fills.iter().all(|f| !f.trade_id.text().is_empty()),
                    "a report carries no id"
                );
                return;
            }
            // too long a window is the pass's own refusal (a short report is never the whole window): narrow it
            Err(e) if e.contains("more pages than a pass reads") => {
                println!("{days} day window: {e}");
                last = e;
            }
            // anything else, a refused next link included, is the defect this smoke pins
            Err(e) => panic!("the paged fills pass failed over a {days} day window: {e}"),
        }
    }
    panic!("no window could be read through the paged fills pass: {last}");
}
