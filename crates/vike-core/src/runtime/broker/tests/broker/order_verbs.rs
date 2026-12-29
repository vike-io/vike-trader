//! The placing verbs' ids and symbols, the reduce-only stop, and the order's lifetime from the verb to the client.

use super::*;
use vike_order_sessions::OrderSessions;

/// A buffered submission carries an ID exactly when a placing verb of the portable seam minted it (decision
/// 0313: `OrderBroker::place`, `deny`, each the mount's next id, a refused one included) and a SYMBOL only when its
/// verb named one; the seam's `""` (the mount's own, what a maker passes) carries none, so it allocates nothing. An
/// id names one order of the MOUNT and never an instrument, so `modify(id)`/`cancel(id)` are mount-scoped by
/// construction whatever symbol the order named, and the drain resolves every submission's symbol by its one rule
/// (`resolve_intent_key`). Every inherent verb mints no id and buffers an empty label.
///
/// EXHAUSTIVE over a CLOSED producer set: every `BufferedSubmit` in the workspace is pushed
/// by one of the sites in THIS file, and all of them are driven below. A new
/// submission-producing verb must be added to this sweep.
#[test]
fn a_placing_verb_mints_the_id_and_carries_only_the_symbol_its_verb_named() {
    let mut b = ctx();
    b.set_universe_names(&["BTCUSDT", "ETHUSDT"]);
    let mut b = LiveBroker::new(&mut b);

    // The inherent sizing verbs — `order_target_value`/`order_target_percent` funnel into
    // `order_target`, and `set_holdings` has TWO push arms (no lot grid → the oracle
    // `order_target_percent` path; a lot grid → its own `BufferedSubmit`). Drive both.
    b.order_target(50.0);
    b.order_target_value(1_000.0);
    b.order_target_percent(0.25);
    b.set_holdings(0.5);
    b.lot_size = 1.0;
    b.set_holdings(0.9);

    // The reduce-only market verb, the reduce-only stop, and the two trigger-kind verbs.
    b.submit_market_reduce(-1, 1.0);
    b.submit_stop_reduce(-1, 1.0, 95.0);
    b.submit_stop_limit(-1, 1.0, 95.0, 94.5);
    b.submit_take_profit(-1, 1.0, 105.0, Some(105.5));
    b.submit_take_profit(-1, 1.0, 105.0, None);
    let inherent = b.submissions.len();
    assert!(inherent > 0, "the sweep observed no inherent submission");
    for s in &b.submissions {
        assert!(
            s.id.is_none() && s.label.is_empty() && s.symbol.is_none(),
            "an inherent {} verb minted an id {:?}, a label {:?} or named {:?}",
            s.order_type,
            s.id,
            s.label,
            s.symbol,
        );
    }

    // The portable order seam: the own id (the mount's own, a maker's) carries none; a leg's id rides
    // the row as its symbol, the working kinds' included, whatever the label; each verb mints the next id of the
    // counter the hook was lent.
    use vike_model::{OrderBroker, OrderPlacement, OrderStrategyId};
    let limit = OrderPlacement::Limit { price: 99.0 };
    let eth = OrderBroker::symbol(&b, "ETHUSDT").expect("a leg");
    let own = OrderBroker::place(&mut b, SymbolId::OWN, "own", 1, 1.0, limit, false);
    let leg = OrderBroker::place(&mut b, eth, "leg", 1, 1.0, limit, false);
    let iceberg = OrderPlacement::Iceberg { price: 99.0, display: 0.5 };
    let ice = OrderBroker::place(&mut b, eth, "", 1, 1.0, iceberg, false);
    let no = OrderBroker::deny(
        &mut b,
        eth,
        "no",
        1.0,
        vike_model::RefusalOrderDenial::StrategyRefused.error_code(),
    );
    let id = |n| OrderStrategyId::new(n).expect("an id is above zero");
    assert_eq!([own, leg, ice, no], [id(1), id(2), id(3), id(4)], "the n-th placing verb is id n");
    let rows: Vec<_> = b.submissions[inherent..]
        .iter()
        .map(|s| (s.id, s.label.as_str(), s.symbol.as_deref()))
        .collect();
    let eth = Some("ETHUSDT");
    assert_eq!(
        rows,
        [
            (Some(own), "own", None),
            (Some(leg), "leg", eth),
            (Some(ice), "", eth),
            (Some(no), "no", eth)
        ]
    );
    assert_eq!(b.order_ids().last(), Some(no), "the counter the hook was lent moved with it");
}

/// `submit_stop_reduce` buffers a STOP-kind submission carrying its trigger and the `reduce_only`
/// flag, with no id and on the mount's own symbol, in the ORDER lane (`submissions`): not in the core's
/// own conditional book, which `submit_stop` feeds and which fires a market.
#[test]
fn submit_stop_reduce_buffers_a_flagged_stop_with_its_trigger_in_the_order_lane() {
    let mut b = ctx();
    let mut b = LiveBroker::new(&mut b);
    b.submit_stop_reduce(-1, 2.0, 95.0);

    assert!(b.order_emulation_arms.is_empty(), "not the core's own book");
    let [s] = b.submissions.as_slice() else { panic!("exactly one submission") };
    assert_eq!(s.order_type, vike_model::OrderType::Stop);
    assert_eq!((s.side, s.qty, s.trigger, s.price), (-1, 2.0, Some(95.0), None));
    assert!(s.reduce_only && s.symbol.is_none() && s.id.is_none());
}

// ---- the order's LIFETIME (strategy verbs) ----

