//! Piece 3 live tick / L2 dispatch, Piece 2 modify by id, Piece 5 batch submit and mass-cancel.

use vike_execution::TradeUpdate;
use vike_marketdata::TickTrade;
use vike_model::OrderBroker;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use super::*;
use crate::kit::requests::limit_on;
use vike_model::SymbolId;

// ---- Piece 3: live tick / L2 dispatch ----

/// Counts each tick handler and submits a market order from it — proving both that the live
/// runtime dispatches the sub-bar lanes AND that a submission made inside a tick handler routes
/// through the one live path (mint → RiskGate → engine).
#[derive(Default)]
struct TickCounter {
    quotes: Arc<AtomicUsize>,
    trades: Arc<AtomicUsize>,
    books: Arc<AtomicUsize>,
}

impl Strategy<LiveBroker<'_>> for TickCounter {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        self.quotes.fetch_add(1, Ordering::Relaxed);
        broker.place(
            broker.symbol("BTCUSDT").expect("the mount's own"),
            "",
            1,
            1.0,
            OrderPlacement::Market,
            false,
        );
    }
    fn on_tick_trade(&mut self, broker: &mut LiveBroker, _t: &TickTrade) {
        self.trades.fetch_add(1, Ordering::Relaxed);
        broker.place(
            broker.symbol("BTCUSDT").expect("the mount's own"),
            "",
            1,
            1.0,
            OrderPlacement::Market,
            false,
        );
    }
    fn on_l2_book(&mut self, broker: &mut LiveBroker, _b: &L2Book) {
        self.books.fetch_add(1, Ordering::Relaxed);
        broker.place(
            broker.symbol("BTCUSDT").expect("the mount's own"),
            "",
            1,
            1.0,
            OrderPlacement::Market,
            false,
        );
    }
}

