use super::*;
use std::assert_matches;
use vike_marketdata::test_support::flat_bar_unit_volume;
use vike_model::{TradingState, Venue};
use vike_order_sessions::test_support::{key, table};
// `BodyCodec`/`project` come in via `super::*`; the frame reads and `Response` are extra here.
use vike_hub_protocol::frame::read_frame;
use vike_tradehub_client::proto::Response;

#[path = "publish_tests/accounts.rs"]
#[cfg(test)]
mod accounts;
#[path = "publish_tests/bar_lane.rs"]
#[cfg(test)]
mod bar_lane;
#[path = "publish_tests/door_reads.rs"]
#[cfg(test)]
mod door_reads;
#[path = "publish_tests/frame_stamps.rs"]
#[cfg(test)]
mod frame_stamps;
#[path = "publish_tests/mount_rows.rs"]
#[cfg(test)]
mod mount_rows;
#[path = "publish_tests/node_readings.rs"]
#[cfg(test)]
mod node_readings;
#[path = "publish_tests/order_rows.rs"]
#[cfg(test)]
mod order_rows;
#[path = "publish_tests/pinned_bytes.rs"]
#[cfg(test)]
mod pinned_bytes;
#[path = "publish_tests/publisher_thread.rs"]
#[cfg(test)]
mod publisher_thread;
#[path = "publish_tests/recent_twins.rs"]
#[cfg(test)]
mod recent_twins;

/// A lease registry whose hub links a test sets by hand.
#[derive(Default)]
struct Links {
    trade: Mutex<Vec<vike_tradehub_client::wire::TradeLinkDownWire>>,
    price: Mutex<Vec<vike_tradehub_client::wire::PriceLinkDownWire>>,
    path: Mutex<Vec<vike_tradehub_client::wire::VenueLinkDownWire>>,
    path_up: Mutex<Vec<vike_model::accounts::account_keys::AccountNamed>>,
    dials_up: Mutex<Option<u32>>,
    refusal: Mutex<Option<crate::server::symbol_admission::StartRefusal>>,
}

impl crate::server::symbol_admission::AccountReadiness for Links {
    fn generation(&self, _: AccountRef) -> u64 {
        0
    }
    fn start_refusal(
        &self,
        _: AccountRef,
    ) -> Option<crate::server::symbol_admission::StartRefusal> {
        self.refusal.lock().unwrap().clone()
    }
}

impl crate::server::symbol_admission::LinkHealth for Links {
    fn trade_link_down(&self) -> Vec<vike_tradehub_client::wire::TradeLinkDownWire> {
        self.trade.lock().unwrap().clone()
    }
    fn price_link_down(&self) -> Vec<vike_tradehub_client::wire::PriceLinkDownWire> {
        self.price.lock().unwrap().clone()
    }
    fn venue_link_down(&self) -> Vec<vike_tradehub_client::wire::VenueLinkDownWire> {
        self.path.lock().unwrap().clone()
    }
    fn venue_path_up(&self) -> Vec<vike_model::accounts::account_keys::AccountNamed> {
        self.path_up.lock().unwrap().clone()
    }
    fn price_dials_up(&self) -> Option<u32> {
        *self.dials_up.lock().unwrap()
    }
}

fn lost_link(route_key: &str) -> vike_tradehub_client::wire::TradeLinkDownWire {
    vike_tradehub_client::wire::TradeLinkDownWire {
        route_key: route_key.into(),
        down_ms: 40,
        closed: false,
        why_says: None,
    }
}

fn lost_feed(venue: &str) -> vike_tradehub_client::wire::PriceLinkDownWire {
    vike_tradehub_client::wire::PriceLinkDownWire {
        venue: venue.into(),
        down_ms: 40,
        of: 2,
        why_says: None,
    }
}

/// The DEFAULT account of `venue`, as a NOT RUNNING row names it.
fn default_account_of(venue: &str) -> vike_model::accounts::account_keys::AccountNamed {
    vike_model::accounts::account_keys::AccountNamed::of(
        venue,
        vike_model::accounts::account_keys::AccountLabel::Default,
    )
}

fn series(closed: Vec<Bar>, forming: Option<Bar>) -> vike_execution::BarSeries {
    vike_execution::BarSeries { closed: Arc::new(closed), forming }
}

/// The series `(venue, symbol, interval)` names, as the core keys it.
fn series_key(venue: &str, symbol: &str, interval: &str) -> vike_model::SeriesKey {
    vike_model::SeriesKey::from_words(venue, symbol, interval).expect("a series a test names")
}

