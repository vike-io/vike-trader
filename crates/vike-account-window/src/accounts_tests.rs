use super::*;
use crate::test_support::venue_block;
use vike_execution::{CoreSnapshot, PositionView, PriceSource, VenueBlock};
use vike_model::ArmingBlock;

/// The account key a test names by its word.
fn key(word: &str) -> AccountRef {
    AccountRef::from_word(word).expect("a key")
}

/// **A NOT RUNNING row of a venue this build's roster does not have is its own line, `unknown venue kalshi`**
/// (owner ruling 2026-11-12, variant 2B): kept as the node named it, never dropped and never a venue this desktop
/// trades. A known venue reads as itself, and its label as the node sent it.
#[test]
fn an_engineless_row_of_a_venue_this_build_does_not_know_says_so() {
    let row = |venue: &str, label: Option<&str>| vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::from_wire(venue, label),
        tier: None,
        reason: "no credentials".to_string(),
        block: None,
        refusal_id: None,
    };
    let kalshi = row("kalshi", Some("main"));
    assert_eq!(engineless_venue(&kalshi), "unknown venue kalshi");
    assert_eq!(kalshi.account.label_text(), Some("main"));
    assert_eq!(engineless_venue(&row("okx", None)), "okx");
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.not_running = vec![kalshi];
    assert_eq!(engineless(&snapshot).count(), 1, "no engine of it, so it is listed");
}

fn position(symbol: &str, mark_source: Option<PriceSource>) -> PositionView {
    PositionView {
        venue: "binance".into(),
        symbol: symbol.into(),
        position_side: vike_model::events::PositionSide::Both,
        size: 1.0,
        average_price: 100.0,
        unrealized: 0.0,
        mark_source,
        leverage: 0.0,
        liquidation_price: 0.0,
        margin_mode: vike_model::MarginMode::Cross,
        isolated_margin: None,
        shares: Vec::new(),
        lot: None,
    }
}

/// ⚠ **Over a DECODED frame the unpriced badge lists only the unpriced symbols** (the fix of top layers wave 3):
/// the node now says which source priced each position, so a priced one no longer reads as unpriced after
/// `map_position`; a frame from an older node, which says no source, lists every symbol, as before.
#[test]
fn the_unpriced_tooltip_over_a_decoded_frame_lists_only_the_unpriced_symbols() {
    let wire = |symbol: &str, mark_source: Option<&str>| {
        vike_tradehub_client::observe_decode::map_position(
            &vike_tradehub_client::wire::PositionViewWire {
                venue: "binance".into(),
                symbol: symbol.into(),
                position_side: "BOTH".into(),
                size: 1.0,
                average_price: 100.0,
                unrealized: 0.0,
                leverage: 0.0,
                liquidation_price: 0.0,
                mark_source: mark_source.map(Into::into),
                shares: Vec::new(),
                lot: None,
            },
        )
    };
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.portfolio.venues = vec![venue_block(
        "binance",
        vec![wire("BTCUSDT", Some("mark")), wire("ADAUSDT", None), wire("ETHUSDT", Some("bid"))],
    )];
    assert_eq!(unpriced_tooltip(&snapshot, key("binance")), "ADAUSDT");
    snapshot.portfolio.venues[0].positions = vec![wire("BTCUSDT", None), wire("ADAUSDT", None)];
    assert_eq!(
        unpriced_tooltip(&snapshot, key("binance")),
        "BTCUSDT, ADAUSDT",
        "an older node: as before"
    );
}

#[test]
fn unpriced_tooltip_lists_only_the_positions_with_no_mark_source() {
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.portfolio.venues = vec![venue_block(
        "binance",
        vec![
            position("BTCUSDT", Some(PriceSource::LastTrade)),
            position("PEPEUSDT", None),
            position("WIFUSDT", None),
        ],
    )];
    assert_eq!(unpriced_tooltip(&snapshot, key("binance")), "PEPEUSDT, WIFUSDT");
}

/// ⚠ Two blocks named `bybit` (a demo and a LIVE account): each key answers with its own block's
/// positions, the second one included.
#[test]
fn unpriced_tooltip_follows_the_route_key_not_the_venue_name() {
    let mut snapshot =
        CoreSnapshot::empty("bybit", "BTCUSDT", vike_order_sessions::test_support::table());
    let live = VenueBlock {
        route_key: key("bybit#LIVE"),
        ..venue_block("bybit", vec![position("WIFUSDT", None)])
    };
    snapshot.portfolio.venues = vec![venue_block("bybit", vec![position("DOGEUSDT", None)]), live];
    assert_eq!(unpriced_tooltip(&snapshot, key("bybit")), "DOGEUSDT");
    assert_eq!(unpriced_tooltip(&snapshot, key("bybit#LIVE")), "WIFUSDT");
}

