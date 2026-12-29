//! Decision 0305's ruling 3: a mount, a restored order and a leg on an account that did NOT start.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- decision 0305's ruling 3: a mount on an account that did NOT start -------------------------------------------

/// Bids once per feed-status call: what an account's own mount sends.
struct Bids;

impl Strategy<LiveBroker<'_>> for Bids {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        vike_model::OrderBroker::place(broker, SymbolId::OWN, "bid", 1, 1.0, limit, false);
    }

    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &vike_marketdata::Bar) {
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        vike_model::OrderBroker::place(broker, SymbolId::OWN, "bid", 1, 1.0, limit, false);
    }
}

/// One closed `(venue, BTCUSDT, 1m)` bar at `ts`, through the real `Ingest::BarClose` arm.
fn close_bar(c: &mut Core, venue: &str, ts: i64) {
    c.dispatch(Ingest::BarClose(vike_execution::BarUpdate {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        bar: vike_marketdata::Bar::ohlcv(ts, 100.0, 100.0, 100.0, 100.0, 1.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
}

fn bids_on(venue: Venue) -> Mount {
    crate::testkit::mount_of(venue, "BTCUSDT", "1m", Box::new(Bids))
}

/// The words of every refusal the operator's list holds, oldest first.
fn denied_words(c: &Core) -> Vec<String> {
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    listed
        .iter()
        .map(|d| {
            vike_execution::testing::said(
                d.event.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            )
        })
        .collect()
}

/// The root's NOT RUNNING row of `venue`'s default account, under `block`.
fn not_running_of(
    venue: &str,
    block: vike_model::ArmingBlock,
) -> vike_execution::ArmingNotRunningView {
    vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            venue,
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: block.as_str().to_string(),
        block: Some(block),
        refusal_id: None,
    }
}

/// The SIM account runs; the ALT account did not start (no credentials), so the root appended its placeholder and
/// bound the ALT mount (slot 0) to it. The SIM mount is slot 1. A door is opened so the ALT account can start.
fn one_account_did_not_start() -> Core {
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        "BTCUSDT",
    );
    let config = CoreConfig {
        not_running: vec![not_running_of(ALT.word(), vike_model::ArmingBlock::NoCredentials)],
        strategy: Some(bids_on(ALT)),
        extra_mounts: vec![bids_on(SIM)],
        ..CoreConfig::default()
    };
    let primary = engine_on(SIM, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let mut c = core_of(primary, vec![(0.0, placeholder)], config);
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    c
}

fn not_running(block: vike_model::ArmingBlock) -> (TradingState, Option<TradingStatusCause>) {
    (Halted, Some(Cause::of_arming(block).expect("a block under which an account does not run")))
}

/// **Row 17, ruling 3.** The mount on the account that did not start STARTS: bound to the placeholder, it reads
/// `Halted` with `AccountNotRunning` and the account's block at once, while the other account's mount reads `Active`.
/// Its order is `Denied` before its id is minted, and the other mount's order is minted as ever.
#[test]
fn a_mount_on_an_account_that_did_not_start_reads_not_running_and_its_order_is_denied_before_the_mint()
 {
    let mut c = one_account_did_not_start();
    assert_eq!(c.hot.mount_engine, [1, 0], "the ALT mount is bound to the placeholder");
    assert!(c.is_retired(1), "the placeholder is stopped from birth");
    assert_eq!(said(&c, 1), not_running(vike_model::ArmingBlock::NoCredentials));
    assert_eq!(mount_said(&c, 0), not_running(vike_model::ArmingBlock::NoCredentials));
    assert_eq!(mount_said(&c, 1), (Active, None), "the running account's mount is untouched");

    c.drive_strategy_feed_status(ALT, "BTCUSDT".into(), FeedStatus::Disconnected);
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no order client id minted");
    assert!(c.hot.extra_engines[0].1.client.submissions.is_empty(), "nothing reached a client");
    let listed: Vec<_> = c
        .cold
        .denied_orders
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|d| d.event.denial)
        .collect();
    assert_eq!(
        listed,
        [Some(vike_model::RefusalOrderDenial::AccountNotRunning)],
        "one typed denial, said"
    );
    // ...in the words of the ACCOUNT it stands for and why it does not run, never the placeholder's own key
    assert_eq!(denied_words(&c), [format!("account-not-running: account={ALT}: no credentials")]);

    c.drive_strategy_feed_status(SIM, "BTCUSDT".into(), FeedStatus::Disconnected);
    assert!(
        c.hot.order_client_id_gen.state().1 > 0,
        "the running account's order passed the status"
    );
}

/// **Ruling 3, the start.** The account starts (`AccountChange::AddEngine`): its engine is appended, the mount follows
/// it off the placeholder, waits `AwaitingFirstBalance` until the account's first pass lands, then reads `Active`. The
/// placeholder stays a tombstone and the account is no longer listed NOT RUNNING.
#[test]
fn a_mount_on_an_account_that_did_not_start_follows_its_start_through_the_first_balance_to_active()
{
    let mut c = one_account_did_not_start();
    c.apply_account_change(AccountChange::add_engine(500.0, alt_engine()), 0);
    assert_eq!(c.hot.mount_engine, [2, 0], "the mount follows the account's engine");
    assert!(c.hot.config.not_running.is_empty(), "the account runs");
    fact(
        &mut c,
        Fact::FirstBalancePending {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        },
    );
    assert_eq!(mount_said(&c, 0), (Reducing, Some(Cause::AwaitingFirstBalance)));
    assert_eq!(
        said(&c, 1),
        (Halted, Some(Cause::AccountStopped)),
        "the placeholder is a tombstone"
    );
    pass(&mut c, ALT.word(), 0);
    assert_eq!(mount_said(&c, 0), (Active, None));
    assert_eq!(mount_said(&c, 1), (Active, None));
}

/// **A REBOUND mount's bar step trades its started engine** (decision 0308's writer list: `add_engine_hot`'s rebind
/// moves the plan generation). The mount on the account that did not start steps a bar while it is bound to the
/// placeholder, so its step plan and its series' route are resolved there; the account starts, and the mount's next
/// bar steps on the started engine: its order reaches that engine's client, and nothing ever reached the placeholder's.
/// A debug build also resolves both plans afresh at each read and asserts the kept ones equal them.
#[test]
fn a_rebound_mounts_bar_step_trades_the_started_engine() {
    let mut c = one_account_did_not_start();
    close_bar(&mut c, ALT.word(), 60_000);
    assert_eq!(c.hot.mount_engine, [1, 0], "the ALT mount stepped bound to the placeholder");
    assert!(
        c.hot.extra_engines[0].1.client.submissions.is_empty(),
        "the placeholder took no order"
    );
    c.apply_account_change(AccountChange::add_engine(500.0, alt_engine()), 0);
    pass(&mut c, ALT.word(), 0);
    assert_eq!(mount_said(&c, 0), (Active, None), "the started account's mount trades");
    close_bar(&mut c, ALT.word(), 120_000);
    assert_eq!(c.hot.mount_engine, [2, 0], "the mount follows the account's engine");
    assert_eq!(
        c.hot.extra_engines[1].1.client.submissions.len(),
        1,
        "the rebound step's order reached the started engine"
    );
    assert!(
        c.hot.extra_engines[0].1.client.submissions.is_empty(),
        "nothing reached the placeholder"
    );
}

/// **The start's facts ride the engine's own message** (`AccountChange::AddEngine`'s `facts`): the mount that waited on
/// the placeholder goes from `AccountNotRunning` straight to the wait the facts say, with no `Active` between (its
/// not-active policy hears every transition the refresh noted, so a step through `Active` would be in the list), and
/// its opening order is refused there.
#[test]
fn a_started_accounts_mount_never_reads_active_before_the_facts_its_start_carries() {
    let mut c = one_account_did_not_start();
    c.cold.mount_policy_due.with(&mut c.rare, |v| v.clear());
    let facts = vec![Fact::FirstBalancePending {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
    }];
    let engine = Box::new(alt_engine());
    c.apply_account_change(AccountChange::AddEngine { seed: 500.0, engine, facts }, 0);
    assert_eq!(c.hot.mount_engine, [2, 0], "the mount follows the account's engine");
    assert_eq!(mount_said(&c, 0), (Reducing, Some(Cause::AwaitingFirstBalance)));
    let steps: Vec<_> = c
        .cold
        .mount_policy_due
        .iter()
        .filter(|(slot, ..)| *slot == 0)
        .map(|(_, before, after)| (before.cause(), after.state(), after.cause()))
        .collect();
    let not_running = Cause::of_arming(vike_model::ArmingBlock::NoCredentials);
    assert_eq!(
        steps,
        [(not_running, Reducing, Some(Cause::AwaitingFirstBalance))],
        "one step, never through `Active`"
    );
    c.drive_strategy_feed_status(ALT, "BTCUSDT".into(), FeedStatus::Disconnected);
    assert!(c.hot.extra_engines[1].1.client.submissions.is_empty(), "the opening bid waits");
    pass(&mut c, ALT.word(), 0);
    assert_eq!(mount_said(&c, 0), (Active, None));
}

/// The HEDGE account of [`ALT`]: a second account of a venue whose default account runs.
fn hedge() -> vike_model::accounts::account_keys::AccountLabel {
    vike_model::accounts::account_keys::AccountLabel::parse("HEDGE").expect("a label")
}

/// `other#HEDGE`'s engine, as its start appends it.
fn hedge_engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = alt_engine();
    e.route_key = vike_model::accounts::account_keys::AccountRef { venue: ALT, label: hedge() };
    e
}

/// SIM (0) and ALT's default account (1) run; `other#HEDGE` did not start, so its placeholder (2) holds the HEDGE
/// mount (slot 0). A door is opened so HEDGE can start, at index 3.
fn hedge_did_not_start() -> Core {
    hedge_did_not_start_with(CoreConfig::default())
}

/// [`hedge_did_not_start`] over `config`'s other fields (a restored arm, the profile's knob).
fn hedge_did_not_start_with(config: CoreConfig) -> Core {
    let key = vike_model::accounts::account_keys::AccountRef { venue: ALT, label: hedge() };
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        key,
        "BTCUSDT",
    );
    let mut mount = bids_on(ALT);
    mount.account = Some(hedge());
    let mut not_running = not_running_of(ALT.word(), vike_model::ArmingBlock::NoCredentials);
    not_running.account = vike_model::accounts::account_keys::AccountNamed::of(ALT.word(), hedge());
    let config = CoreConfig { not_running: vec![not_running], strategy: Some(mount), ..config };
    let primary = engine_on(SIM, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let mut c = core_of(primary, vec![(0.0, alt_engine()), (0.0, placeholder)], config);
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    assert_eq!(c.hot.mount_engine, [2], "the HEDGE mount waits on its placeholder");
    c
}

/// The HEDGE mount's restored order `order_client_id`, as the order-ownership file gives it back.
fn owned_on_hedge(order_client_id: &str) -> vike_execution::order_owners::OrderOwnerEntry {
    vike_execution::order_owners::OrderOwnerEntry {
        order_client_id: order_client_id.into(),
        mount_id: "hedge-mount".into(),
        venue: Some(ALT),
        symbol: Some("BTCUSDT".into()),
        account: Some(hedge()),
        tag: Some(order_client_id.into()),
        price: Some(100.0),
        order_type: Some(vike_model::OrderType::Limit),
        ..Default::default()
    }
}

/// A held bracket exit of the HEDGE mount as its release hands it to `submit_resolved`: no account named (a bracket's
/// legs never name one), a sell limit at 110.
fn held_exit(order_client_id: &str) -> vike_model::OrderRequest {
    vike_model::OrderRequest {
        order_client_id: key(order_client_id),
        venue: ALT,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(110.0),
        reduce_only: true,
        ..Default::default()
    }
}

/// A 1.0 buy fill of `order_client_id` on [`ALT`].
fn alt_fill(order_client_id: &str) -> Event {
    Event::Fill(vike_model::events::FillEvent {
        trade_id: vike_model::events::TradeId::new("t-hedge").expect("a trade id"),
        order_client_id: key(order_client_id),
        venue: ALT,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(100.0),
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// The summed position size engine `index` holds.
fn held_size(c: &Core, index: usize) -> f64 {
    c.engine(index).account.positions.values().map(|p| p.size).sum()
}

/// **A restored order of an account that did not start is OWED to that account, never routed to its placeholder**
/// (review B1): the placeholder carries the account's venue, so the mount's own routing answers it. Before the start
/// a release of one meets the placeholder and is refused there, never re-derived from its venue onto the venue's
/// DEFAULT account; once the account starts, the row its restored orders were owed names its engine, so a fill
/// between the start and the first pass folds into the account's book and a held exit released then reaches its
/// client.
#[test]
fn a_restored_order_of_an_account_that_did_not_start_reaches_its_engine_once_it_starts() {
    let mut c = hedge_did_not_start();
    for id in ["entry", "early-exit", "exit"] {
        let order = owned_on_hedge(id);
        let key = vike_order_sessions::test_support::key(order.order_client_id.as_str());
        c.restore_owned_order(0, key, order);
    }
    assert_eq!(c.engine_of_order_key(key("entry")), None, "no row names the placeholder");

    c.submit_resolved(&mut held_exit("early-exit"), 1);
    assert!(
        c.hot.extra_engines[0].1.client.submissions.is_empty(),
        "the default account got nothing"
    );
    assert!(c.hot.extra_engines[1].1.client.submissions.is_empty(), "nor the placeholder's client");
    let early = c.hot.extra_engines[1].1.registry.get(&key("early-exit")).map(|o| o.status);
    assert_eq!(early, Some(vike_model::OrderStatus::Rejected), "refused terminally, said");

    c.apply_account_change(AccountChange::add_engine(500.0, hedge_engine()), 2);
    assert_eq!(c.hot.mount_engine, [3], "the mount follows the account's engine");
    assert!(c.rare & RARE_MULTI_ACCOUNT != 0, "two accounts of one venue run");
    assert_eq!(c.engine_of_order_key(key("entry")), Some(3), "the owed row names the account");
    assert_eq!(c.engine_of_order_key(key("early-exit")), Some(2), "the refusal stays where it is");

    c.dispatch(Ingest::Event(alt_fill("entry")));
    assert_eq!(held_size(&c, 3), 1.0, "the fill folds into the account's book");
    assert_eq!((held_size(&c, 1), held_size(&c, 2)), (0.0, 0.0), "and into no other");

    c.submit_resolved(&mut held_exit("exit"), 3);
    let sent: Vec<String> = c.hot.extra_engines[2]
        .1
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id).to_string())
        .collect();
    assert_eq!(sent, ["exit"], "the released exit reaches the account's client");
    assert!(c.hot.extra_engines[0].1.client.submissions.is_empty(), "never the default account's");
}

/// **A record a placeholder produces names its ACCOUNT** (review B2): a halted mount's cancel (`StrategySubmit`) and the
/// latch's flatten (`MarginCallLiquidate`) carry `other#HEDGE`, which a refold reads as the HEDGE account and binds to
/// no other; the placeholder's own `other#HEDGE#stopped` reads as no label, so the refold bound the mount to the
/// venue's DEFAULT account.
#[test]
fn a_placeholders_journal_route_keys_name_its_account() {
    let c = hedge_did_not_start();
    let hedge_key =
        Some(vike_model::accounts::account_keys::AccountRef { venue: ALT, label: hedge() });
    assert_eq!(c.journal_replay_route_key(2), hedge_key);
    assert_eq!(c.journal_route_key(2, ALT), hedge_key);
}

/// **A placeholder claims no event by its symbol** (review S6): it carries its account's venue and symbol, so beside
/// the account's own engine rung 3 of event routing (`engine_index_for_venue_symbol`) would read two claimers and
/// answer nobody.
#[test]
fn a_placeholder_claims_no_event_by_its_symbol() {
    let mut c = hedge_did_not_start();
    assert_eq!(
        c.engine_index_for_venue_symbol(ALT, "BTCUSDT"),
        Some(1),
        "the default account alone"
    );
    c.apply_account_change(AccountChange::add_engine(500.0, hedge_engine()), 2);
    assert_eq!(c.engine_index_for_venue_symbol(ALT, "BTCUSDT"), None, "two accounts: ambiguous");
    let mut lone = one_account_did_not_start();
    assert_eq!(
        lone.engine_index_for_venue_symbol(ALT, "BTCUSDT"),
        None,
        "a placeholder alone: nobody"
    );
    lone.apply_account_change(AccountChange::add_engine(500.0, alt_engine()), 2);
    assert_eq!(lone.engine_index_for_venue_symbol(ALT, "BTCUSDT"), Some(2), "the account alone");
}

/// The leg the SIM mount names on an account of another venue (decision 0293).
const LEG: &str = "BTCUSDT@user/HEDGE";

/// Bids once per feed-status call on [`LEG`].
struct LegBids;

impl Strategy<LiveBroker<'_>> for LegBids {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        let leg = vike_model::OrderBroker::symbol(broker, LEG).expect("a declared leg");
        vike_model::OrderBroker::place(broker, leg, "hedge", 1, 1.0, limit, false);
    }
}