#[test]
fn tick_lanes_dispatch_and_route_orders() {
    let engine = engine_on(Venue::Binance, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let quotes = Arc::<AtomicUsize>::default();
    let trades = Arc::<AtomicUsize>::default();
    let books = Arc::<AtomicUsize>::default();
    let mut config = test_config(1.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(TickCounter {
            quotes: Arc::clone(&quotes),
            trades: Arc::clone(&trades),
            books: Arc::clone(&books),
        }),
    ));
    let handle = spawn_core(engine, config);
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    ticks
        .quote(QuoteUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            quote: TickQuote {
                timestamp: 1,
                local_timestamp: 0,
                bid: 100.0,
                ask: 100.2,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: Default::default(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        })
        .unwrap();
    ticks
        .trade(TradeUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            trade: TickTrade {
                timestamp: 2,
                local_timestamp: 0,
                price: 100.1,
                size: 0.5,
                is_buyer_maker: false,
                symbol: Default::default(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        })
        .unwrap();
    let mut book = L2Book::new(0.01);
    book.apply_snapshot(1, &[L2BookLevel::new(100.0, 5.0)], &[L2BookLevel::new(101.0, 5.0)]); // two-sided → mid = 100.5
    ticks
        .book(BookUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            book: Arc::new(book),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .unwrap();

    handle.shutdown_and_join();

    assert_eq!(quotes.load(Ordering::Relaxed), 1, "on_tick_quote fired once");
    assert_eq!(trades.load(Ordering::Relaxed), 1, "on_tick_trade fired once");
    assert_eq!(books.load(Ordering::Relaxed), 1, "on_l2_book fired once");

    // each handler's market order routed through the live path into the engine registry
    let snap = cell.load();
    assert_eq!(snap.orders.len(), 3, "one routed market order per tick handler");
    assert!(
        snap.orders
            .iter()
            .all(|o| o.order_type == vike_model::OrderType::Market && o.side == 1 && o.qty == 1.0)
    );
}

/// Records whether `on_l2_book` was handed the book the lane sent by its `Arc` (`LiveBroker::shared_l2_book`).
struct BookSharer(Arc<std::sync::Mutex<Option<usize>>>);

impl Strategy<LiveBroker<'_>> for BookSharer {
    fn on_l2_book(&mut self, broker: &mut LiveBroker, book: &L2Book) {
        let shared = broker.shared_l2_book(book).map(|arc| Arc::as_ptr(&arc) as usize);
        *self.0.lock().unwrap() = shared;
    }
}

/// The book lane lends a hearer its book by the `Arc` it was sent in, and tells the tick lane which pairs' books
/// nothing on the core reads: a pair no mount hears and no paper book folds is unheard, the mount's own is not.
#[test]
fn the_book_lane_lends_its_arc_and_says_which_books_nobody_reads() {
    let engine = engine_on(Venue::Binance, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let seen = Arc::new(std::sync::Mutex::new(None));
    let mut config = test_config(1.0);
    config.strategy =
        Some(mount_of(Venue::Binance, "BTCUSDT", "1m", Box::new(BookSharer(Arc::clone(&seen)))));
    let handle = spawn_core(engine, config);
    let ticks = handle.tick_sender();
    let quote = |symbol: &str| QuoteUpdate {
        venue: Venue::Binance,
        symbol: symbol.into(),
        quote: TickQuote {
            timestamp: 1,
            local_timestamp: 0,
            bid: 100.0,
            ask: 100.2,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    };
    let mut book = L2Book::new(0.01);
    book.apply_snapshot(1, &[L2BookLevel::new(100.0, 5.0)], &[L2BookLevel::new(101.0, 5.0)]);
    let book = Arc::new(book);
    let sent = Arc::as_ptr(&book) as usize;
    ticks.quote(quote("ETHUSDT")).unwrap();
    ticks
        .book(BookUpdate {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            book,
            lane: vike_execution::TickLaneNo::NONE,
        })
        .unwrap();
    handle.shutdown_and_join();

    assert_eq!(*seen.lock().unwrap(), Some(sent), "the hearer was lent the very Arc the lane sent");
    let key = |symbol: &str| vike_model::InstrumentKey::new(Venue::Binance, symbol);
    assert!(
        ticks.book_unheard(key("ETHUSDT")),
        "no mount hears ETHUSDT and no paper book folds it"
    );
    assert!(!ticks.book_unheard(key("BTCUSDT")), "the mount hears its own pair");
}

// ---- Piece 2: modify / cancel-replace (strategy-minted ids) ----

/// Rests a limit on the first quote, then re-prices/-sizes it by the id `place` answered on later
/// quotes — never seeing the order_client_id (the runtime mints it and files it under the id).
#[derive(Default)]
struct IdModifier {
    bid: Option<vike_model::OrderStrategyId>,
}
impl Strategy<LiveBroker<'_>> for IdModifier {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        if let Some(bid) = self.bid {
            broker.modify(bid, Some(2.0), Some(99.0), None); // 2nd+ quote: re-quote by id
        } else {
            let limit = OrderPlacement::Limit { price: 100.0 };
            self.bid = Some(broker.place(SymbolId::OWN, "bid", 1, 1.0, limit, false)); // 1st quote: rest it
        }
    }
}

#[test]
fn modify_by_id_reprices_resting_order_in_place() {
    let engine = engine_on(Venue::Binance, "BTCUSDT", ModifiableClient::default());
    let mut config = test_config(1.0);
    config.strategy =
        Some(mount_of(Venue::Binance, "BTCUSDT", "1m", Box::new(IdModifier::default())));
    let handle = spawn_core(engine, config);
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    let quote = |ts| QuoteUpdate {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 100.0,
            ask: 100.2,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    };
    ticks.quote(quote(1)).unwrap(); // place "bid" (qty 1 @ 100)
    ticks.quote(quote(2)).unwrap(); // modify its id -> qty 2 @ 99

    handle.shutdown_and_join();

    let snap = cell.load();
    assert_eq!(snap.orders.len(), 1, "modified in place — NOT canceled + re-created");
    let o = &snap.orders[0];
    assert_eq!(o.status, OrderStatus::Accepted, "still resting after modify");
    assert_eq!(o.qty, 2.0, "qty modified by id");
    assert_eq!(o.price, Some(99.0), "price modified by id");
}

// ---- Piece 5: batch submit / mass-cancel ----

#[test]
fn command_batch_submit_then_cancel_batch() {
    let handle = spawn_core(batch_engine(RiskLimits::new()), test_config(0.0));
    let cell = handle.snapshot_cell();
    handle
        .try_command(Command::Order(OrderIntent::SubmitBatch(vec![
            limit_on("binance", "b1", 1, 1.0, 100.0),
            limit_on("binance", "b2", 1, 1.0, 100.5),
            limit_on("binance", "b3", -1, 1.0, 101.0),
        ])))
        .unwrap();
    handle
        .try_command(Command::Order(OrderIntent::CancelBatch(vec![
            vike_order_sessions::test_support::key("b1"),
            vike_order_sessions::test_support::key("b3"),
        ])))
        .unwrap();
    handle.shutdown_and_join(); // lossless: both commands fold before join

    let snap = cell.load();
    assert_eq!(snap.orders.len(), 3, "all three batch orders registered");
    let status = |order_client_id: &str| {
        snap.orders.iter().find(|o| o.order_client_id == key(order_client_id)).unwrap().status
    };
    assert_eq!(status("b1"), OrderStatus::Canceled);
    assert_eq!(status("b2"), OrderStatus::Accepted, "not in the cancel batch");
    assert_eq!(status("b3"), OrderStatus::Canceled);
}

#[test]
fn batch_submit_denies_over_cap_and_submits_the_rest() {
    let limits = RiskLimits { max_notional_per_order: Some(1_000.0), ..RiskLimits::new() };
    let handle = spawn_core(batch_engine(limits), test_config(0.0));
    let cell = handle.snapshot_cell();
    handle
        .try_command(Command::Order(OrderIntent::SubmitBatch(vec![
            limit_on("binance", "ok1", 1, 1.0, 100.0), // notional 100 — ok
            limit_on("binance", "big", 1, 1.0e9, 100.0), // notional 1e11 — DENIED
            limit_on("binance", "ok2", 1, 2.0, 100.0), // notional 200 — ok
        ])))
        .unwrap();
    handle.shutdown_and_join();

    let snap = cell.load();
    assert_eq!(snap.orders.len(), 2, "the over-cap order is denied, not registered");
    assert!(
        snap.orders.iter().all(|o| o.order_client_id != key("big")),
        "denied order absent; the rest of the batch still submitted"
    );
}

/// Places two labelled quotes on the first tick, then pulls ALL quotes via mass_cancel on the next.
struct QuoteThenPull {
    submitted: Arc<AtomicBool>,
}
impl Strategy<LiveBroker<'_>> for QuoteThenPull {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        if self.submitted.swap(true, Ordering::Relaxed) {
            broker.mass_cancel();
        } else {
            broker.place(
                SymbolId::OWN,
                "bid",
                1,
                1.0,
                OrderPlacement::Limit { price: 100.0 },
                false,
            );
            broker.place(
                SymbolId::OWN,
                "ask",
                -1,
                1.0,
                OrderPlacement::Limit { price: 101.0 },
                false,
            );
        }
    }
}

#[test]
fn mass_cancel_pulls_all_live_orders() {
    let submitted = Arc::<AtomicBool>::default();
    let mut config = test_config(0.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(QuoteThenPull { submitted: Arc::clone(&submitted) }),
    ));
    let handle = spawn_core(batch_engine(RiskLimits::new()), config);
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();
    let quote = |ts| QuoteUpdate {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 100.0,
            ask: 100.2,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    };
    ticks.quote(quote(1)).unwrap(); // submit bid + ask (both become Accepted)
    ticks.quote(quote(2)).unwrap(); // mass_cancel

    handle.shutdown_and_join();

    let snap = cell.load();
    assert_eq!(snap.orders.len(), 2);
    assert!(
        snap.orders.iter().all(|o| o.status == OrderStatus::Canceled),
        "mass_cancel canceled every resting order"
    );
}
