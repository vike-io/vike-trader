//! LIVE demo smoke for cTrader's own live-mount seam (decision 0088, step B5) — proves
//! `vike_ctrader::adapter::live_runtime_for_account` end-to-end against the REAL cTrader demo endpoint
//! (`demo.ctraderapi.com:5035`): its OAuth-token cred-load
//! (`CtraderConfig::from_credentials_with_store`), the blocking protobuf/TLS exec handshake,
//! the dedicated `ReconcileClient` on its own authed socket, and the handshake-resolved instrument grid
//! it hands back — i.e. everything that function builds. This is the bridge-level twin of
//! `crates/bridges/ctrader/tests/ctrader_demo_smoke.rs` (exec) and
//! `crates/bridges/ctrader/tests/ctrader_reconcile_smoke.rs` (recon): those prove the pieces in
//! isolation, this proves `live_runtime_for_account` composing them.
//!
//! ⚠ **Moved here from vike-tradehub-core's own tests directory (this same filename) when B5 landed.** That
//! file proved the merged `vike_tradehub_core::make_engine("ctrader", …)` arm end-to-end; this venue's OAuth
//! load / handshake / recon / halt-admit wiring no longer lives inline in that arm — it lives in
//! this crate's own `start::live_runtime_for_account` — so the smoke moved with the code it proves
//! (the twin of the sibling PR's own reasoning for the `dukascopy_sidecar_holder.rs` split, and named
//! in decision 0088's Verdict 3 as a smoke that "moves to `crates/bridges/ctrader` once B5 lands").
//! The port changes only WHICH function builds the client and reconcile handle: the original already
//! submitted straight through the returned `ExecutionClient`, bypassing `vike_tradehub_core`'s
//! `RiskGate`/`Engine` wrapping entirely, so nothing about what this test PROVES changes.
//!
//! ⚠ **What this move DROPS, deliberately.** The composition root's OWN concerns — the
//! account row's arming TIER, and the mandatory live risk budget
//! `vike_tradehub_core::require_live_risk_budget` enforces — are no longer exercised by any LIVE-network
//! test. Both are pure/offline logic with their own coverage in `crates/vike-tradehub-core`'s unit tests, and
//! neither is this bridge's job to gate: `live_runtime_for_account` takes no `AdapterPolicy` and no tier
//! at all — it dials the demo host, and `crates/bridges/ctrader/src/adapter.rs`'s module doc carries
//! the demo-only rule that keeps a live account away from it.
//!
//!     cargo test -p vike-ctrader --test integration -- --ignored --nocapture ctrader_live_mount_smoke::
//!
//! Places a REAL EURUSD demo round-trip through the started `ExecutionClient` — a min-volume BUY
//! market order, then a `reduce_only` flatten that `ExecutionClientCtrader::submit` routes to
//! `ProtoOAClosePositionReq` against the tracked open position (NOT a plain opposite
//! `ProtoOANewOrderReq`, which on the demo's HEDGING account OPENS an opposing hedged position
//! instead of netting flat) — and asserts the account is left flat via the start's OWN reconcile
//! handle. The FLAT proof is MODE-AGNOSTIC: the venue's NET signed EURUSD position quantity must be
//! ≈ 0 (truly flat at the venue, netting or hedging alike), which the old opposite-order flatten
//! could not achieve on a hedging account. Standing user authorization exists to place real DEMO
//! orders; the account is left flat.
//!
//! Credentials are the DEFAULT demo account's — its `ACCESS_TOKEN`/`REFRESH_TOKEN`/optional
//! `ACCOUNT_ID` and the venue's `CLIENT_ID`/`CLIENT_SECRET` — resolved through
//! `vike_secrets::smoke_directory` — the SAME account credentials `live_runtime_for_account` reads —
//! and gated on the SAME `CtraderConfig::from_credentials` shape that function's own loader gates
//! on. Absent creds → the test SKIPS (the live gate); it is also `#[ignore]`d, so CI never runs it
//! (which keeps CI green — there are no creds there).
//!
//! Weekend caveat: the FX demo is closed Fri 22:00 – Sun 22:00 GMT. A BUY that reaches no terminal
//! fill within the timeout (or is rejected) is treated as a SOFT SKIP (market likely closed — re-run
//! during FX hours), never a hard failure, and leaves the account untouched (nothing filled ⇒ still
//! flat). The flatten, by contrast, is a HARD requirement once the BUY has filled — an open
//! position must never be left behind.