#[test]
fn unpriced_tooltip_falls_back_when_everything_is_priced_or_the_venue_is_absent() {
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.portfolio.venues =
        vec![venue_block("binance", vec![position("BTCUSDT", Some(PriceSource::LastTrade))])];
    assert_eq!(unpriced_tooltip(&snapshot, key("binance")), "unpriced positions");
    assert_eq!(unpriced_tooltip(&snapshot, key("okx")), "unpriced positions");
}

/// Every text a frame of the Accounts section paints, with the height of its centre.
fn section_texts(snapshot: &CoreSnapshot, words: &BackendNodeWords) -> Vec<(String, f32)> {
    let context = egui::Context::default();
    vike_ui_theme::appearance::install(
        &context,
        &vike_ui_theme::appearance::ThemeAppearance::default(),
    );
    let model = equity::AccountWindowEquityModel::from_snapshot(snapshot);
    let out = context.run_ui(egui::RawInput::default(), |ui| {
        accounts_section(ui, snapshot, &model, words, ThemeDisplayTimeZone::Utc);
    });
    let texts = out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => {
                let at = t.galley.rect.translate(t.pos.to_vec2()).center().y;
                Some((t.galley.text().to_string(), at))
            }
            _ => None,
        })
        .collect();
    out.drop_without_applying_deltas();
    texts
}

/// The texts on the row whose venue cell says `venue`.
fn row_of<'a>(texts: &'a [(String, f32)], venue: &str) -> Vec<&'a str> {
    let y = texts.iter().find(|(s, _)| s == venue).expect(venue).1;
    texts.iter().filter(|(_, at)| (at - y).abs() < 4.0).map(|(s, _)| s.as_str()).collect()
}

/// 2026-11-25 10:03 UTC, in epoch milliseconds.
const AT_10_03: i64 = 1_795_600_980_000;

/// A status the node SAID, `cause` at its step on the route `binance`, since 10:03.
fn said(cause: TradingStatusCause) -> TradingStatus {
    TradingStatus::caused(
        vike_model::accounts::account_keys::AccountRef::from_word("binance").ok(),
        cause,
        AT_10_03,
    )
}

/// The not-running cause of an arming block under which the account does not run.
fn not_running(block: ArmingBlock) -> TradingStatusCause {
    TradingStatusCause::of_arming(block).expect("a block under which the account does not run")
}

/// ⚠ **A status reads from its TYPES** (decision 0305, step G): the chip is the state's word, and the
/// sentence names the cause, since when and what lifts it. A stopped account's chip says NOT RUNNING
/// (a cause of `Halted`), held orders say `Orders held` and never "not running", and a status with no
/// start time says none.
#[test]
fn a_trading_status_reads_as_its_state_its_cause_since_when_and_what_lifts_it() {
    use TradingStatusCause as C;
    let words = |status: TradingStatus| trading_status_words(&status, ThemeDisplayTimeZone::Utc);
    assert_eq!(
        words(said(C::VenueLinkDown)),
        (
            TRADING_HALTED,
            ThemeStatus::Error,
            "Halted: venue link down since 2026-11-25 10:03. It lifts by itself.".to_string()
        )
    );
    assert_eq!(
        words(TradingStatus::caused(
            vike_model::accounts::account_keys::AccountRef::from_word("binance").ok(),
            C::AwaitingReconcile,
            0
        )),
        (
            TRADING_REDUCING,
            ThemeStatus::Warning,
            "Reducing: awaiting reconcile. It lifts by itself.".to_string()
        )
    );
    let stopped = words(said(C::AccountStopped));
    assert_eq!((stopped.0, stopped.1), (TRADING_NOT_RUNNING, ThemeStatus::Error));
    assert!(stopped.2.starts_with("Not running on the server: "), "{stopped:?}");
    let held = words(said(C::OrdersHeld));
    assert_eq!((held.0, held.1), (TRADING_HALTED, ThemeStatus::Error));
    assert!(held.2.starts_with("Orders held: "), "{held:?}");
    assert!(!held.2.to_lowercase().contains("not running"), "{held:?}");
    assert_eq!(
        words(said(C::Fault)).2,
        "Halted: server fault, safe state since 2026-11-25 10:03. Only a restart lifts it."
    );
    assert_eq!(
        words(TradingStatus::active(
            vike_model::accounts::account_keys::AccountRef::from_word("binance").ok(),
            AT_10_03
        )),
        (TRADING_ACTIVE, ThemeStatus::Ok, TRADING_ACTIVE_WHY.to_string()),
    );
}

