//! **The paper-only node's live prices** (`paper_feeds.rs`'s `wire_paper_feeds`, the owner's yes of 2026-11-16): the
//! keyless venues its mounts trade are wired through the live arm's own feed arms over an unarmed table, a manual
//! market buy on the paper engine fills at the ask of the quote the feed delivers, a credentialed venue is never
//! dialled, and a price path that is away wires nothing and says why.

use super::*;
use crate::feeds::DatahubProbe;
use crate::tradehub_cli::paper_feeds::wire_paper_feeds;
use vike_execution::Command;
use vike_log::poll::wait_until;
use vike_model::InstrumentKey;
use vike_model::Venue;
use vike_model::{OrderIntent, OrderRequest, OrderType};

/// A constructor that hands every arm an acknowledging feed and KEEPS the sink it was given (the test pushes the
/// venue's quotes through it), recording each venue it was asked for and the network the dial named (`None` is the
/// main network); `refused` makes its datahub probe answer no.
#[derive(Default)]
struct Keeping {
    sinks: Mutex<Vec<Dialled>>,
    refused: Option<String>,
}

/// One dial [`Keeping`] was asked for.
struct Dialled {
    venue: String,
    network: Option<String>,
    sink: Arc<dyn DataClientSink>,
}

impl Keeping {
    fn asked(&self) -> Vec<String> {
        self.sinks.lock().expect("sinks").iter().map(|d| d.venue.clone()).collect()
    }

    fn networks(&self) -> Vec<(String, Option<String>)> {
        let sinks = self.sinks.lock().expect("sinks");
        sinks.iter().map(|d| (d.venue.clone(), d.network.clone())).collect()
    }
}

impl StrategyLaneFactories for Keeping {
    crate::testutil::scripted_strategy!();

    fn client(
        &self,
        venue: &str,
        network: Option<&str>,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        let network = network.map(str::to_string);
        self.sinks.lock().expect("sinks").push(Dialled { venue: venue.to_string(), network, sink });
        Ok(Box::new(super::super::StubFeed::default()))
    }

    fn datahub_probe(&self, _venues: &[String]) -> Option<DatahubProbe> {
        let refused = self.refused.clone();
        Some(DatahubProbe::new(move || refused.clone().map(Into::into)))
    }
}

/// A HALT sentinel this test owns and never creates (`deribit.rs`'s `own_sentinel`, the same reason).
fn own_sentinel() -> PathBuf {
    std::env::temp_dir()
        .join(format!("vike-tradehub-paper-only-prices-{}", std::process::id()))
        .join("HALT")
}

/// A 1m mount of `venue` on `symbol`.
fn mount(venue: Venue, symbol: &str, tick_size: f64) -> MountPlacement {
    MountPlacement::new(venue, symbol, 100_000.0, tick_size)
}

/// A mount that trades nothing itself: the order is the operator's.
struct Idle;

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for Idle {}

/// **A keyless venue is priced, a credentialed one is not dialled, and a manual market buy fills at the ask**: a
/// paper-only node mounting deribit (keyless) and oanda (credentialed) wires deribit's feed alone, says it prices
/// deribit, and the paper deribit engine fills an operator's market buy at the ask of the quote that feed delivers.
#[test]
fn a_paper_only_node_prices_its_keyless_venue_and_a_market_buy_fills_at_the_ask() {
    let symbol =
        super::fixture_account_symbol("deribit").expect("a deribit account states a symbol");
    let deribit = mount(Venue::Deribit, symbol, 0.5);
    let oanda = mount(Venue::Oanda, "EUR_USD", 0.00001);
    let sentinel = own_sentinel();
    assert!(!sentinel.exists(), "the pinned sentinel must not exist: {}", sentinel.display());
    let core = vike_tradehub_core::build_paper_strategy_core_with(
        vike_tradehub_core::MountBuild { strategy: Box::new(Idle).into(), spec: deribit.clone() },
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(sentinel),
            ..Default::default()
        },
    );
    let ctors = Keeping::default();

    let wired = wire_paper_feeds(&[deribit.clone(), oanda], &core.handle, &ctors);

    assert_eq!(
        wired.priced,
        [vike_model::Venue::Deribit],
        "the keyless venue is priced, the credentialed one is not"
    );
    assert_eq!(wired.unavailable, None);
    assert_eq!(wired.feeds.len(), 1);
    assert_eq!(ctors.asked(), ["deribit"], "oanda's feed is never dialled on a paper-only node");

    core.handle.send_command(Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        order_client_id: vike_order_sessions::OrderSessions::of_face(core.handle.order_sessions())
            .parse("paper-buy-1"),
        venue: vike_model::Venue::Deribit,
        symbol: symbol.into(),
        side: 1,
        qty: 0.001,
        order_type: OrderType::Market,
        ..Default::default()
    }))));
    assert!(
        wait_until(Duration::from_secs(10), || core
            .handle
            .snapshot()
            .order("paper-buy-1")
            .is_some()),
        "the market buy never reached the paper book"
    );
    let sink = Arc::clone(&ctors.sinks.lock().expect("sinks")[0].sink);
    let filled = wait_until(Duration::from_secs(10), || {
        sink.quote(
            InstrumentKey::new(Venue::Deribit, symbol),
            vike_marketdata::TickQuote {
                timestamp: vike_model::now_ms(),
                local_timestamp: vike_model::now_ms(),
                bid: 49_990.0,
                ask: 50_010.0,
                bid_size: 1_000.0,
                ask_size: 1_000.0,
                symbol: symbol.into(),
            },
        );
        !core.fills.lock().expect("fills").is_empty()
    });
    assert!(filled, "no quote from the wired feed filled the market buy");
    let fill = core.fills.lock().expect("fills")[0].clone();
    assert_eq!((fill.side, fill.price), (1, 50_010.0), "a market buy pays the ask, never the mid");

    let mut feeds = wired.feeds;
    for feed in &mut feeds {
        feed.shutdown();
    }
    core.handle.shutdown_and_join();
}