use std::time::Duration;

use vike_ctrader::adapter::live_runtime_for_account;
use vike_ctrader::config::CtraderConfig;
use vike_execution::Ingest;
use vike_execution::event_channel;
use vike_execution::recon::ReconcileClient;
use vike_execution::testing::await_event;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::{HaltAdmit, OrderRequest, OrderStatusReport, PositionStatusReport, now_ms};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "EURUSD";
/// The venue's minimum EURUSD order volume in UNITS (1000 units == 100_000 centi-units == 0.01 lot;
/// see `vike_ctrader::instrument::symbols::VolumeGrid`, live-verified — mirrors `ctrader_demo_smoke.rs`).
const MIN_EURUSD_UNITS: f64 = 1000.0;
/// Bounded per-order fill wait. A demo market order that never fills within this is either a closed
/// market (weekend) or a genuine wiring fault; the BUY treats it as a soft skip, the flatten as a
/// hard failure.
const FILL_TIMEOUT: Duration = Duration::from_secs(30);
/// FLAT tolerance on the venue's NET signed EURUSD position quantity. A real close-by-position-id
/// nets the venue to exactly zero, so this is tight (mirrors `ctrader_demo_smoke.rs`).
const FLAT_TOLERANCE: f64 = 1e-6;

fn market_order(order_client_id: &str, side: i32) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Ctrader,
        symbol: SYMBOL.into(),
        side,
        qty: MIN_EURUSD_UNITS,
        order_type: vike_model::OrderType::Market,
        timestamp: now_ms(),
        ..Default::default()
    }
}

/// A `reduce_only` flatten order — the started `ExecutionClient` (`ExecutionClientCtrader::submit`) routes it
/// to `ProtoOAClosePositionReq` against the tracked open position rather than opening an opposing
/// (hedged) one. Mirrors `ctrader_demo_smoke.rs`'s `flatten_order`.
fn flatten_order(order_client_id: &str, side: i32) -> OrderRequest {
    OrderRequest { reduce_only: true, ..market_order(order_client_id, side) }
}

/// Terminal outcome of one submitted market order, drained off the ingest lane.
enum FillOutcome {
    Filled,
    Rejected(String),
    TimedOut,
}

/// Block until a TERMINAL event for `order_client_id` arrives on the ingest lane, or `total` elapses. Returns
/// the outcome (rather than panicking like the exec smoke's `wait_for_fill`) so the caller can
/// distinguish a market-closed BUY (soft skip) from a flatten failure (hard fail).
fn await_terminal(
    rx: &mut tokio::sync::mpsc::Receiver<Ingest>,
    order_client_id: &str,
    total: Duration,
) -> FillOutcome {
    await_event(rx, total, |e| match e {
        Event::OrderFilled(f) if f.order_client_id == key(order_client_id) => {
            Some(FillOutcome::Filled)
        }
        Event::OrderRejected(r) if r.order_client_id == key(order_client_id) => {
            Some(FillOutcome::Rejected(format!("{r:?}")))
        }
        _ => None, // any other event — keep draining until our order client id's terminal
    })
    .unwrap_or(FillOutcome::TimedOut) // the deadline elapsed or the ingest channel closed
}

/// The venue's NET signed EURUSD position quantity (long +, short −), summed over every EURUSD
/// position report — the mode-agnostic "am I flat?" measure (mirrors `ctrader_demo_smoke.rs`'s
/// `net_eurusd_quantity`): a hedging account's stacked long+short pair nets to ≈ 0 only after a real
/// close-by-position-id, never after an opposite-order flatten.
fn net_eurusd_quantity(positions: &[PositionStatusReport]) -> f64 {
    positions.iter().filter(|p| p.symbol == SYMBOL).map(|p| p.qty).sum()
}