fn mount_row(venue: &str, symbol: &str, interval: &str) -> vike_execution::MountView {
    vike_execution::MountView {
        kind: vike_execution::MountViewKind::Mount,
        mount_id: vike_model::MountId::new(&format!("{venue}__{symbol}__{interval}")),
        venue: Venue::from_word(venue),
        symbol: symbol.into(),
        interval: vike_marketdata::interval::BarInterval::from_word(interval),
        ready: true,
        position: 0.0,
        realized_pnl: 0.0,
        unrealized_pnl: 0.0,
        notional: 0.0,
        budget: None,
        latched: false,
        stopped: None,
        params: None,
        currency: Default::default(),
        legs: None,
    }
}

// -----------------------------------------------------------------------------------------
// The wire golden. ⚠ `wire_tests.rs` (vike-tradehub-client) only ROUND-TRIPS a hand-built
// `CoreSnapshotWire`, and the tests above assert one field at a time, so until this one NOTHING pinned
// the BYTES the projection emits for a fully populated `CoreSnapshot`. It stands in front of the
// read-model move (`CoreSnapshot` and its view types leaving vike-core): that move must not change
// one byte of what a node publishes, and a re-spelled field, a reordered struct or a leaked
// core-only field all show here as a diff of this literal.
// -----------------------------------------------------------------------------------------

/// A bar whose five numbers differ, so a swapped `o`/`h`/`l`/`c`/`v` mapping cannot hide.
fn ohlcv(ts: i64, o: f64, h: f64, l: f64, c: f64, v: f64) -> Bar {
    Bar { open: o, high: h, low: l, close: c, volume: v, ..flat_bar_unit_volume(ts, 0.0) }
}

