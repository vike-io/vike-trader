//! The helpers more than one `trade` member shares, compiled once in the group binary (`tests/trade.rs`).

use std::time::Duration;

use vike_gatewayhub_client::proto::AdapterReply;
use vike_gatewayhub_client::trade::{TradeError, TradeLease, TradeLinkState};
use vike_log::poll::wait_until;

/// **The adapter's answer, asked again across a link drop, as the tradehub's re-teaching worker asks**
/// (`crates/vike-tradehub/src/venue_backend/gateway/reteach.rs`'s `restart_adapter` call, on its retry ladder). A
/// request on a lease between connections is refused at once (`TradeError::LinkDown`: never sent), one in flight
/// when the connection drops fails (`TradeError::LinkLost`), and the lease redials by itself. On a starved box the
/// lease's test heartbeat (`fast_trade_timings`: 1.5 s of silence against the fake peer's 500 ms period) calls a live
/// link dead, so a test that saw the link `Up` cannot assume it still is when its request reaches the link thread.
/// `ask` is asked again once the link is back up (the event, not a sleep), a bounded number of times.
pub(crate) fn adapter_answer(
    session: &TradeLease,
    ask: impl Fn(&TradeLease) -> Result<AdapterReply, TradeError>,
) -> AdapterReply {
    let mut last = String::new();
    for _ in 0..5 {
        match ask(session) {
            Ok(reply) => return reply,
            Err(TradeError::LinkDown(why) | TradeError::LinkLost(why)) => {
                assert!(
                    wait_until(Duration::from_secs(5), || session.link_state()
                        == TradeLinkState::Up),
                    "the lease never came back up after: {why}"
                );
                last = why;
            }
            Err(e) => panic!("the adapter start was not answered: {e:?}"),
        }
    }
    panic!("the link dropped under every adapter start; the last: {last}");
}

/// The adapter start a member sends when it restarts the adapter: BTCUSDT with recon, no trigger and a
/// route key the fake peer ignores.
pub(crate) fn start_args() -> vike_gatewayhub_client::proto::AdapterStart {
    vike_gatewayhub_client::proto::AdapterStart {
        rid: 0,
        symbol: "BTCUSDT".into(),
        declared_legs: Vec::new(),
        reconcile_enabled: true,
        takes_trigger: false,
        risk: None,
        market_slippage: None,
        halt_admit: vike_model::HaltAdmit::Admit,
        withhold: None,
        account_leverage: None,
        read_account_currency: false,
        route_key: vike_model::accounts::account_keys::AccountRef::from_word("binance")
            .expect("a key"),
    }
}

/// `key`'s text in the test table, the one the fake peer, the lane and `vike_order_sessions::test_support::key` name
/// orders in: what an assertion compares.
pub(crate) fn text(key: vike_model::orders::client_id::OrderIdKey) -> String {
    vike_order_sessions::test_support::table().render(key).to_string()
}
