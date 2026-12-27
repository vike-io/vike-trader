//! **A session is the account its open named, read once** (`AccountSession::account`): its live lock's name, and an
//! order naming another account of its venue conflicts with it. A label the grammar refuses never makes a session:
//! the open's decode refuses it (`vike_gatewayhub_client::proto::Request::TradeOpen`'s `account`), so no request
//! carries one to the hub and it never borrows the default account's identity.

use std::sync::Arc;

use vike_execution::testing::account_key;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::{AccountTier, OrderRequest};

use super::{AccountSessions, TradeLeaseOpenRequest};
use crate::budget::ledger::Budget;
use crate::testkit::trade::TradeLaneScript;
use crate::testkit::trade_rig::hub_config;

fn request(account: AccountRef) -> TradeLeaseOpenRequest {
    TradeLeaseOpenRequest {
        client_id: "tradehub-1".to_string(),
        account,
        tier: AccountTier::Live,
        resume: None,
        takeover: false,
        key_id: Some("nk-test".to_string()),
        closer: Arc::new(|| {}),
    }
}

#[test]
fn a_session_is_its_opens_account() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = AccountSessions::new(Arc::new(lane), hub_config(), Arc::new(Budget::new()));

    let names = |account: Option<AccountLabel>| OrderRequest {
        venue: vike_model::Venue::Binance,
        account,
        ..Default::default()
    };
    let default = hub.session_for(&request(account_key("binance")), account_key("binance"));
    assert_eq!(default.account, account_key("binance"));
    let alt = hub.session_for(&request(account_key("binance#ALT")), account_key("binance#ALT"));
    assert_eq!(alt.account.word(), "binance#ALT");
    assert!(alt.identity_conflict(&names(Some(account_key("binance#ALT").label))).is_none());
    assert!(
        alt.identity_conflict(&names(Some(AccountLabel::Default))).is_some(),
        "an order for the default account is not this session's"
    );
    assert!(alt.identity_conflict(&names(None)).is_none(), "the lease is the routing");
}
