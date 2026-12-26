use super::*;
use crate::accounts::{TRADING_ACTIVE, TRADING_HALTED, TRADING_REDUCING};
use crate::test_support::{mount, venue_block};
use vike_execution::{CoreSnapshot, VenueBlock};

/// Every text a frame of the Strategies section paints over `snapshot`.
fn strategy_texts(snapshot: &CoreSnapshot, words: &BackendNodeWords) -> Vec<String> {
    let context = egui::Context::default();
    vike_ui_theme::appearance::install(
        &context,
        &vike_ui_theme::appearance::ThemeAppearance::default(),
    );
    let out = context.run_ui(egui::RawInput::default(), |ui| {
        strategies_section(ui, snapshot, words, ThemeDisplayTimeZone::Utc);
    });
    let texts = out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .collect();
    out.drop_without_applying_deltas();
    texts
}

fn no_engine() -> CoreSnapshot {
    CoreSnapshot::empty("bybit", "BTCUSDT")
}

/// ⚠ A demo account's strategy never reads LIVE, whatever its `live` flag says: a row names the
/// book and the tier the account runs at, and NOT RUNNING and a spent budget where they stand.
#[test]
fn a_mount_row_names_its_account_and_real_tier_never_a_bare_live() {
    let mut stopped = mount("bybit", Some("live"));
    stopped.not_running = true;
    let mut spent = mount("bybit#SUB", Some("demo"));
    spent.latched = true;
    spent.stopped = true;
    let words = BackendNodeWords {
        mounts: vec![mount("bybit#DEMO", Some("demo"))],
        ..BackendNodeWords::default()
    };
    let texts = strategy_texts(&no_engine(), &words);
    for said in ["spread_maker", "bybit/DEMO", "BTCUSDT 1m", "DEMO"] {
        assert!(texts.iter().any(|t| t == said), "{said}: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "LIVE"), "{texts:?}");
    let texts = strategy_texts(
        &no_engine(),
        &BackendNodeWords { mounts: vec![stopped, spent], ..BackendNodeWords::default() },
    );
    for said in
        ["bybit/DEFAULT", "LIVE", TRADING_NOT_RUNNING, "bybit/SUB", "BUDGET SPENT", "STOPPED"]
    {
        assert!(texts.iter().any(|t| t == said), "{said}: {texts:?}");
    }
}

/// **A sandboxed mount's row says when its process restarts or stopped** (decision 0281), with its crash count, and
/// says nothing while it runs or in a state this build does not know.
#[test]
fn a_sandboxed_mount_row_says_its_process_restarts_or_stopped() {
    use vike_tradehub_client::wire::MountSandboxWire;
    let with = |state: &str, crashes: u32| {
        let mut m = mount("bybit#DEMO", Some("demo"));
        m.sandbox = Some(MountSandboxWire { state: state.into(), crashes, says: None });
        m
    };
    let words = BackendNodeWords {
        mounts: vec![with("restarting", 3), with("stopped", 5)],
        ..BackendNodeWords::default()
    };
    let texts = strategy_texts(&no_engine(), &words);
    for said in ["SANDBOX RESTARTING (3)", "SANDBOX STOPPED"] {
        assert!(texts.iter().any(|t| t == said), "{said}: {texts:?}");
    }
    let quiet = BackendNodeWords {
        mounts: vec![with("running", 2), with("paused", 0)],
        ..BackendNodeWords::default()
    };
    let texts = strategy_texts(&no_engine(), &quiet);
    assert!(!texts.iter().any(|t| t.starts_with("SANDBOX")), "{texts:?}");
}

/// ⚠ **A mount's Trading chip is its account's status**, the Accounts tab's own words: a mount on a
/// halted account says HALTED, one on an account that trades says ACTIVE, and one on an account the
/// node lists as not running says NOT RUNNING from the typed block.
#[test]
fn a_mount_row_says_the_trading_status_of_its_account() {
    let mut snapshot = no_engine();
    snapshot.portfolio.venues = vec![
        VenueBlock {
            trading_state: vike_model::TradingState::Halted,
            ..venue_block("bybit", Vec::new())
        },
        VenueBlock {
            route_key: vike_model::accounts::account_keys::AccountRef::from_word("bybit#DEMO")
                .expect("a key"),
            ..venue_block("bybit", Vec::new())
        },
    ];
    let one = |snapshot: &CoreSnapshot, route_key: &str| {
        let words = BackendNodeWords {
            mounts: vec![mount(route_key, Some("demo"))],
            ..BackendNodeWords::default()
        };
        strategy_texts(snapshot, &words)
    };
    let halted = one(&snapshot, "bybit");
    assert!(halted.iter().any(|t| t == TRADING_HALTED), "{halted:?}");
    let active = one(&snapshot, "bybit#DEMO");
    assert!(active.iter().any(|t| t == TRADING_ACTIVE), "{active:?}");
    // A spent budget is the mount's own Reducing where its account trades; a halted account outranks it.
    let latched = |route_key: &str| {
        let mut m = mount(route_key, Some("demo"));
        m.latched = true;
        strategy_texts(
            &snapshot,
            &BackendNodeWords { mounts: vec![m], ..BackendNodeWords::default() },
        )
    };
    let spent = latched("bybit#DEMO");
    assert!(spent.iter().any(|t| t == TRADING_REDUCING), "{spent:?}");
    assert!(
        !spent.iter().any(|t| t == TRADING_ACTIVE),
        "never ACTIVE beside BUDGET SPENT: {spent:?}"
    );
    assert!(latched("bybit").iter().any(|t| t == TRADING_HALTED));
    snapshot.not_running = vec![vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::from_wire("bybit", Some("DEMO")),
        tier: None,
        reason: "no credentials".to_string(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let texts = one(&snapshot, "bybit#DEMO");
    assert!(texts.iter().any(|t| t == TRADING_NOT_RUNNING), "{texts:?}");
    assert!(!texts.iter().any(|t| t == TRADING_ACTIVE), "{texts:?}");
}

/// A node that predates the fields says no tier and no account: unknown, and the bare venue, never
/// the `live` flag read as LIVE and never `DEFAULT`, which it did not say.
#[test]
fn an_older_nodes_mount_row_says_what_it_does_not_know() {
    let words = BackendNodeWords { mounts: vec![mount("", None)], ..BackendNodeWords::default() };
    let texts = strategy_texts(&no_engine(), &words);
    for said in ["bybit", TIER_UNKNOWN] {
        assert!(texts.iter().any(|t| t == said), "{said}: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "LIVE" || t.contains("DEFAULT")), "{texts:?}");
    assert_eq!(
        strategy_texts(&no_engine(), BackendNodeWords::NONE),
        [NO_STRATEGIES],
        "no row, and it says so"
    );
}

/// K-1, a mount's route key against the frame's blocks (`MountViewWire::route_key`, an `AccountNamed`, matched with a
/// block's typed key): a mount finds the block of the account it carries, and one on an account this build cannot name
/// (`kalshi#X`, a newer node's) is shown by its word and finds no block, never a known account's; its unknown tier word
/// reads as not said.
#[test]
fn k1_a_mount_finds_its_accounts_block_by_its_typed_key_and_an_unknown_key_finds_none() {
    let mut snapshot = no_engine();
    snapshot.portfolio.venues = vec![VenueBlock {
        trading_state: vike_model::TradingState::Halted,
        ..venue_block("bybit", Vec::new())
    }];
    let texts = |m| {
        strategy_texts(
            &snapshot,
            &BackendNodeWords { mounts: vec![m], ..BackendNodeWords::default() },
        )
    };
    assert!(texts(mount("bybit", Some("live"))).iter().any(|t| t == TRADING_HALTED));
    let unknown = texts(mount("kalshi#X", Some("staging")));
    for said in ["kalshi/X", TIER_UNKNOWN] {
        assert!(unknown.iter().any(|t| t == said), "{said}: {unknown:?}");
    }
    assert!(!unknown.iter().any(|t| t == TRADING_HALTED), "never bybit's block: {unknown:?}");
}