/// **A leg on an account that did not start waits on that account's placeholder** (ruling 3 for a leg): the mount
/// whose leg names `other#HEDGE`, which does not run, MOUNTS (it used to be refused at the start for a leg no engine
/// carries), and its order on the leg is `Denied` with `AccountNotRunning` before the mint.
#[test]
fn a_leg_on_an_account_that_did_not_start_mounts_and_its_order_is_denied_before_the_mint() {
    let hedge = vike_model::accounts::account_keys::AccountLabel::parse("HEDGE").expect("a label");
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        vike_model::accounts::account_keys::AccountRef { venue: ALT, label: hedge },
        "BTCUSDT",
    );
    let mut mount = crate::testkit::mount_of(SIM, "BTCUSDT", "1m", Box::new(LegBids));
    mount.symbols = vec![MountLeg::named(LEG, SIM).expect("a leg named by its account")];
    let mut not_running = not_running_of(ALT.word(), vike_model::ArmingBlock::NoCredentials);
    not_running.account = vike_model::accounts::account_keys::AccountNamed::of(ALT.word(), hedge);
    let config = CoreConfig {
        not_running: vec![not_running],
        strategy: Some(mount),
        ..CoreConfig::default()
    };
    let primary = engine_on(SIM, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let mut c = core_of(primary, vec![(0.0, placeholder)], config);
    assert!(c.hot.mounts[0].is_some(), "the mount runs: {:?}", c.hot.recent);
    c.drive_strategy_feed_status(SIM, "BTCUSDT".into(), FeedStatus::Disconnected);
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no order client id minted");
    let listed: Vec<_> = c
        .cold
        .denied_orders
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|d| d.event.denial)
        .collect();
    assert_eq!(
        listed,
        [Some(vike_model::RefusalOrderDenial::AccountNotRunning)],
        "the leg's account does not run, said"
    );
    let expected = format!("account-not-running: account={ALT}#HEDGE: no credentials");
    assert_eq!(denied_words(&c), [expected], "the leg's account and why");
}

