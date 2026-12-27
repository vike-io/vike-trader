//! Which refusals of the live start park the daemon (`live_runtime.rs`'s `LiveStartFailed`), and the one the start
//! still makes before the assembly: a box that runs nothing without the gatewayhub and holds no Trade key for it
//! (`live_runtime.rs`'s `refuse_a_box_without_the_gatewayhub_key`). Every other box starts, with no wait for the hubs or
//! the FX open (decision 0156's amendment of 2026-11-25).

use std::time::Duration;

use vike_model::AccountTier::{Demo, Paper};
use vike_model::ArmingBlock;
use vike_model::accounts::account_keys::AccountLabel;
use vike_secrets::account_directory::AccountDirectory;
use vike_tradehub_core::{AdapterPolicy, ArmingNotRunning, RuntimeError};

use super::super::live_runtime::{LiveStartFailed, refuse_a_box_without_the_gatewayhub_key};
use super::*;

/// The rows of one bybit `demo` account: a box that runs nothing without the hubs.
fn demo_rows() -> AccountDirectory {
    AdapterPolicy::default().with_account("bybit", &AccountLabel::Default, Demo).accounts
}

/// A dial whose link holds `trade_key` (empty: none).
fn dial(trade_key: &[u8]) -> GatewayDial {
    GatewayDial {
        link: vike_gatewayhub_client::client::GatewayLink::new(
            "127.0.0.1:1",
            vike_hub_protocol::auth::HubKeys::new(Vec::new(), Vec::new())
                .with_trade(trade_key.to_vec()),
        ),
        connect_wait: Duration::from_secs(1),
        progress: None,
        stop: None,
    }
}

#[test]
fn a_box_without_the_gatewayhub_key_is_refused_as_setup() {
    let refused =
        refuse_a_box_without_the_gatewayhub_key(&demo_rows(), &["bybit".to_string()], &dial(b""))
            .expect_err("nothing in this process can mint the key");
    assert!(refused.operator_needed, "setup: the supervisor parks it (exit 78)");
    assert!(
        refused.why.contains("setup needed: run `vike-trader gatewayhub setup`"),
        "{}",
        refused.why
    );
}

/// A box with the key starts whatever the hubs answer (its accounts wait NOT RUNNING, its mounts halted), and so does a
/// box with a `paper` account, key or none.
#[test]
fn a_box_with_the_key_or_a_paper_account_is_not_refused() {
    let mounted = ["bybit".to_string()];
    assert!(refuse_a_box_without_the_gatewayhub_key(&demo_rows(), &mounted, &dial(b"k")).is_ok());
    let with_paper = AdapterPolicy::default()
        .with_account("bybit", &AccountLabel::Default, Demo)
        .with_account("okx", &AccountLabel::Default, Paper)
        .accounts;
    assert!(refuse_a_box_without_the_gatewayhub_key(&with_paper, &mounted, &dial(b"")).is_ok());
}

fn not_running(venue: &str, block: ArmingBlock) -> ArmingNotRunning {
    ArmingNotRunning {
        venue: venue.to_string(),
        account: AccountLabel::Default,
        tier: Some(Demo),
        block,
    }
}

/// **Which assembly refusals park the daemon** (owner 2026-11-14: never a restart loop): a refusal only an operator
/// mends exits 78; the OS keeps the restart. No account running is always an operator's: the assembly refuses it only
/// when none waits for its venue and no strategy is mounted (one that does starts the node with no engine, owner
/// 2026-11-15 and decision 0305's ruling 3; `crates/vike-tradehub-core/src/node/hot_tests.rs`).
#[test]
fn a_refusal_only_an_operator_mends_parks_and_a_failure_of_the_os_does_not() {
    let own_cause = RuntimeError::NoAccountRuns {
        not_running: vec![not_running("bybit", ArmingBlock::NoCredentials)],
    };
    assert!(LiveStartFailed::assembly(&own_cause).operator_needed);
    assert!(
        LiveStartFailed::assembly(&RuntimeError::NoAccountRuns { not_running: Vec::new() })
            .operator_needed,
        "no rows at all"
    );
    assert!(
        !LiveStartFailed::assembly(&RuntimeError::ForwarderSpawn(std::io::Error::other("os")))
            .operator_needed
    );
    assert!(
        !LiveStartFailed::from("refusing LIVE mount: a lease is held".to_string()).operator_needed
    );
}