/// A snapshot with EVERY projected field populated, each `Option` set where the wire carries it,
/// and the core-only fields (`marks`, `recon`, margin mode, mark source, ...) set to non-default
/// values so a projection that started leaking one would change the bytes.
fn fully_populated_snapshot() -> CoreSnapshot {
    use vike_execution::{MountView, MountViewKind};
    use vike_model::accounts::account_keys::AccountLabel;
    use vike_model::events::PositionSide;

    let position =
        |symbol: &str, side: PositionSide, size: f64, avg_px: f64| vike_execution::PositionView {
            venue: "binance".into(),
            symbol: symbol.into(),
            position_side: side,
            size,
            average_price: avg_px,
            unrealized: size * 1.5,
            mark_source: Some(vike_execution::PriceSource::Mark),
            leverage: 5.0,
            liquidation_price: avg_px - 20.0,
            margin_mode: vike_model::MarginMode::Isolated,
            isolated_margin: Some(55.5),
            shares: Vec::new(),
            lot: None,
        };
    let block = |account: Option<AccountLabel>, route_key: &str, balance: f64, positions| {
        vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            account,
            route_key: vike_execution::testing::account_key(route_key),
            symbol: "BTCUSDT".into(),
            extra_symbols: vec!["ETHUSDT".to_string()].into(),
            tier: Some(vike_model::AccountTier::Paper),
            balance,
            realized_pnl: 12.25,
            commissions_paid: 1.5,
            funding_paid: -0.75,
            equity: balance + 37.5,
            unrealized: 37.5,
            missing_prices: 2,
            margin_used: 300.0,
            free_buying_power: balance - 300.0,
            margin_ratio: 0.03,
            trading_state: TradingState::Active,
            contract_value_default: vike_model::ContractValue::linear(2.0),
            positions,
            ..Default::default()
        }
    };
    let order = |order_client_id: &str, account, status, price, trigger, venue_order_id| {
        vike_execution::OrderView {
            data_delay: None,
            order_client_id: key(order_client_id),
            venue: Venue::Binance.into(),
            account,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 2.0,
            order_type: vike_model::OrderType::StopLimit,
            price,
            trigger_price: trigger,
            status,
            venue_order_id,
            filled_qty: 0.5,
            average_fill_price: 101.25,
            pending_price: None,
            trail: None,
            limit_offset: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
            release: None,
            display_quantity: None,
            error: None,
            reduce_only: false,
            mount: None,
        }
    };
    let held = |order_client_id: &str, price, trigger, parent: Option<&str>| OrderHeldView {
        order_client_id: key(order_client_id),
        venue: Venue::Binance.into(),
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 2.0,
        order_type: vike_model::OrderType::StopLimit,
        price,
        trigger_price: trigger,
        parent_order_id: parent.map(key),
        account: None,
        release: None,
        waiting_says: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    };

    let mut snap = CoreSnapshot::empty("binance", "BTCUSDT", table());
    snap.sequence = 4242;
    snap.trading_state = TradingState::Reducing;
    snap.balance = 9876.5;
    snap.portfolio.equity_total = 20123.25;
    let mut alt = block(
        AccountLabel::parse("ALT").ok(),
        "binance#ALT",
        5000.25,
        vec![position("BTCUSDT", PositionSide::Short, -1.25, 101.0)],
    );
    alt.tier = Some(vike_model::AccountTier::Live);
    alt.trading_state = TradingState::Halted;
    // The folded status (decision 0305) on one block, so the golden pins its bytes; the primary's says none.
    alt.trading_status = vike_model::TradingStatus::new(
        vike_model::accounts::account_keys::AccountRef::from_word("binance#ALT").ok(),
        TradingState::Halted,
        vike_model::TradingStatusCause::OperatorAccount,
        1_700_000_000_000,
    );
    assert!(alt.trading_status.is_some(), "an operator's word stands at the step it said");
    snap.portfolio.venues = vec![
        block(
            None,
            "binance",
            10000.5,
            vec![
                position("BTCUSDT", PositionSide::Both, 0.75, 100.5),
                position("ETHUSDT", PositionSide::Long, 3.0, 2500.0),
            ],
        ),
        alt,
    ];
    snap.positions = vec![
        position("BTCUSDT", PositionSide::Both, 0.75, 100.5),
        position("ETHUSDT", PositionSide::Long, 3.0, 2500.0),
    ];
    snap.marks = vec![("binance".into(), "BTCUSDT".into(), 101.5)];
    snap.orders = vec![
        std::sync::Arc::new(order(
            "c-1",
            AccountLabel::parse("SUB").ok(),
            vike_model::OrderStatus::PartiallyFilled,
            Some(99.5),
            Some(100.0),
            Some("v-77".into()),
        )),
        std::sync::Arc::new(order(
            "c-2",
            None,
            vike_model::OrderStatus::Canceled,
            None,
            None,
            None,
        )),
    ];
    snap.held_exits = vec![
        held("c-1-sl", Some(98.5), Some(99.0), Some("c-1")),
        held("c-1-tp", Some(110.0), None, None),
    ];
    // Two mounted series and one unmounted one, the unmounted one FIRST in the cache: the frame
    // must lead with the mounted pair, and the residual row (no venue, no symbol) mounts nothing.
    snap.bars.insert(
        series_key("okx", "BTC-USDT", "5m"),
        series(vec![ohlcv(60, 1.0, 2.0, 0.5, 1.5, 7.0)], None),
    );
    snap.bars.insert(
        series_key("bybit", "BTCUSDT", "1m"),
        series(
            vec![
                ohlcv(1, 100.0, 103.5, 99.25, 102.0, 12.5),
                ohlcv(2, 102.0, 104.0, 101.5, 103.25, 8.75),
            ],
            Some(ohlcv(3, 103.25, 105.0, 103.0, 104.5, 3.5)),
        ),
    );
    snap.bars.insert(
        series_key("binance", "ETHUSDT", "1h"),
        series(vec![ohlcv(3600, 2500.0, 2510.0, 2490.0, 2505.0, 410.0)], None),
    );
    let mount = |venue: &str, symbol: &str, interval: &str| MountView {
        budget: Some(vike_model::MountBudget {
            max_loss: Some(50.0),
            max_notional: Some(1000.0),
            loss_action: vike_model::MountLossAction::Flatten,
            max_leverage: None,
        }),
        position: 0.75,
        realized_pnl: 4.5,
        unrealized_pnl: 1.25,
        notional: 75.0,
        latched: true,
        stopped: Some(vike_execution::MountStopCause::Policy),
        ..mount_row(venue, symbol, interval)
    };
    snap.mounts = vec![
        mount("bybit", "BTCUSDT", "1m"),
        mount("binance", "ETHUSDT", "1h"),
        MountView {
            kind: MountViewKind::Residual,
            mount_id: vike_model::MountId::default(),
            ..mount_row("", "", "")
        },
    ]
    .into();
    snap.recent_events = ["fill c-1 0.5@101.25".into(), "cancel c-2".into()].into();
    snap.group_notes = Some(
        [vike_model::OrderGroupNote {
            sequence: 1,
            group: vike_model::OrderGroupKind::Bracket,
            verdict: vike_model::OrderGroupVerdict::LegHeld,
            venue: vike_model::Venue::Binance,
            legs: vec!["c-1-sl".into()],
        }]
        .into(),
    );
    // The typed twin of a refusal line: its key is rendered by the session table the snapshot carries.
    snap.recent_notes = Some(vike_execution::RecentNotes {
        sessions: vike_order_sessions::test_support::table(),
        notes: [
            vike_execution::RecentNoteView {
                sequence: 2,
                line: vike_execution::RecentLine::Order {
                    kind: vike_model::events::EventKind::OrderCancelRejected,
                    order_client_id: vike_order_sessions::test_support::key("c-2"),
                    error: Some(std::sync::Arc::new(
                        vike_errors::ErrorCode::of(
                            vike_errors::ErrorId(7),
                            [vike_errors::ParamValue::Uint(3)],
                        )
                        .into(),
                    )),
                },
            },
            // a line the core said itself: its twin is what it says, no event, no order
            vike_execution::RecentNoteView {
                sequence: 3,
                line: vike_execution::RecentLine::Runtime {
                    says: std::sync::Arc::new(
                        vike_errors::ErrorCode::of(
                            vike_errors::ErrorId(9),
                            [vike_errors::ParamValue::float(12000.0)],
                        )
                        .into(),
                    ),
                },
            },
            // one twin of each event shape, its figures on their own keys
            vike_execution::RecentNoteView {
                sequence: 4,
                line: vike_execution::RecentLine::Fill {
                    order_client_id: vike_order_sessions::test_support::key("c-1"),
                    qty: 0.5,
                    price: 101.25,
                },
            },
            vike_execution::RecentNoteView {
                sequence: 5,
                line: vike_execution::RecentLine::Modified {
                    order_client_id: vike_order_sessions::test_support::key("c-1"),
                    new_qty: Some(2.0),
                    new_price: None,
                },
            },
            vike_execution::RecentNoteView {
                sequence: 6,
                line: vike_execution::RecentLine::Position {
                    kind: vike_model::events::EventKind::PositionChanged,
                    symbol: "BTCUSDT".into(),
                },
            },
            vike_execution::RecentNoteView {
                sequence: 7,
                line: vike_execution::RecentLine::Account { venue: vike_model::Venue::Binance },
            },
            vike_execution::RecentNoteView {
                sequence: 8,
                line: vike_execution::RecentLine::Amount {
                    kind: vike_model::events::EventKind::Funding,
                    symbol: "BTCUSDT".into(),
                    number: -1.25,
                },
            },
            // a salvaged fill: its kind on `lost`, never on `kind`
            vike_execution::RecentNoteView {
                sequence: 9,
                line: vike_execution::RecentLine::Lost(Box::new(
                    vike_execution::RecentLine::Fill {
                        order_client_id: vike_order_sessions::test_support::key("c-1"),
                        qty: 0.5,
                        price: 101.25,
                    },
                )),
            },
        ]
        .into(),
    });
    snap.fault = Some("handler panicked: boom".into());
    snap.counters.market_updates_dropped_conflated = 9;
    snap.counters.commands_rejected_queue_full = 3;
    snap.reconcile.last_pass_timestamp = 1_700_000_000_000;
    snap.accounts_epoch = 0x0123_4567_89AB_CDEF;
    // Each holds the venue's figure, as a live account does, so it writes no `balance_is_own_book`.
    for block in &mut snap.portfolio.venues {
        block.balance_mode = vike_execution::BalanceMode::Authoritative;
    }
    snap
}