/// **A price path that is away wires nothing and says why** (the live arm's feed gate): the datahub probe's refusal
/// is the `unavailable` cause the ready banner prints after `PRICE FEEDS UNAVAILABLE`, no venue is priced and no feed
/// is dialled. A node mounting only credentialed venues asks nothing at all.
#[test]
fn a_paper_only_node_whose_price_path_is_away_prices_nothing_and_says_why() {
    let symbol =
        super::fixture_account_symbol("deribit").expect("a deribit account states a symbol");
    let deribit = mount(Venue::Deribit, symbol, 0.5);
    let sentinel = own_sentinel();
    let core = vike_tradehub_core::build_paper_strategy_core_with(
        vike_tradehub_core::MountBuild { strategy: Box::new(Idle).into(), spec: deribit.clone() },
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(sentinel),
            ..Default::default()
        },
    );
    let why = "the tradehub holds no strategy-lane key (VIKE_DATAHUB_TRADE_KEY)".to_string();
    let away = Keeping { refused: Some(why.clone()), ..Keeping::default() };

    let wired = wire_paper_feeds(std::slice::from_ref(&deribit), &core.handle, &away);
    assert!(wired.priced.is_empty() && wired.feeds.is_empty());
    assert_eq!(wired.unavailable, Some(crate::feeds::FeedsDown::from(why)));
    assert!(away.asked().is_empty(), "nothing is dialled past a refused probe");

    let credentialed = Keeping { refused: Some("never asked".into()), ..Keeping::default() };
    let wired =
        wire_paper_feeds(&[mount(Venue::Oanda, "EUR_USD", 0.00001)], &core.handle, &credentialed);
    assert!(wired.priced.is_empty() && wired.feeds.is_empty());
    assert_eq!(wired.unavailable, None, "no keyless venue, so no feed was wanted");
    core.handle.shutdown_and_join();
}

/// **A paper hyperliquid book prices on the REAL market**: with nothing armed the live arm's plan picks hyperliquid's
/// TEST network, and the paper-only arm dials the main network's public feed instead (the dial names no network,
/// `feeds/hyperliquid.rs`'s `strategy_network`), as binance's paper reads binance.com. It is a data dial only: the
/// constructor is asked for a feed and nothing else, and the paper core arms no account.
#[test]
fn a_paper_only_node_reads_hyperliquids_main_network_with_nothing_armed() {
    let symbol = super::fixture_account_symbol("hyperliquid")
        .expect("a hyperliquid account states a symbol");
    let hyperliquid = mount(Venue::Hyperliquid, symbol, 1.0);
    let unarmed = venue_feed_plan(
        &hyperliquid,
        &vike_tradehub_core::ArmingTable::default(),
        &vike_tradehub_core::AdapterPolicy::default(),
    )
    .expect("keyless hyperliquid plans over an unarmed table");
    assert!(
        matches!(unarmed, crate::StrategyLanePlan::Hyperliquid(vike_model::VenueNetwork::Testnet)),
        "the live arm's unarmed answer, which the paper arm must not take: {unarmed:?}"
    );
    assert!(matches!(
        crate::tradehub_cli::paper_feeds::on_the_real_market(unarmed),
        crate::StrategyLanePlan::Hyperliquid(vike_model::VenueNetwork::Mainnet)
    ));

    let core = vike_tradehub_core::build_paper_strategy_core_with(
        vike_tradehub_core::MountBuild {
            strategy: Box::new(Idle).into(),
            spec: hyperliquid.clone(),
        },
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(own_sentinel()),
            ..Default::default()
        },
    );
    let ctors = Keeping::default();
    let mut wired = wire_paper_feeds(std::slice::from_ref(&hyperliquid), &core.handle, &ctors);
    assert_eq!(wired.priced, [vike_model::Venue::Hyperliquid]);
    assert_eq!(
        ctors.networks(),
        [("hyperliquid".to_string(), None)],
        "the main network: the dial names no network"
    );
    for feed in &mut wired.feeds {
        feed.shutdown();
    }
    core.handle.shutdown_and_join();
}