/// Every cause has words of its own, distinct from every other's (each reason an account does not run
/// included), and its sentence ends with what its type says lifts it. ⚠ A fact about the build (held
/// orders, a gatewayhub built without the venue's feature) is never promised to lift by restarting the
/// same binary.
#[test]
fn every_cause_has_its_own_words_and_says_what_lifts_it() {
    use TradingStatusCause as C;
    let all = [
        C::AccountNotRunning(NotRunningReason::RestartRequired),
        C::AccountNotRunning(NotRunningReason::Restarting),
        C::AccountNotRunning(NotRunningReason::LaneTwinGone),
        C::AccountNotRunning(NotRunningReason::RestoredWithoutAccount),
        C::AccountNotRunning(NotRunningReason::Unknown),
        C::Operator,
        C::OperatorAccount,
        C::AccountHold,
        C::Restored,
        C::SilenceDeadman,
        C::LinkDeadman,
        C::Fault,
        C::JournalFence,
        C::DrawdownLatch,
        C::HaltFile,
        C::GatewayLinkDown,
        C::VenueLinkDown,
        not_running(ArmingBlock::NoCredentials),
        C::OrdersHeld,
        C::AccountStopped,
        C::MountBudgetLatch,
        C::AwaitingFirstBalance,
        C::AwaitingReconcile,
        C::Unknown,
    ];
    let words: std::collections::HashSet<&str> = all.iter().map(|c| cause_words(*c)).collect();
    assert_eq!(words.len(), all.len(), "two causes share their words: {words:?}");
    for cause in all {
        let (_, _, why) = status_words(TradingState::Halted, Some(cause), None);
        assert!(why.ends_with(cause_lift_words(cause)), "{cause:?}: {why}");
        assert!(why.contains(cause_words(cause)), "{cause:?}: {why}");
        if cause != C::JournalFence {
            assert_eq!(cause_lift_words(cause), lift_words(cause.lifts()), "{cause:?}");
        }
    }
    // The journal fence's type reads the worst case, a restart; a STALL's halt lifts by itself, and the words say so.
    let (_, _, why) = status_words(TradingState::Halted, Some(C::JournalFence), None);
    assert_eq!(
        why,
        "Halted: command journal unwritable. It lifts by itself once the journal writer has caught up for 60 s (a \
         write failure, or a 4th stall in an hour, needs a restart).",
    );
    for build_fact in [C::OrdersHeld, not_running(ArmingBlock::FeatureAbsent)] {
        assert_eq!(build_fact.lifts(), TradingStatusLift::ByOperator, "{build_fact:?}");
        let (_, _, why) = status_words(TradingState::Halted, Some(build_fact), None);
        assert!(why.ends_with(lift_words(TradingStatusLift::ByOperator)), "{build_fact:?}: {why}");
        assert!(why.contains("a different build"), "{build_fact:?}: {why}");
    }
}

/// ⚠ **A not-running account says the node's DETAILED reason** (owner ruling 2026-11-16: the start
/// refusal's detail is the one actionable clue) and what lifts its TYPED block, never a reason cut down
/// to the block's badge: a newer node's block this build reads as `AdapterFailed` keeps its own words.
/// With no block, or one under which an account runs, it says no lift.
#[test]
fn a_not_running_account_says_the_nodes_reason_and_what_lifts_its_typed_block() {
    let listed = |block: Option<ArmingBlock>, reason: &str| vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::from_wire("ibkr", None),
        tier: None,
        reason: reason.to_string(),
        block,
        refusal_id: None,
    };
    let detail = "venue unreachable: IBKR gateway not logged in yet";
    assert_eq!(
        not_running_words(&listed(Some(ArmingBlock::VenueUnreachable), detail)),
        (
            TRADING_NOT_RUNNING,
            ThemeStatus::Error,
            format!("Not running on the server: {detail}. It lifts by itself.")
        )
    );
    assert_eq!(
        not_running_words(&listed(Some(ArmingBlock::AdapterFailed), "kalshi session lost")).2,
        "Not running on the server: kalshi session lost. Only the operator lifts it: a command, a \
         setting, or a different build or configuration."
    );
    assert_eq!(
        not_running_words(&listed(None, "restarted at another tier")).2,
        "Not running on the server: restarted at another tier."
    );
    assert_eq!(
        not_running_words(&listed(Some(ArmingBlock::OrdersHeld), "orders held")).2,
        "Not running on the server: orders held.",
        "a block under which the account runs is no typed cause"
    );
}

