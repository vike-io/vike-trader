//! LIVE read-only smoke for the SOCKET `ReconcileClient`
//! (`vike_ibkr::reconcile::socket::ReconcileClientIbkrSocket`, decision 0140) — proves the real client
//! connects on its own API client id, pins the conId, and fetches AND parses order, fill, position
//! and balance reports against a running IB Gateway logged into the PAPER account, not just the
//! constructed rows `tests/ibkr_socket_reconcile_parse.rs` exercises offline. The owner runs it
//! before `hybrid` is ever considered for ibkr:
//!
//!     cargo test -p vike-ibkr --features ibkr --test ibkr_smokes -- --ignored --nocapture ibkr_socket_reconcile_smoke::
//!
//! READ-ONLY: places NO order and never touches the account. Triple-gated: `#[ignore]`;
//! self-skips unless a demo ibkr account holding an `ACCOUNT`, on the `socket` backend, exists and
//! the gateway answers; and a hard assert refuses anything but a paper `DU…` account (every read is
//! filtered to that account, so a live gateway's rows are never reported here).
//!
//! It also PRINTS the executions this connection can see per placing client id
//! (`ReconcileClientIbkrSocket::executions_by_client_id`). Run it after the exec client has a fill
//! today (e.g. a marketable paper order): if the exec client id is absent from the map, IB shows a
//! non-master client id only its own executions, and the reconcile client needs the Gateway's
//! Master API client id (the module doc of `src/reconcile/socket.rs`, question 1). A flat account with no
//! fill today shows an empty map and settles nothing.
#![cfg(feature = "ibkr")]

use crate::common::{SOCKET_RECONCILE_CLIENT_ID, ibkr_settings};

use vike_execution::recon::ReconcileClient;
use vike_ibkr::config::load_ibkr_config_from;
use vike_ibkr::reconcile::socket::ReconcileClientIbkrSocket;
use vike_model::AccountTier;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountLabel;
use vike_venues::IbkrBackend;

/// The user name (decision 0290); the box's kept ibkr row (`AAPL.SMART.USD`) is what the bridge reads.
const SYMBOL: &str = "AAPL";

#[test]
#[ignore = "network + a running IB Gateway logged into a paper DU… account — run manually (see module doc)"]
fn ibkr_socket_reconcile_fetch_smoke() {
    vike_log::test_init();

    let settings_dir = std::env::var("VIKE_SETTINGS_DIR").ok();
    let dir = vike_secrets::smoke_directory();
    let creds = dir.credentials_for("ibkr", &AccountLabel::Default, AccountTier::Demo);
    let Some(mut config) =
        load_ibkr_config_from(AccountTier::Demo, &creds, &ibkr_settings(settings_dir.as_deref()))
    else {
        eprintln!("skip: no demo ibkr account holding an `ACCOUNT` in the settings database");
        return;
    };
    if config.backend == IbkrBackend::Cpapi {
        eprintln!("skip: venue.ibkr.demo.backend is cpapi; this smoke reads the IB Gateway");
        return;
    }
    // Its own id, never the daemon's; `client_id` stays the account's, whose fills it reads (it dials no exec).
    config.reconcile_client_id = SOCKET_RECONCILE_CLIENT_ID;
    // HARD SAFETY: paper only — this assert stays a hard failure, never a skip.
    assert!(
        config.account.starts_with("DU"),
        "smoke must target a paper (DU\u{2026}) account, got {}",
        config.account
    );
    eprintln!(
        "gateway {}:{} exec client id {} recon client id {}",
        config.host, config.port, config.client_id, config.reconcile_client_id
    );

    let client = match ReconcileClientIbkrSocket::connect(
        &config,
        SYMBOL,
        vike_order_sessions::test_support::table(),
    ) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("skip: ReconcileClientIbkrSocket::connect failed (gateway/conId): {e}");
            return;
        }
    };

    let orders = client.fetch_order_status_reports(0).expect("fetch_order_status_reports");
    eprintln!("open orders on {SYMBOL}: {}", orders.len());
    for o in &orders {
        assert_eq!((o.venue, o.symbol.as_str()), (Venue::Ibkr, SYMBOL));
        assert!(o.qty.is_finite() && o.qty >= 0.0, "implausible order qty: {}", o.qty);
        assert!(o.side == 1 || o.side == -1, "side must be ±1: {}", o.side);
        eprintln!(
            "  order {} {:?} {:?} qty={} filled={}",
            o.venue_order_id, o.status, o.order_type, o.qty, o.filled_qty
        );
    }

    let fills = client.fetch_fill_reports(0).expect("fetch_fill_reports");
    eprintln!("today's fills on {SYMBOL} by exec client {}: {}", config.client_id, fills.len());
    for f in &fills {
        assert_eq!((f.venue, f.symbol.as_str()), (Venue::Ibkr, SYMBOL));
        assert!(f.last_qty.is_finite() && f.last_qty > 0.0, "fill qty must be > 0: {}", f.last_qty);
        assert!(f.side == 1 || f.side == -1, "side must be ±1: {}", f.side);
    }
    let seen = client.executions_by_client_id().expect("executions_by_client_id");
    eprintln!(
        "executions visible to recon client id {} today, per placing client id: {seen:?} \
         (exec client id {} {})",
        config.reconcile_client_id,
        config.client_id,
        if seen.contains_key(&config.client_id) { "IS visible" } else { "is NOT in the map" }
    );

    let positions = client.fetch_position_status_reports().expect("fetch_position_status_reports");
    assert!(!positions.is_empty(), "the socket recon must echo {SYMBOL} even when flat");
    for p in &positions {
        assert_eq!((p.venue, p.symbol.as_str()), (Venue::Ibkr, SYMBOL));
        assert!(p.qty.is_finite() && p.average_price.is_finite(), "implausible position: {p:?}");
    }
    eprintln!("position: qty={} avg_px={}", positions[0].qty, positions[0].average_price);

    // The BALANCE seed `quarantine` writes: the `$LEDGER:ALL` `CashBalance` in USD (the BASE block
    // only when it declares USD as the base), else no seed.
    let balance = client.fetch_balance().expect("fetch_balance");
    eprintln!("USD cash balance: {balance:?}");
    if let Some(b) = balance {
        assert!(b.is_finite(), "implausible balance: {b}");
    }
    // A login that manages only this account reads the ledger under the stamp the Gateway puts on its rows (`All`), so
    // the cash MUST be there: `None` is the original silent failure (2026-10-20). A login that manages several is
    // reported as none by design (one WARN line at connect), so nothing is asserted for it.
    if client.ledger_account() != config.account {
        assert!(
            balance.is_some(),
            "a one-account login must report its USD cash (the ledger rows were not read)"
        );
    }

    eprintln!(
        "IBKR socket reconcile fetch smoke green: orders + fills + positions + balance fetched & \
         parsed live (account untouched)"
    );
}