/// The two lifetime verbs buffer a LIMIT order that carries the lifetime, and every verb that names none is
/// the order as it always was (`Gtc`, no expiry): the lifetime is an additive field, not a new default.
#[test]
fn the_lifetime_verbs_buffer_a_limit_order_that_carries_it() {
    use vike_model::TimeInForce;
    let mut b = ctx();
    b.set_universe_names(&["BTCUSDT", "ETHUSDT"]);
    let mut b = LiveBroker::new(&mut b);
    b.submit_limit_post_only(SymbolId::OWN, 1, 2.0, 99.5);
    let eth = vike_model::OrderBroker::symbol(&b, "ETHUSDT").expect("a leg");
    b.submit_limit_time_in_force(eth, -1, 1.0, 101.0, TimeInForce::Gtd, Some(4_102_444_800_000));
    use vike_model::{OrderBroker, OrderPlacement};
    OrderBroker::place(
        &mut b,
        SymbolId::OWN,
        "",
        1,
        1.0,
        OrderPlacement::Limit { price: 98.0 },
        false,
    );
    OrderBroker::place(&mut b, SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
    b.order_target(7.0);
    let got: Vec<_> = b
        .submissions
        .iter()
        .map(|s| {
            let expiry = BufferedSubmitTerms::of(s.terms.as_deref()).gtd_expiry;
            (s.order_type.clone(), s.price, s.time_in_force, expiry)
        })
        .collect();
    let limit = vike_model::OrderType::Limit;
    assert_eq!(got[0], (limit.clone(), Some(99.5), TimeInForce::PostOnly, None));
    assert_eq!(got[1], (limit.clone(), Some(101.0), TimeInForce::Gtd, Some(4_102_444_800_000)));
    assert_eq!(b.submissions[1].symbol.as_deref(), Some("ETHUSDT"), "the verb names its symbol");
    assert_eq!(got[2], (limit, Some(98.0), TimeInForce::Gtc, None));
    for s in &b.submissions[3..] {
        let expiry = BufferedSubmitTerms::of(s.terms.as_deref()).gtd_expiry;
        assert_eq!((s.time_in_force, expiry), (TimeInForce::Gtc, None));
    }
}

mod lifetime_through_the_core {
    use std::sync::{Arc, Mutex};

    use super::*;
    use vike_execution::testing::RecordingClient;
    use vike_marketdata::TickQuote;
    use vike_model::TimeInForce;

    use crate::runtime::test_support::core_of;
    use crate::testkit::mount_of;
    use vike_execution::testing::engine_on;

    /// Rests ONE post-only buy at the bid on every quote.
    struct PostOnlyAtTheBid {
        seen: Arc<Mutex<usize>>,
    }
    impl Strategy<LiveBroker<'_>> for PostOnlyAtTheBid {
        fn on_tick_quote(&mut self, broker: &mut LiveBroker, q: &TickQuote) {
            *self.seen.lock().unwrap() += 1;
            broker.submit_limit_post_only(SymbolId::OWN, 1, 1.0, q.bid);
        }
    }

    /// A core on the ROSTER venue `venue` (so the capability preflight really runs), the strategy
    /// mounted on it, then one quote.
    fn quote_once(venue: Venue, symbol: &str) -> CoreThread<RecordingClient<OrderSessions>> {
        let strategy = Box::new(PostOnlyAtTheBid { seen: Arc::new(Mutex::new(0)) });
        let config = CoreConfig {
            strategy: Some(mount_of(venue, symbol, "1m", strategy)),
            ..Default::default()
        };
        let mut c = core_of(
            engine_on(venue, symbol, RecordingClient::<OrderSessions>::default()),
            Vec::new(),
            config,
        );
        c.dispatch(Ingest::Quote(QuoteUpdate {
            venue,
            symbol: symbol.into(),
            quote: TickQuote {
                timestamp: 1,
                local_timestamp: 1,
                bid: 100.0,
                ask: 100.1,
                bid_size: 10.0,
                ask_size: 10.0,
                symbol: Default::default(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        }));
        c
    }

    /// A strategy's post-only order reaches the venue's client as a post-only LIMIT order on a venue that maps it.
    #[test]
    fn a_strategys_post_only_order_reaches_the_client_as_post_only() {
        let c = quote_once(Venue::Okx, "BTC-USDT-SWAP");
        assert_eq!(
            c.hot.engine.client.submissions.len(),
            1,
            "it cleared pre-trade and reached the client"
        );
        let sent = &c.hot.engine.client.submissions[0];
        assert_eq!(sent.time_in_force, TimeInForce::PostOnly);
        assert_eq!(sent.order_type, vike_model::OrderType::Limit);
        assert_eq!(sent.price, Some(100.0));
    }

    /// ...and is refused BY NAME on a venue with no post-only order: a terminal rejection the strategy and the
    /// operator can read, never a plain GTC limit that could take liquidity.
    #[test]
    fn a_strategys_post_only_order_is_refused_by_name_where_the_venue_has_none() {
        let mut c = quote_once(Venue::Oanda, "EUR_USD");
        assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the client");
        let order = c.hot.engine.registry.values().next().expect("the refusal is registered");
        assert_eq!(order.status, vike_model::OrderStatus::Rejected);
        c.drain_delivered();
        let tif = vike_venues::PreflightDeny::IbapiTimeInForce {
            tif: "PostOnly".into(),
            venue: vike_model::Venue::Oanda,
        };
        let rejected = crate::runtime::test_support::twin_errors(
            &c,
            vike_model::events::EventKind::OrderRejected,
        );
        assert!(rejected.contains(&Some(tif.error_code())), "TIF_UNSUPPORTED: {rejected:?}");
    }
}