/// ⚠ **The Trading column says the node's FOLDED status**, typed: the HALT file halts an account
/// whose engine's own state is `Active`, a held order halts it as `Orders held`, a first balance owed
/// reduces it. From a node that publishes no status it says the engine's state alone: `ACTIVE` that
/// does not claim the server takes the orders, or the state and "this server does not say why".
#[test]
fn the_trading_column_says_the_folded_status_and_an_older_node_the_state_alone() {
    use TradingStatusCause as C;
    let with = |venue: &str, cause: Option<TradingStatusCause>| VenueBlock {
        trading_status: Some(cause.map_or_else(
            || {
                TradingStatus::active(
                    vike_model::accounts::account_keys::AccountRef::from_word(venue).ok(),
                    AT_10_03,
                )
            },
            |cause| {
                TradingStatus::caused(
                    vike_model::accounts::account_keys::AccountRef::from_word(venue).ok(),
                    cause,
                    AT_10_03,
                )
            },
        )),
        ..venue_block(venue, Vec::new())
    };
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.portfolio.venues = vec![
        with("binance", Some(C::HaltFile)),
        with("bybit", Some(C::AwaitingFirstBalance)),
        with("okx", Some(C::OrdersHeld)),
        with("deribit", None),
        VenueBlock { trading_state: TradingState::Halted, ..venue_block("ig", Vec::new()) },
        venue_block("fxcm", Vec::new()),
    ];
    let texts = section_texts(&snapshot, &BackendNodeWords::default());
    assert!(texts.iter().any(|(s, _)| s == "Trading"), "the column's header: {texts:?}");
    for (venue, chip) in [
        ("binance", TRADING_HALTED),
        ("bybit", TRADING_REDUCING),
        ("okx", TRADING_HALTED),
        ("deribit", TRADING_ACTIVE),
        ("ig", TRADING_HALTED),
        ("fxcm", TRADING_ACTIVE),
    ] {
        assert!(row_of(&texts, venue).contains(&chip), "{venue}: {texts:?}");
    }
    let hover = |word: &str| {
        account_trading(&snapshot, key(word), ThemeDisplayTimeZone::Utc)
            .map(|(state, cell)| (state, cell.2))
    };
    assert_eq!(
        hover("binance"),
        Some((
            TradingState::Halted,
            "Halted: HALT file present since 2026-11-25 10:03. Only the operator lifts it: a \
             command, a setting, or a different build or configuration."
                .to_string()
        )),
        "the engine's own state is Active, the folded one is not"
    );
    assert_eq!(hover("deribit").map(|h| h.1), Some(TRADING_ACTIVE_WHY.to_string()));
    assert_eq!(
        hover("ig"),
        Some((TradingState::Halted, "Halted: this server does not say why.".to_string()))
    );
    assert_eq!(hover("fxcm").map(|h| h.1), Some(TRADING_ACTIVE_ALONE_WHY.to_string()));
    assert_eq!(hover("oanda"), None);
}