/// A mount with a leg on a second account that does not run hears one status per ROUTE, its own first (decisions
/// 0293 and 0305, verdict 6), each once; a read of a SYMBOL answers that symbol's route, and `trading_status(None)` the
/// MOUNT-WIDE fold every order of the mount is judged against (verdict 4): so an opening order on its own,
/// `Active` route is `Denied` with the leg's cause, which `None` said before it was sent.
#[test]
fn a_mount_hears_each_route_reads_the_mount_wide_fold_for_no_symbol_and_is_judged_against_it() {
    type Told = std::sync::Arc<
        std::sync::Mutex<
            Vec<(Option<vike_model::accounts::account_keys::AccountRef>, TradingState)>,
        >,
    >;
    type Reads = std::sync::Arc<
        std::sync::Mutex<Vec<(TradingState, TradingState, vike_model::TradingStatus)>>,
    >;
    struct Routes(Told, Reads);
    impl Strategy<LiveBroker<'_>> for Routes {
        fn on_trading_status(&mut self, b: &mut LiveBroker, s: &vike_model::TradingStatus) {
            self.0.lock().unwrap().push((s.route(), s.state()));
            let id = |name| b.symbol(name).expect("a symbol of the mount");
            let (leg, own) =
                (b.trading_status(Some(id(LEG))), b.trading_status(Some(id("BTCUSDT"))));
            let mount = b.trading_status(None);
            self.1.lock().unwrap().push((leg.state(), own.state(), mount));
        }
        fn on_feed_status(&mut self, b: &mut LiveBroker, _status: FeedStatus) {
            // an OPENING order on the mount's own, `Active` route
            let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
            vike_model::OrderBroker::place(b, SymbolId::OWN, "bid", 1, 1.0, limit, false);
        }
    }
    let hedge = vike_model::accounts::account_keys::AccountLabel::parse("HEDGE").expect("a label");
    let hedge_route = vike_model::accounts::account_keys::AccountRef { venue: ALT, label: hedge };
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        hedge_route,
        "BTCUSDT",
    );
    let (told, reads) = (Told::default(), Reads::default());
    let strategy = Routes(Arc::clone(&told), Arc::clone(&reads));
    let mut mount = crate::testkit::mount_of(SIM, "BTCUSDT", "1m", Box::new(strategy));
    mount.symbols = vec![MountLeg::named(LEG, SIM).expect("a leg named by its account")];
    let mut not_running = not_running_of(ALT.word(), vike_model::ArmingBlock::NoCredentials);
    not_running.account = vike_model::accounts::account_keys::AccountNamed::of(ALT.word(), hedge);
    let config = CoreConfig {
        not_running: vec![not_running],
        strategy: Some(mount),
        ..CoreConfig::default()
    };
    let primary = engine_on(SIM, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let mut c = core_of(primary, vec![(0.0, placeholder)], config);
    c.ensure_mount_started(0, 0); // as its first hook starts it: then it is told
    c.drive_strategy_trading_status();
    let own_route = c.hot.engine.route_key;
    let heard = std::mem::take(&mut *told.lock().unwrap());
    assert_eq!(
        heard,
        [(Some(own_route), Active), (Some(hedge_route), Halted)],
        "one event per route: its own `Active` first, then the leg's account"
    );
    let not_running_cause =
        TradingStatusCause::of_arming(vike_model::ArmingBlock::NoCredentials).expect("not run");
    for (leg, own, mount) in std::mem::take(&mut *reads.lock().unwrap()) {
        assert_eq!((leg, own), (Halted, Active), "a symbol reads its own route");
        assert_eq!(
            (mount.state(), mount.cause()),
            (Halted, Some(not_running_cause)),
            "no symbol reads the mount-wide fold"
        );
    }
    c.drive_strategy_trading_status();
    assert!(told.lock().unwrap().is_empty(), "an unchanged route is told nothing");
    // the order on the `Active` own route is judged against the fold, and refused in its cause, before the mint
    c.drive_strategy_feed_status(SIM, "BTCUSDT".into(), FeedStatus::Disconnected);
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no order client id minted");
    let listed: Vec<_> = c
        .cold
        .denied_orders
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|d| d.event.denial)
        .collect();
    assert_eq!(
        listed,
        [Some(vike_model::RefusalOrderDenial::AccountNotRunning)],
        "{:?}",
        denied_words(&c)
    );
}