/// The published `(state, cause)` of the PLACEHOLDER block standing in for the account `route_key` names (a
/// stand-in under the account's key), once the core published.
fn block_said(
    handle: &vike_core::CoreHandle,
    route_key: &str,
) -> Option<(vike_model::TradingState, Option<vike_model::TradingStatusCause>)> {
    handle.send_command(Command::SetTradingState(vike_model::TradingState::Active));
    wait_until(Duration::from_secs(10), || handle.snapshot().sequence > 0);
    let snap = handle.snapshot();
    let block =
        snap.portfolio.venues.iter().find(|b| {
            b.stand_in && b.route_key == vike_execution::testing::account_key(route_key)
        })?;
    block.trading_status.map(|s| (s.state(), s.cause()))
}

/// **The switch-off arm follows the live arm's rule** (decision 0305's ruling 3, parity): a mount on a `demo`
/// account (the live switch off) and one naming an account NO row names do not refuse the daemon. Both accounts are
/// listed NOT RUNNING with why, and the paper core gives neither a paper book: each mount waits on its account's
/// placeholder, which says `AccountNotRunning` with the row's block.
#[test]
fn a_paper_node_starts_a_mount_on_an_account_that_does_not_run_halted_and_lists_why() {
    let demo = buy_hold_mount("bybit", false);
    let alt = vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a label");
    let mut unrowed = buy_hold_mount("bybit", false);
    unrowed.spec.account = Some(alt);
    unrowed.spec.symbol = "ETHUSDT".to_string();
    unrowed.spec.controller_id = Some("alt-buy-hold".to_string()); // one mount id each
    let accounts = SeamPolicy::armed(&[("bybit", vike_model::AccountTier::Demo)]).accounts;
    let resolved = [demo, unrowed];
    let not_running =
        crate::tradehub_cli::paper::paper_arm_accounts(&resolved, accounts, None).not_running;
    let listed: Vec<(String, Option<vike_model::ArmingBlock>)> =
        not_running.iter().map(|nr| (nr.route_key(), nr.block)).collect();
    assert!(
        listed.contains(&("bybit".to_string(), Some(vike_model::ArmingBlock::LiveSwitchOff))),
        "{listed:?}"
    );
    assert!(
        listed.contains(&("bybit#ALT".to_string(), Some(vike_model::ArmingBlock::NoAccountRow))),
        "{listed:?}"
    );

    let [demo, unrowed] = resolved;
    let core = vike_tradehub_core::build_paper_multi_strategy_core_with(
        vec![demo.into_build(), unrowed.into_build()],
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(own_sentinel()),
            not_running,
            ..Default::default()
        },
    );
    let said = |block| {
        let cause = vike_model::TradingStatusCause::of_arming(block);
        assert!(cause.is_some(), "the control: {block:?} is a not-running reason");
        Some((vike_model::TradingState::Halted, cause))
    };
    assert_eq!(block_said(&core.handle, "bybit"), said(vike_model::ArmingBlock::LiveSwitchOff));
    assert_eq!(block_said(&core.handle, "bybit#ALT"), said(vike_model::ArmingBlock::NoAccountRow));
    assert!(core.fills.is_empty(), "no paper book stands in for an account that does not run");
    // The accounts' engines: a placeholder stands in under the account's key and is no engine of it.
    let keys: Vec<String> = core
        .handle
        .snapshot()
        .portfolio
        .venues
        .iter()
        .filter(|b| !b.stand_in)
        .map(|b| b.route_key.word())
        .collect();
    assert!(
        !keys.iter().any(|k| k == "bybit"),
        "no paper engine under the account's key: {keys:?}"
    );
    core.handle.shutdown_and_join();
}