/// ⚠ Each account's way to its venue reads in its own row: lost and adapter-less accounts by name,
/// one the bridge says is up as up, one nothing speaks for as unknown and never as up; a stopped
/// engine's Trading chip says NOT RUNNING whatever the frame's links say, and an account the node
/// lists with no engine at all gets a row of its own.
#[test]
fn the_accounts_table_says_how_each_accounts_link_stands() {
    use vike_tradehub_client::node_words::BackendNodeWordsLostAccount;
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.portfolio.venues = Vec::from(
        ["binance", "bybit", "okx", "polymarket"]
            .map(|v| VenueBlock { tier: Some(AccountTier::Demo), ..venue_block(v, Vec::new()) }),
    );
    snapshot.not_running =
        Vec::from(["okx", "deribit"].map(|v| vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                v,
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: None,
            reason: "no credentials".to_string(),
            block: Some(vike_model::ArmingBlock::NoCredentials),
            refusal_id: None,
        }));
    // A tier change: okx is listed under its NEW tier beside its block's OLD one, still NOT RUNNING.
    snapshot.not_running[0].tier = Some(AccountTier::Live);
    let words = BackendNodeWords {
        lost: vec![BackendNodeWordsLostAccount {
            route_key: "bybit".into(),
            word: "NO ADAPTER",
            why: "It has none.".to_string(),
        }],
        path_up: vec!["binance".into()],
        ..BackendNodeWords::default()
    };
    let texts = section_texts(&snapshot, &words);
    let row_of = |venue: &str| row_of(&texts, venue);
    assert!(row_of("binance").contains(&LINK_UP), "{texts:?}");
    assert!(row_of("binance").contains(&TRADING_ACTIVE), "{texts:?}");
    assert!(row_of("bybit").contains(&"NO ADAPTER"), "{texts:?}");
    assert!(row_of("okx").contains(&TRADING_NOT_RUNNING), "a stopped engine keeps its block");
    assert!(!row_of("okx").contains(&TRADING_ACTIVE), "its block does not say it runs");
    assert!(row_of("deribit").contains(&TRADING_NOT_RUNNING), "no engine, and still a row");
    assert!(row_of("deribit").contains(&LINK_UNKNOWN), "the Link column says the transport only");
    assert!(row_of("polymarket").contains(&LINK_UNKNOWN), "never UP without the node's word");
    assert!(!row_of("polymarket").contains(&LINK_UP));
}

/// K-1, a row's key against the frame's link rows (`AccountNamed` on both sides, `BackendNodeWords::link_of`): a NOT
/// RUNNING row of an account this build cannot name reads its own lost row by the same key, and an account of a known
/// venue with the same label never reads it.
#[test]
fn k1_a_rows_link_is_read_by_its_typed_key() {
    use vike_model::accounts::account_keys::AccountNamed;
    use vike_tradehub_client::node_words::BackendNodeWordsLostAccount;
    let words = BackendNodeWords {
        lost: vec![BackendNodeWordsLostAccount {
            route_key: "kalshi#X".into(),
            word: "NO ADAPTER",
            why: "It has none.".to_string(),
        }],
        path_up: vec!["bybit".into()],
        ..BackendNodeWords::default()
    };
    let kalshi = AccountNamed::from_wire("kalshi", Some("X"));
    assert_eq!(link_cell(&words, &kalshi, None).0, "NO ADAPTER");
    assert_eq!(link_cell(&words, &key("bybit#X").into(), None).0, LINK_UNKNOWN);
    assert_eq!(link_cell(&words, &key("bybit").into(), None).0, LINK_UP);
}

/// A PAPER account is asked too: one whose prices are lost (`price_link_down`, the status bar's "1 account
/// lost") is named in its own row, and a healthy one keeps `-`, never `UP` or `?` (seen 2026-12-23:
/// `dukascopy#PAPER` lost and drawn `-`, so the window named no lost account).
#[test]
fn a_lost_paper_account_is_named_in_its_row_and_a_healthy_one_keeps_its_dash() {
    use vike_tradehub_client::node_words::BackendNodeWordsLostAccount;
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.portfolio.venues = Vec::from(
        ["binance", "dukascopy"]
            .map(|v| VenueBlock { tier: Some(AccountTier::Paper), ..venue_block(v, Vec::new()) }),
    );
    let words = BackendNodeWords {
        lost: vec![BackendNodeWordsLostAccount {
            route_key: "dukascopy".into(),
            word: "NO PRICES",
            why: "No price.".to_string(),
        }],
        path_up: vec!["binance".into()],
        ..BackendNodeWords::default()
    };
    let texts = section_texts(&snapshot, &words);
    assert!(row_of(&texts, "dukascopy").contains(&"NO PRICES"), "{texts:?}");
    assert!(!row_of(&texts, "binance").contains(&LINK_UP), "{texts:?}");
    let paper = Some(AccountTier::Paper);
    assert_eq!(
        link_cell(&words, &key("dukascopy").into(), paper),
        ("NO PRICES", ThemeStatus::Error, "No price.".to_string())
    );
    assert_eq!(link_cell(&words, &key("binance").into(), paper).0, LINK_NONE);
    assert_eq!(link_cell(&BackendNodeWords::default(), &key("okx").into(), paper).0, LINK_NONE);
}