/// **The JSON of a fully populated snapshot outside every numbered scope (what an edge starts from), byte for
/// byte.** Two venue blocks (one labelled `ALT`), positions, two orders (one with every `Option` set, one with none),
/// two held exits, a closed-plus-forming bar series with mounted-first series order, a group note and the recent-events
/// twins (a fault's words and the ring's lines stay home since protocol 6), an accounts epoch and an identity. A change to the
/// wire schema, to a field's spelling or order, or to what the projection copies changes this literal
/// and must be reviewed as a wire-contract change; a refactor that does not mean to change the wire
/// leaves it untouched.
#[test]
fn a_fully_populated_snapshot_projects_to_this_exact_json() {
    let id = HubIdentityWire {
        name: "the build runner".into(),
        strategy: "spread_maker".into(),
        params: "qty=0.5".into(),
        live: true,
        build: "v0.1.51 abc1234".into(),
        advertise_addr: "<host>:7879".into(),
        priced_venues: None,
    };
    let json = serde_json::to_string(&project(&fully_populated_snapshot(), Some(&id), &[]))
        .expect("the wire serializes");
    assert_eq!(json, WIRE_SNAPSHOT_GOLDEN);
}

/// The literal `a_fully_populated_snapshot_projects_to_this_exact_json` compares against: what
/// `serde_json::to_string` printed for `fully_populated_snapshot` on the first run, read by eye
/// afterwards. The mount rows do not appear in it by design (`project` reads them only to put the
/// MOUNTED bar series first, which is why `bybit` and `binance` lead and `okx` trails), nor do
/// `marks`, `recon`, `margin_ratio` or `margin_mode`, which stay core-side; every position carries the
/// `mark_source` that priced it (the fixture's are all the mark).
const WIRE_SNAPSHOT_GOLDEN: &str = r##"{"sequence":4242,"venue":"binance","symbol":"BTCUSDT","trading_state":"Reducing","balance":9876.5,"equity_total":20123.25,"venues":[{"venue":"binance","balance":10000.5,"realized_pnl":12.25,"commissions_paid":1.5,"funding_paid":-0.75,"equity":10038.0,"unrealized":37.5,"missing_prices":2,"margin_used":300.0,"free_buying_power":9700.5,"trading_state":"Active","positions":[{"venue":"binance","symbol":"BTCUSDT","position_side":"BOTH","size":0.75,"average_price":100.5,"unrealized":1.125,"leverage":5.0,"liquidation_price":80.5,"mark_source":"mark"},{"venue":"binance","symbol":"ETHUSDT","position_side":"LONG","size":3.0,"average_price":2500.0,"unrealized":4.5,"leverage":5.0,"liquidation_price":2480.0,"mark_source":"mark"}],"route_key":"binance","symbols":["BTCUSDT","ETHUSDT"],"tier":"paper"},{"venue":"binance","balance":5000.25,"realized_pnl":12.25,"commissions_paid":1.5,"funding_paid":-0.75,"equity":5037.75,"unrealized":37.5,"missing_prices":2,"margin_used":300.0,"free_buying_power":4700.25,"trading_state":"Halted","positions":[{"venue":"binance","symbol":"BTCUSDT","position_side":"SHORT","size":-1.25,"average_price":101.0,"unrealized":-1.875,"leverage":5.0,"liquidation_price":81.0,"mark_source":"mark"}],"account":"ALT","route_key":"binance#ALT","symbols":["BTCUSDT","ETHUSDT"],"tier":"live","trading_status":{"route":"binance#ALT","state":"Halted","cause":"OperatorAccount","since_ms":1700000000000}}],"orders":[{"order_client_id":"c-1","venue":"binance","account":"SUB","symbol":"BTCUSDT","side":-1,"qty":2.0,"order_type":"stop_limit","price":99.5,"trigger_price":100.0,"status":"PARTIALLY_FILLED","venue_order_id":"v-77","filled_qty":0.5,"average_fill_price":101.25},{"order_client_id":"c-2","venue":"binance","symbol":"BTCUSDT","side":-1,"qty":2.0,"order_type":"stop_limit","price":null,"trigger_price":null,"status":"CANCELED","venue_order_id":null,"filled_qty":0.5,"average_fill_price":101.25}],"positions":[{"venue":"binance","symbol":"BTCUSDT","position_side":"BOTH","size":0.75,"average_price":100.5,"unrealized":1.125,"leverage":5.0,"liquidation_price":80.5,"mark_source":"mark"},{"venue":"binance","symbol":"ETHUSDT","position_side":"LONG","size":3.0,"average_price":2500.0,"unrealized":4.5,"leverage":5.0,"liquidation_price":2480.0,"mark_source":"mark"}],"held_exits":[{"order_client_id":"c-1-sl","venue":"binance","symbol":"BTCUSDT","side":-1,"qty":2.0,"order_type":"stop_limit","price":98.5,"trigger_price":99.0,"parent_order_id":"c-1"},{"order_client_id":"c-1-tp","venue":"binance","symbol":"BTCUSDT","side":-1,"qty":2.0,"order_type":"stop_limit","price":110.0,"trigger_price":null,"parent_order_id":null}],"bars":[{"venue":"bybit","symbol":"BTCUSDT","interval":"1m","closed":[{"timestamp":1,"o":100.0,"h":103.5,"l":99.25,"c":102.0,"v":12.5},{"timestamp":2,"o":102.0,"h":104.0,"l":101.5,"c":103.25,"v":8.75}],"forming":{"timestamp":3,"o":103.25,"h":105.0,"l":103.0,"c":104.5,"v":3.5}},{"venue":"binance","symbol":"ETHUSDT","interval":"1h","closed":[{"timestamp":3600,"o":2500.0,"h":2510.0,"l":2490.0,"c":2505.0,"v":410.0}],"forming":null},{"venue":"okx","symbol":"BTC-USDT","interval":"5m","closed":[{"timestamp":60,"o":1.0,"h":2.0,"l":0.5,"c":1.5,"v":7.0}],"forming":null}],"identity":{"name":"the build runner","strategy":"spread_maker","params":"qty=0.5","live":true,"build":"v0.1.51 abc1234","advertise_addr":"<host>:7879"},"accounts_epoch":81985529216486895,"counters":{"market_updates_dropped_conflated":9,"commands_rejected_queue_full":3,"events_dropped_order_already_closed":0,"closing_events_dropped_order_still_live":0,"events_dropped_order_unknown":0,"events_dropped_number_not_finite":0,"restored_orders_adopted":0,"restored_orders_gone":0,"restored_orders_filled_while_down":0},"group_notes":[{"sequence":1,"group":"Bracket","verdict":"LegHeld","venue":"binance","legs":["c-1-sl"]}],"recent_notes":[{"sequence":2,"kind":"OrderCancelRejected","order_client_id":"c-2","error":{"id":7,"params":[{"uint":3}]}},{"sequence":3,"says":{"id":9,"params":[{"float":12000.0}]}},{"sequence":4,"kind":"FillEvent","order_client_id":"c-1","qty":0.5,"price":101.25},{"sequence":5,"kind":"OrderModified","order_client_id":"c-1","qty":2.0},{"sequence":6,"kind":"PositionChanged","symbol":"BTCUSDT"},{"sequence":7,"kind":"AccountState","venue":"binance"},{"sequence":8,"kind":"FundingEvent","symbol":"BTCUSDT","number":-1.25},{"sequence":9,"order_client_id":"c-1","qty":0.5,"price":101.25,"lost":"FillEvent"}]}"##;

