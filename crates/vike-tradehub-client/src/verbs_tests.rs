//! The node's rows of the command table, role by role.

use vike_hub_protocol::access::{ROLES, Role, role_may};

use super::{command_roles, request_kind};
use crate::proto::{ObserveSubscriptionWire, Request, Topic};
use crate::wire::{AccountRequestWire, AccountVerbWire, CommandWire};
use vike_model::TradingState;

/// One request of every kind, the settings write beside the other commands.
fn one_of_every_request() -> Vec<Request> {
    let subscription =
        ObserveSubscriptionWire { topics: vec![Topic::All], ..ObserveSubscriptionWire::default() };
    let set_setting = CommandWire::SetSetting {
        file: String::new(),
        key: "policy.order_value_max".into(),
        value: "250".into(),
        confirm: None,
    };
    vec![
        Request::SubscribeWith(subscription),
        Request::FrameRead,
        Request::ObserveResync,
        Request::ObserveSeries { series: None },
        Request::Snapshot,
        Request::Command { command: CommandWire::Cancel("c-1".into()), reason: None },
        Request::Command { command: set_setting, reason: None },
        Request::Preview(CommandWire::SetTradingState(TradingState::Halted)),
        Request::Ping,
        Request::StrategyStatus,
        Request::SettingsShow,
        Request::Directory,
        Request::VenueRead {
            venue: "polymarket".into(),
            account: "DEFAULT".into(),
            kind: vike_model::VenueReadKind::Balance,
        },
        Request::AccountRestart { venue: "bybit".into(), account: "ALT".into(), engine: false },
        Request::Account(Box::new(AccountRequestWire {
            verb: AccountVerbWire::List,
            confirm: None,
        })),
        Request::Status,
    ]
}

/// **The trading hub's table, role by role** (decision 0288's amendments of 2026-11-16 and 2026-12-10): `reader`
/// reads, `trader` also commands, previews and restarts, `admin` also writes a setting and administers accounts, and
/// `backtester` sends NOTHING here but the status block, which every role may read.
#[test]
fn each_role_is_admitted_exactly_as_the_table_says() {
    const READS: [&str; 11] = [
        "SubscribeWith",
        "FrameRead",
        "ObserveResync",
        "ObserveSeries",
        "Snapshot",
        "Ping",
        "StrategyStatus",
        "SettingsShow",
        "Directory",
        "VenueRead",
        "Status",
    ];
    for request in one_of_every_request() {
        let kind = request_kind(&request);
        let admin_only = matches!(
            &request,
            Request::Account(_) | Request::Command { command: CommandWire::SetSetting { .. }, .. }
        );
        let row = command_roles(&request);
        for role in ROLES {
            let want = match role {
                Role::Backtester => kind == "Status",
                Role::Reader => READS.contains(&kind),
                Role::Trader => !admin_only,
                Role::Admin => true,
            };
            assert_eq!(role_may(role, row), want, "{role} {kind}");
        }
    }
}

/// **What each request DOES** (`CommandRoles::writes`, what the node records in the activity journal: the research-cloud
/// plan's row 11.1): every command (a submit, a cancel, a setting's write), an account's restart and every account act
/// but its two reads; never a read, a subscription, a dry run or the status block.
#[test]
fn a_command_a_restart_and_an_account_write_write_and_nothing_else_does() {
    for request in one_of_every_request() {
        let kind = request_kind(&request);
        // The sample's account act is the account LIST.
        let want = matches!(kind, "Command" | "AccountRestart");
        assert_eq!(command_roles(&request).writes, want, "{kind}");
    }
    let account = |verb| Request::Account(Box::new(AccountRequestWire { verb, confirm: None }));
    // A key name the table never reads (a credential-shaped literal reads as an environment read to the settings gate).
    let key = || "a-key".to_string();
    for verb in [
        AccountVerbWire::SetCredential { key: key(), value: "v".into() },
        AccountVerbWire::RetireCredential { key: key() },
        AccountVerbWire::Remove { id: 1 },
        AccountVerbWire::SetActive { id: 1, active: false },
    ] {
        assert!(command_roles(&account(verb)).writes);
    }
    let held = AccountVerbWire::HeldCredentials { names: vec![key()] };
    assert!(!command_roles(&account(held)).writes, "a presence read");
}
