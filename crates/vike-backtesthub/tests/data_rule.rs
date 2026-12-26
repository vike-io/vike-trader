//! **The box's data rule on the backtest plane** (`config.backtester_closed_data`, the research cloud's row 9.1),
//! through a keyed daemon: a `backtester` device's run of a closed provider's bars is refused by name
//! (`data.rule.provider_closed`), never answered empty; an `admin` device's same run reads them; and a box with no row
//! closes nothing. The store wrapper's every door (the account's rows, a market, an open rule) is
//! `crates/vike-backtesthub/src/backtesthub_server/ruled_store_tests.rs`'s.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::thread;

use vike_backtesthub::backtesthub_server::{StudyDirs, serve_authed};
use vike_backtesthub::studio_run::StrategyFiles;
use vike_backtesthub_client::BacktesthubClient;
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey};
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{DataRule, SeriesOrigin, Venue};

/// A bar run of binance's BTCUSDT minutes, the tape [`seeded`] holds.
const PROFILE: &str = r#"
[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1m"
from = "0"
to = "100000000"

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = { order_units = 1.0 }
symbol = "BTCUSDT"
"#;

/// 400 one-minute BTCUSDT bars under binance.
fn seeded() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    let bars = vike_studio_core::test_support::walk::random_walk_bars(400, 60_000, Some("BTCUSDT"));
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    store
        .append_bars(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", minute, &bars, None)
        .expect("seed");
    Arc::new(store)
}

/// A keyed daemon over [`seeded`] whose access list holds `key` under `role`, its `backtester` connections judged
/// by `rule`; a `.rs` file is built in this process (`StrategyFiles::stand_in`).
fn spawn(key: &DeviceKey, role: &str, rule: DataRule) -> SocketAddr {
    let entry = AccessEntry {
        person: "alice".into(),
        device: "laptop".into(),
        role: role.into(),
        public_key: key.public_key().to_vec(),
        revoked: false,
    };
    let id = key.key_id();
    let list = AccessList::new(move |key_id| (key_id == id).then(|| entry.clone()));
    let keys = HubKeys::new(b"observe-rule".to_vec(), b"control-rule".to_vec()).with_access(list);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let study = StudyDirs {
        strategies: StrategyFiles::stand_in(vike_strategy_lab::stand_in),
        backtester_rule: rule,
        ..StudyDirs::working_directory()
    };
    thread::spawn(move || {
        let _ = serve_authed(listener, seeded(), study, Some(keys), SERVER_IDLE_READ_TIMEOUT);
    });
    addr
}

/// [`PROFILE`]'s run by a device of `role` on a daemon whose rule is `row`.
fn run_as(role: &str, row: Option<&str>) -> Result<String, String> {
    let (key, _) = DeviceKey::generate().expect("a device key");
    let rule = row.map(|row| DataRule::parse(row).expect("the row reads")).unwrap_or_default();
    let addr = spawn(&key, role, rule);
    let mut client =
        BacktesthubClient::connect_authed(addr, &HubKeys::of_device(key), Scope::Write)
            .expect("the device authenticates at Write");
    client.run_backtest(PROFILE).map_err(|e| e.to_string())
}

/// A `backtester` is refused a closed provider's bars by the rule's own id: the run reads nothing and says why.
#[test]
fn a_backtesters_run_of_a_closed_providers_bars_is_refused_by_name() {
    let why =
        run_as("backtester", Some("exec_fill,exec_order,equity,binance")).expect_err("refused");
    assert!(why.contains("data.rule.provider_closed") && why.contains("binance"), "{why}");
}

/// The owner's `admin` device runs over what the box closes to a `backtester`, and a box with no row closes nothing.
#[test]
fn an_admin_and_a_box_with_no_row_read_everything() {
    let row = Some("exec_fill,exec_order,equity,binance");
    let report = run_as("admin", row).expect("an admin's run reads the bars");
    assert!(
        serde_json::from_str::<serde_json::Value>(&report).is_ok_and(|v| v.is_object()),
        "{report}"
    );
    let report = run_as("backtester", None).expect("no row closes nothing");
    assert!(
        serde_json::from_str::<serde_json::Value>(&report).is_ok_and(|v| v.is_object()),
        "{report}"
    );
}