/// A boot row as `wire_mount_rows` builds it: an id and an account, no key, no typed params.
fn boot_mount_row(mount_id: &str, route_key: &str) -> vike_tradehub_client::wire::MountViewWire {
    vike_tradehub_client::wire::MountViewWire {
        order_client_id_code: None,
        strategy: "boot strategy".into(),
        params: "boot params".into(),
        live: true,
        venue: None,
        symbol: None,
        interval: None,
        // An empty id or key is none (the identity fallback row names neither).
        mount_id: (!mount_id.is_empty()).then(|| mount_id.into()),
        typed_params: None,
        asset_class: Some("CryptoPerp".into()),
        latched: false,
        stopped: false,
        stop_cause: None,
        route_key: (!route_key.is_empty()).then(|| route_key.into()),
        tier: None,
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    }
}

/// What the core writes when a runtime mount lands, under `dir`.
fn record_runtime_mount(dir: &std::path::Path, id: &str, account: &str, stamp: i64) {
    let spec = vike_execution::MountSpec {
        venue: vike_model::Venue::Bybit,
        symbol: "ETHUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        account: vike_model::accounts::account_keys::AccountLabel::parse(account).ok(),
        controller_id: Some(id.into()),
        file: Some("grid_dca/grid.rs".into()),
        name: None,
        rhai: None,
        params: vike_model::params::Params::new(),
        order_client_id_code: None,
    };
    vike_tradehub_core::mount_topology::upsert(
        dir,
        vike_tradehub_core::mount_topology::MountRecord::stamped(spec, stamp),
    )
    .expect("record the runtime mount");
}

/// A built frame whose core lists `mounts`.
fn publisher_of(
    mounts: Vec<vike_execution::MountView>,
    boot: Vec<vike_tradehub_client::wire::MountViewWire>,
    topology: Option<std::path::PathBuf>,
) -> PublisherHandle {
    let mut snap = CoreSnapshot::empty("bybit", "BTCUSDT", table());
    snap.sequence = 1;
    snap.mounts = mounts.into();
    spawn_with_mounts(Arc::new(ArcSwap::from_pointee(snap)), None, boot, Vec::new())
        .with_mount_topology_dir(topology)
}