// ---- path B at a late join: the bar open at the join does not judge again what the ticks judged ----------------------

/// **An arm re-armed at a late join is not judged again by the bar open at the join** (path B of the double-judgement
/// audit, the boot's rule by the boot's own step, `restore_conditional_books_into`): under the profile's knob it met the
/// ticks before the restart, and since then the bar was a gap for it. The bar's low 94 is judged by no one; the next tick
/// judges it where the price is.
#[test]
fn an_arm_re_armed_at_a_late_join_is_not_judged_again_by_the_bar_open_at_the_join() {
    let key = vike_model::accounts::account_keys::AccountRef { venue: ALT, label: hedge() };
    let arm = vike_journal::JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key("cafef00da1"),
        terms: vike_journal::OrderEmulationRecord {
            venue: ALT,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            extreme: None,
            trigger_by: None,
            reduce_only: false,
            kind_terms: None,
            order_client_id: None,
        },
        route_key: Some(key),
        mount_id: None,
    };
    let mut c = hedge_did_not_start_with(CoreConfig {
        order_emulation_arms: vec![arm],
        conditionals_on_ticks: true,
        ..CoreConfig::default()
    });
    assert_eq!(c.cold.awaiting.arms.len(), 1, "premise: the arm waits for its account");
    c.apply_account_change(AccountChange::add_engine(500.0, hedge_engine()), 2);
    assert_eq!(c.cold.awaiting.arms.len(), 0, "premise: re-armed at the join");
    let sells = |c: &Core| {
        c.hot.extra_engines[2].1.client.submissions.iter().filter(|s| s.side == -1).count()
    };

    c.fire_conditionals_bar(
        ALT.word(),
        "BTCUSDT",
        &vike_marketdata::Bar::ohlcv(3, 100.0, 101.0, 94.0, 100.0, 1.0),
    );
    assert_eq!(sells(&c), 0, "the bar open at the join judged it again");

    c.fire_conditionals_at_price(ALT.word(), "BTCUSDT", 94.0, 4);
    assert_eq!(sells(&c), 1, "the next tick through the stop fires it");
}