/// Re-fetch the start's reconcile reports until the account reads flat (no resting SYMBOL order AND
/// net signed SYMBOL exposure ≈ 0) or a bounded number of attempts elapse — a small settle window
/// for venue state to catch up to the just-received flatten fill. Returns the LAST fetched pair; the
/// caller makes the hard assertions on it, so a genuinely-stuck non-flat state still fails loudly.
fn fetch_until_flat(
    recon: &dyn ReconcileClient,
) -> (Vec<OrderStatusReport>, Vec<PositionStatusReport>) {
    let mut orders = Vec::new();
    let mut positions = Vec::new();
    for attempt in 0..4 {
        orders = recon.fetch_order_status_reports(0).expect("fetch_order_status_reports");
        positions = recon.fetch_position_status_reports().expect("fetch_position_status_reports");
        let resting = orders.iter().any(|o| o.symbol == SYMBOL);
        if !resting && net_eurusd_quantity(&positions).abs() < FLAT_TOLERANCE {
            break;
        }
        if attempt < 3 {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    (orders, positions)
}

#[test]
#[ignore = "network + REAL cTrader demo endpoint + a demo account's creds — run manually (see module doc)"]
fn ctrader_start_live_round_trip() {
    vike_log::test_init();

    // Cred-gate on the SAME credentials AND the SAME `from_credentials` gate
    // `live_runtime_for_account` uses.
    // Absent creds → clean skip (never a CI failure; the test is also `#[ignore]`d).
    let directory = vike_secrets::smoke_directory();
    let credentials =
        directory.credentials_for("ctrader", &AccountLabel::Default, AccountTier::Demo);
    let endpoints = vike_ctrader::test_support::demo_endpoints();
    if CtraderConfig::from_credentials(&endpoints, &credentials).is_none() {
        tracing::warn!(
            target: "vike_ctrader::smoke",
            "SKIP: demo account creds absent (live gate)"
        );
        return;
    }

    let (tx, mut rx) = event_channel(256);

    // THE unit under test: `vike_ctrader::adapter::live_runtime_for_account`, decision 0088 B5's
    // bridge-owned replacement for the OAuth-load/handshake/recon/halt-admit wiring that used to
    // sit inline in `vike_tradehub_core::make_engine`'s `("ctrader", _)` arm. `recon_enabled: true` is
    // REQUIRED here, not incidental: the dedicated `ReconcileClient` handshake is gated on it, and this
    // smoke asserts the handle exists below. `HaltAdmit::default()` (`Admit`) matches every
    // deployment with no `policy.halt_admit` row.
    //
    // ⚠ Unlike the `vike_tradehub_core::make_engine` call this replaces, there is no `AdapterPolicy`
    // account tier and no risk-budget refusal to satisfy here — this function answers only "can
    // cTrader start live", not "is the composition root willing to let it". Creds present ⇒ a
    // `None` return here can only mean the handshake itself failed, which the `.expect` below
    // treats as a hard failure exactly like the original test's post-hoc
    // `live_venues.contains("ctrader")` assertion did.
    let mut runtime = live_runtime_for_account(
        &AccountLabel::Default,
        &credentials,
        &endpoints,
        // No rotation home: this test process declares no project, which is exactly what the
        // bridge's own read of the boot's state directory answered here before the venue start
        // contract.
        None,
        "", // no rotation home, so no journal record to stamp
        SYMBOL,
        true,
        &tx,
        &table(), // the smoke's own order-key table (the process's, so `key` names its orders): it is its own host
        HaltAdmit::default(),
        // A sentinel this smoke owns and never creates: it places real demo orders and must not
        // depend on a kill switch lying around on the box running it.
        std::path::Path::new("ctrader-mount-smoke-never-engaged/HALT"),
        None, // no FX login gate: a smoke logs in whenever it is run
    )
    .expect("creds present ⇒ exec connect/auth handshake must succeed");
    // Decision 0290: an order names a USER name, read through this account's own listing as the datahub keeps it.
    vike_ctrader::test_support::keep_the_accounts_listing(&runtime.symbols);

    let recon = runtime
        .reconcile
        .expect("creds present ⇒ dedicated ReconClient built on its own authed socket");

    // --- BUY: min-volume EURUSD market order through the started ExecutionClient ----------------
    // Submitted straight through `start.client` (the returned boxed `ExecutionClient`), bypassing
    // `vike_tradehub_core`'s `RiskGate`/`Engine` wrapping exactly like the exec smoke — a
    // nominal-equity start must not spuriously deny a valid venue-minimum demo order; the
    // `risk_properties` wiring this function resolves is proven by
    // `crates/vike-tradehub-core`'s own PR-2b coverage.
    let buy_order_client_id = format!("vtrctradermount{}", now_ms() % 100_000_000);
    runtime.client.submit(&market_order(&buy_order_client_id, 1), &table()).unwrap();
    match await_terminal(&mut rx, &buy_order_client_id, FILL_TIMEOUT) {
        FillOutcome::Filled => {
            tracing::info!(target: "vike_ctrader::smoke", "buy {buy_order_client_id} filled")
        }
        FillOutcome::Rejected(reason) => {
            tracing::warn!(
                target: "vike_ctrader::smoke",
                %reason,
                "SOFT SKIP: BUY rejected (FX demo likely closed — re-run during FX market hours). Nothing filled ⇒ account still flat."
            );
            return;
        }
        FillOutcome::TimedOut => {
            tracing::warn!(
                target: "vike_ctrader::smoke",
                "SOFT SKIP: BUY never reached a terminal fill within {FILL_TIMEOUT:?} (FX demo likely closed — re-run during FX market hours). Nothing filled ⇒ account still flat."
            );
            return;
        }
    }

    // --- FLATTEN: reduce_only close-by-position-id. A fill here is REQUIRED — never leave an open
    // position. `reduce_only` routes to `ProtoOAClosePositionReq` (not an opposite order), so it nets
    // flat even on the demo's HEDGING account. ---------------------------------------------------
    let flat_order_client_id = format!("vtrctradermount{}f", now_ms() % 100_000_000);
    runtime.client.submit(&flatten_order(&flat_order_client_id, -1), &table()).unwrap();
    match await_terminal(&mut rx, &flat_order_client_id, FILL_TIMEOUT) {
        FillOutcome::Filled => {
            tracing::info!(
                target: "vike_ctrader::smoke",
                "flatten {flat_order_client_id} filled via close-position"
            )
        }
        FillOutcome::Rejected(r) => panic!(
            "FLATTEN FAILED (rejected: {r}) after a filled BUY — EURUSD demo position may be OPEN; flatten it manually"
        ),
        FillOutcome::TimedOut => panic!(
            "FLATTEN FAILED (timed out) after a filled BUY — EURUSD demo position may be OPEN; flatten it manually"
        ),
    }

    // --- Assert FLAT via the start's OWN reconcile handle ----------------------------------------
    // A close-by-position-id round-trip leaves no resting order and NET-zero venue exposure. Allow a
    // brief settle for venue state to propagate past the flatten fill.
    let (orders, positions) = fetch_until_flat(recon.as_ref());

    let resting: Vec<&OrderStatusReport> = orders.iter().filter(|o| o.symbol == SYMBOL).collect();
    assert!(
        resting.is_empty(),
        "expected no resting {SYMBOL} order after the round-trip, got {}",
        resting.len()
    );

    // MODE-AGNOSTIC FLAT: the venue's NET signed EURUSD exposure must be ≈ 0. On the demo's HEDGING
    // account an opposite-order flatten would leave a stacked long+short pair (net-zero fills on the
    // wire, two OPEN positions at the venue); the `reduce_only` close-by-position-id truly nets it
    // flat. Any EURUSD row the recon still echoes must carry the right venue tag.
    for p in positions.iter().filter(|p| p.symbol == SYMBOL) {
        assert_eq!(p.venue, vike_model::Venue::Ctrader);
    }
    let net = net_eurusd_quantity(&positions);
    assert!(
        net.abs() < FLAT_TOLERANCE,
        "account not FLAT: {SYMBOL} net signed qty = {net} (venue min volume is {MIN_EURUSD_UNITS} units)"
    );

    tracing::info!(
        target: "vike_ctrader::smoke",
        "ctrader mount live smoke GREEN: live_runtime_for_account round-trip filled + flattened via close-position, venue net EURUSD exposure flat (qty={net})"
    );
}