/// **A mount on bybit's DEFAULT account, which does not run, beside a mount on a bybit `paper` account starts**
/// (decision 0338's known gap, amended 2026-12-24): the paper account's book runs under its own key, `bybit#ALT`, and
/// the waiting mount waits on its account's placeholder under `bybit`, where no paper book runs for it to trade.
#[test]
fn a_paper_node_starts_a_waiting_default_account_beside_a_paper_book_of_its_venue() {
    let demo = buy_hold_mount("bybit", false);
    let alt = vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a label");
    let mut paper = buy_hold_mount("bybit", false);
    paper.spec.account = Some(alt);
    paper.spec.symbol = "ETHUSDT".to_string();
    let accounts = vike_tradehub_core::AdapterPolicy::default()
        .with_account(
            "bybit",
            &vike_model::accounts::account_keys::AccountLabel::Default,
            vike_model::AccountTier::Demo,
        )
        .with_account("bybit", &alt, vike_model::AccountTier::Paper)
        .accounts;
    let resolved = [demo, paper];
    let not_running =
        crate::tradehub_cli::paper::paper_arm_accounts(&resolved, accounts, None).not_running;
    let listed: Vec<String> = not_running.iter().map(|nr| nr.route_key()).collect();
    assert_eq!(listed, ["bybit"], "only the default account waits");

    let [demo, paper] = resolved;
    let core = vike_tradehub_core::build_paper_multi_strategy_core_with(
        vec![demo.into_build(), paper.into_build()],
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(own_sentinel()),
            not_running,
            ..Default::default()
        },
    );
    let cause = vike_model::TradingStatusCause::of_arming(vike_model::ArmingBlock::LiveSwitchOff);
    assert_eq!(
        block_said(&core.handle, "bybit"),
        Some((vike_model::TradingState::Halted, cause)),
        "the default account's mount waits on its placeholder"
    );
    let keys: Vec<String> = core
        .handle
        .snapshot()
        .portfolio
        .venues
        .iter()
        .filter(|b| !b.stand_in)
        .map(|b| b.route_key.word())
        .collect();
    assert_eq!(keys, ["bybit#ALT"], "the one paper book runs under its own account's key");
    let books: Vec<&(String, String)> = core.fills.iter().map(|(book, _)| book).collect();
    assert_eq!(books, [&("bybit#ALT".to_string(), "ETHUSDT".to_string())], "{books:?}");
    core.handle.shutdown_and_join();
}

/// **The paper arm reads a CASH account off its row, as the live arm does** (decision 0338): a `paper` alpaca account
/// whose row states `Cash` is handed to the paper core as a cash account (its book then books every symbol `Cash`:
/// `vike_tradehub_core::StrategyCorePaperConfig::cash_accounts`), a `Cross` or unstated one is not, and a cash `paper`
/// account mounted on a perpetual does not run, refused as the live mount refuses it
/// (`vike_model::ArmingBlock::CashAccountDerivative`), so its mount starts halted on its placeholder.
#[test]
fn a_paper_node_reads_a_cash_account_off_its_row_and_runs_no_derivative_on_it() {
    use vike_model::MarginMode::{Cash, Cross};
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    let paper_row = |venue: &str, margin_mode| {
        let row = vike_secrets::AccountRow {
            margin_mode,
            ..vike_secrets::account_row(1, venue, vike_model::AccountTier::Paper, None, true)
        };
        vike_tradehub_core::AdapterPolicy::default().with_account_row(row).accounts
    };
    let alpaca = AccountRef { venue: Venue::Alpaca, label: AccountLabel::Default };
    for (mode, cash) in [(Some(Cash), vec![alpaca]), (Some(Cross), Vec::new()), (None, Vec::new())]
    {
        let mount = buy_hold_mount("alpaca", false);
        let armed = crate::tradehub_cli::paper::paper_arm_accounts(
            &[mount],
            paper_row("alpaca", mode),
            None,
        );
        assert_eq!(armed.cash, cash, "{mode:?}");
        assert!(armed.not_running.is_empty(), "{mode:?}: {:?}", armed.not_running);
    }

    let perp = buy_hold_mount("bybit", false);
    assert_eq!(perp.spec.symbol, "BTCUSDT.P", "the control: a perpetual");
    let armed = crate::tradehub_cli::paper::paper_arm_accounts(
        &[perp],
        paper_row("bybit", Some(Cash)),
        None,
    );
    assert!(armed.cash.is_empty(), "a cash account that does not run is no book's");
    let listed: Vec<(String, Option<vike_model::ArmingBlock>)> =
        armed.not_running.iter().map(|nr| (nr.route_key(), nr.block)).collect();
    assert_eq!(
        listed,
        [("bybit".to_string(), Some(vike_model::ArmingBlock::CashAccountDerivative))],
        "the perpetual's cash account does not run, and says why"
    );
    let perp = buy_hold_mount("bybit", false);
    let armed = crate::tradehub_cli::paper::paper_arm_accounts(
        &[perp],
        paper_row("bybit", Some(Cross)),
        None,
    );
    assert!(armed.not_running.is_empty() && armed.cash.is_empty(), "{armed:?}");
}

/// **A cash `paper` account beside a margin `paper` account of its venue starts, each on its own book** (decision
/// 0338's known gap, amended 2026-12-24): a short from flat on the cash account's book is refused `CashOversell`, the
/// same short on the margin account's book rests, as each does alone. Two cash accounts of one venue run too.
#[test]
fn a_paper_node_runs_a_cash_account_beside_a_margin_account_of_its_venue_each_on_its_own_book() {
    use vike_model::MarginMode::Cash;
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    let alt = AccountLabel::parse("ALT").expect("a label");
    let rows = |alt_mode| {
        let row = |id, label, margin_mode| vike_secrets::AccountRow {
            margin_mode,
            ..vike_secrets::account_row(id, "alpaca", vike_model::AccountTier::Paper, label, true)
        };
        vike_tradehub_core::AdapterPolicy::default()
            .with_account_row(row(1, None, Some(Cash)))
            .with_account_row(row(2, Some("ALT"), alt_mode))
            .accounts
    };
    let mounts = || {
        let mut on_alt = buy_hold_mount("alpaca", false);
        on_alt.spec.account = Some(alt);
        on_alt.spec.controller_id = Some("alt-buy-hold".to_string()); // one mount id each
        [buy_hold_mount("alpaca", false), on_alt]
    };
    let cash = AccountRef { venue: Venue::Alpaca, label: AccountLabel::Default };
    let margin = AccountRef { label: alt, ..cash };
    let armed = crate::tradehub_cli::paper::paper_arm_accounts(&mounts(), rows(Some(Cash)), None);
    assert_eq!(armed.cash, [cash, margin], "two cash accounts of one venue run, both cash");

    let armed = crate::tradehub_cli::paper::paper_arm_accounts(&mounts(), rows(None), None);
    assert_eq!(armed.cash, [cash], "only the default account is a cash account");
    assert!(armed.not_running.is_empty(), "{:?}", armed.not_running);
    let core = vike_tradehub_core::build_paper_multi_strategy_core_with(
        mounts().map(MountResolved::into_build).into(),
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(own_sentinel()),
            cash_accounts: armed.cash,
            ..Default::default()
        },
    );
    // a limit sell of 1 AAPL from flat, a short, on `key`'s own book
    let short = |key: AccountRef, id: &str| {
        let order = OrderRequest {
            order_client_id: vike_order_sessions::OrderSessions::of_face(
                core.handle.order_sessions(),
            )
            .parse(id),
            venue: Venue::Alpaca,
            symbol: "AAPL".into(),
            side: -1,
            qty: 1.0,
            order_type: OrderType::Limit,
            price: Some(200.0),
            ..Default::default()
        };
        let intent = OrderIntent::Submit(Box::new(order));
        let route_key = vike_execution::RoutedOrderRoute::Account(key);
        let routed = vike_execution::RoutedOrder { route_key, intent };
        core.handle.send_command(Command::OrderOn(Box::new(routed)));
    };
    short(margin, "short-margin");
    let rests = || core.handle.snapshot().open_order("short-margin").is_some();
    assert!(
        wait_until(Duration::from_secs(10), rests),
        "the margin account's short rests on its own book"
    );
    short(cash, "short-cash");
    // a denial's ring line names the order alone: its typed twin says which, by the cash rule's own id
    let oversell = Some(vike_risk::RefusalExecutionRiskId::CashOversell.number());
    let denied = || {
        core.handle.snapshot().recent_notes.as_ref().is_some_and(|twins| {
            twins.notes.iter().any(|n| {
                matches!(&n.line, vike_execution::RecentLine::Order {
                    kind: vike_model::events::EventKind::OrderDenied,
                    error,
                    ..
                } if error.as_deref().map(|kept| kept.id()) == oversell)
            })
        })
    };
    assert!(wait_until(Duration::from_secs(10), denied), "the cash account's book sells no short");
    assert!(core.handle.snapshot().open_order("short-cash").is_none());
    core.handle.shutdown_and_join();
}
