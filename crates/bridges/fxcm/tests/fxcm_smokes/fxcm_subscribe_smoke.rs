//! LIVE FXCM demo smoke of the INSTRUMENT SUBSCRIPTION (the owner's "trade ANY ticker of the venue", 2026-10-26): a
//! symbol FXCM holds as view-only or disabled is made tradable by the BRIDGE, on all three paths that need it.
//!
//! ```text
//! export FCSDK_DIR=<repo>/vendor/fcsdk/linux LD_LIBRARY_PATH=$FCSDK_DIR/lib VIKE_SETTINGS_DIR=<project>/settings
//! cargo test -p vike-fxcm --features fxcm --test fxcm_smokes -- --ignored --nocapture fxcm_subscribe_smoke::
//! ```
//!
//! 1. **The exec path**: a far-from-market LIMIT (rests, cannot fill, cancelled) on a pair that is not tradable. The
//!    exec thread subscribes it before it places the order (`crate::subscription`, `ensure`). A SECOND order, at an
//!    explicit price, then goes through the login-time snapshot lookup (`findOffer`) on the same session and pair.
//! 2. **The facts path**: `reads::quoted_facts`, what the control door asks, on a pair that is not tradable.
//! 3. **The price lane**: a pair that is not tradable is wanted on the process desk and a tick arrives.
//! 4. **The permission path** ([`DENIED`], USD/HKD): a pair the demo account may not create orders on is refused BY NAME,
//!    nothing is sent, and a row that is not tradable is not subscribed for nothing.
//!
//! ⚠ **RE-RUNNABLE, and never vacuous**: each path takes a pair that is NOT tradable RIGHT NOW (the first `V` or `D`
//! regular forex row of [`CANDIDATES`] that no earlier path took), asserts it read `V`/`D` before and `T` after, and says
//! which it picked. FXCM keeps a subscription and the bridge never un-subscribes, so every run leaves its three pairs
//! tradable; a run that finds fewer than three not-tradable candidates FAILS (extend [`CANDIDATES`]) instead of passing
//! over a path it did not exercise. It prints every Offers row that changed between the run's start and its end.
//!
//! Leaves the account FLAT (no fill is possible). It opens TWO sessions of the demo login (exec and reconcile, as the
//! daemon does), so run it when the daemon's own FXCM account is stopped (`vike-trader account deactivate --id <N>`;
//! reactivate it after), and it reads the demo account's login by ITS ROW whether or not the row is active.
//!
//! Triple-gated like the other `*_smoke.rs`: `#[ignore]`, self-skips with no fxcm demo account in the store, and
//! self-skips on a box whose shim did not load (`no ForexConnect shim` is NOT a pass: look for `LOGIN OK`).
//!
//! The OLD-SHIM run (a shim that predates `forex_connect_set_subscription`; 2026-10-26 against the one installed on the CI box) is this
//! test run from a directory whose `../lib/libfcshim.so` is the old shim (the loader's first rung); it is expected to
//! FAIL its `T` assertions with NAMED refusals, which is what that run is for.

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_execution::{ExecutionClient, event_channel};
use vike_fxcm::account::quote_rate::{INSTRUMENT_FOREX, Offer};
use vike_fxcm::reconcile_client_for;
use vike_fxcm::refusals::{RefusalFxcmOrder, RefusalFxcmOrderId, RefusalFxcmSubscribeId};
use vike_math::powers::power_of_ten;
use vike_model::OrderCancelIntent;
use vike_model::OrderRequest;
use vike_model::events::{Event, OrderRejected};
use vike_order_sessions::test_support::{key, table};

use crate::common;
use crate::common::next_event;

/// The default account's registry label: the one the process price desk polls.
const ACCOUNT: &str = vike_fxcm::feed::PRICED_ACCOUNT;

/// Regular forex pairs the smoke may take, in the order it prefers them: FXCM's own conversion legs (`V`) first, then
/// pairs it holds `D`. The first one that is not tradable when a path asks is that path's pair. ⚠ NOT USDHKD: the demo
/// account's order permissions for it read Disabled (the one forex row of 48), so no order on it can be accepted: the
/// first run of 2026-10-26 13:51 UTC picked it and panicked on FXCM's `ORA-20102: Access Violation`. It has a step of
/// its own, [`DENIED`].
const CANDIDATES: [&str; 15] = [
    "EURJPY", "EURAUD", "EURCAD", "CHFJPY", "GBPCHF", "AUDCAD", "CADJPY", "NZDJPY", "GBPCAD",
    "GBPNZD", "GBPAUD", "AUDNZD", "USDSEK", "EURSEK", "EURNOK",
];

/// The pair the demo account may not trade (`canCreateEntryOrder` and `canCreateMarketOpenOrder` read Disabled while the
/// row reads `T` or `V`/`D` like any other): an order on it must be refused BY NAME, before anything is sent.
const DENIED: &str = "USDHKD";

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

fn order(order_client_id: &str, symbol: &str, price: Option<f64>) -> OrderRequest {
    OrderRequest {
        data_delay: None,
        display_quantity: None,
        release: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        account: None,
        combo_legs: Vec::new(),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Fxcm,
        symbol: symbol.into(),
        side: 1,
        // ONE lot of a forex pair on the demo is its base unit size, 1000 (measured on EUR/USD, EUR/GBP, USD/JPY).
        qty: 1000.0,
        order_type: vike_model::OrderType::from_stored("limit"),
        price, // None rests RESTING_PIPS away from the quote; Some rests at that rate: neither can fill
        trigger_price: None,
        trigger_by: None,
        reduce_only: false,
        time_in_force: Default::default(),
        gtd_expiry: None,
        timestamp: now_ms(),
        parent_order_id: None,
        linked_order_ids: vec![],
        order_list_id: None,
        contingency_type: None,
        weight: 0.0,
        stop: None,
        trail: None,
        extreme: None,
        on_close: false,
        margin_mode: None,
    }
}

fn name_of(pair: &str) -> String {
    format!("{}/{}", &pair[..3], &pair[3..])
}

fn row_of(reads: &vike_fxcm::account::reads::AccountReads, pair: &str) -> Offer {
    let name = name_of(pair);
    reads
        .offers()
        .expect("an Offers table")
        .into_iter()
        .find(|o| o.instrument == name)
        .unwrap_or_else(|| panic!("{name} is not in the Offers table"))
}

/// The first candidate that is a regular forex row, not tradable right now, and not taken by an earlier path.
fn pick(reads: &vike_fxcm::account::reads::AccountReads, taken: &[&str]) -> &'static str {
    let table = reads.offers().expect("an Offers table");
    CANDIDATES
        .iter()
        .copied()
        .find(|c| {
            !taken.contains(c)
                && table.iter().any(|o| {
                    o.instrument == name_of(c) && o.instrument_type == INSTRUMENT_FOREX && o.subscription != "T"
                })
        })
        .unwrap_or_else(|| {
            panic!(
                "no candidate is left that is not tradable (taken: {taken:?}): every earlier run subscribed them. Extend \
                 CANDIDATES with regular forex pairs the table lists as `V` or `D`; the smoke does not pass over a path it \
                 did not exercise"
            )
        })
}

/// The grid price `percent` percent below the pair's bid: a BUY limit there rests and cannot fill.
fn far_below_bid(row: &Offer, percent: f64) -> f64 {
    let scale = power_of_ten(row.digits).expect("a listed pair's digits are within 22");
    (row.bid * (1.0 - percent / 100.0) * scale).round() / scale
}

/// Whether `e` ends the order with the subscription refusal `id` (`RefusalFxcmOrder::Subscribe`, which carries it).
fn subscription_refused_as(e: &OrderRejected, id: RefusalFxcmSubscribeId) -> bool {
    let error = e.error.map(vike_errors::NestedError::written);
    common::refused_as(error.as_ref(), RefusalFxcmOrderId::Subscribe.word())
        && match error.as_ref().and_then(|code| code.params().first().copied()) {
            Some(vike_errors::ParamValue::Error(inner)) => {
                common::refused_as(inner.get().as_ref(), id.word())
            }
            _ => false,
        }
}

/// Whether `e` says the ACCOUNT may not trade its instrument: the shim's refusal of the order before the send (`-16`,
/// `FC_ORDER_NOT_PERMITTED`, as `RefusalFxcmOrder::NativeNotSent`) or of its subscription (`OrdersNotPermitted`).
fn not_permitted(e: &OrderRejected) -> bool {
    let native = RefusalFxcmOrder::NativeNotSent { code: -16, message: String::new() }.error_code();
    let shim_refused =
        e.error.map(vike_errors::NestedError::written).as_ref().is_some_and(|code| {
            code.id == native.id && code.params().first() == native.params().first()
        });
    shim_refused || subscription_refused_as(e, RefusalFxcmSubscribeId::OrdersNotPermitted)
}

fn status_changes(before: &[Offer], after: &[Offer]) -> Vec<String> {
    before
        .iter()
        .filter_map(|b| {
            let now = after.iter().find(|a| a.instrument == b.instrument)?;
            (now.subscription != b.subscription)
                .then(|| format!("{}: {} -> {}", b.instrument, b.subscription, now.subscription))
        })
        .collect()
}

#[test]
#[ignore = "live demo; opens two sessions of the demo login; leaves the account flat and three more pairs tradable"]
fn fxcm_subscribes_a_symbol_it_is_asked_to_trade_admit_or_price() {
    vike_log::test_init();
    let Some(config) = common::demo_config() else {
        eprintln!("skip: no fxcm demo account credentials");
        return;
    };
    if !vike_fxcm::sdk_available() {
        eprintln!("skip: no ForexConnect shim on this box (NOT a pass)");
        return;
    }
    let sessions = vike_order_sessions::test_support::table();
    let _reconcile = reconcile_client_for(&config, "EURUSD", ACCOUNT, &sessions)
        .expect("the reconcile login failed (re-run with --nocapture: the session thread logs FXCM's words)");
    println!("LOGIN OK (reconcile session)");
    let reads = vike_fxcm::account::reads::account_reads(ACCOUNT).expect("registered");
    let table_before = reads.offers().expect("an Offers table");
    let count = |t: &[Offer], s: &str| t.iter().filter(|o| o.subscription == s).count();
    println!(
        "TABLE BEFORE: rows={} T={} V={} D={}",
        table_before.len(),
        count(&table_before, "T"),
        count(&table_before, "V"),
        count(&table_before, "D")
    );
    let execution_pair = pick(&reads, &[]);
    let facts_pair = pick(&reads, &[execution_pair]);
    let price_pair = pick(&reads, &[execution_pair, facts_pair]);
    println!(
        "PICKED (each is `V` or `D` right now): exec={execution_pair} facts={facts_pair} price={price_pair}"
    );

    // 1. THE EXEC PATH: a resting limit on a pair that is not tradable. Nothing subscribed it for the order.
    let before = row_of(&reads, execution_pair);
    assert_ne!(before.subscription, "T", "{execution_pair} must start not tradable");
    let (events, mut rx) = event_channel(64);
    let mut client = common::spawn_client(config.clone(), events);
    let order_client_id = format!("fxsub{}", now_ms());
    let started = Instant::now();
    client.submit(&order(&order_client_id, execution_pair, None), &table()).unwrap();
    match next_event(&mut rx, 60) {
        Some(Event::OrderSubmitted(e)) => assert_eq!(e.order_client_id, key(&order_client_id)),
        other => panic!("expected OrderSubmitted, got {other:?}"),
    }
    let market_open = before.trading_status == "O";
    match next_event(&mut rx, 60) {
        Some(Event::OrderAccepted(e)) => {
            println!(
                "EXEC PATH: first limit on {execution_pair} (was `{}`) RESTING venue_order_id={:?} after {} ms",
                before.subscription,
                e.venue_order_id,
                started.elapsed().as_millis()
            );
            client
                .cancel(key(order_client_id.as_str()), &table(), OrderCancelIntent::Unspecified)
                .unwrap();
            match next_event(&mut rx, 60) {
                Some(Event::OrderCanceled(c)) => {
                    assert_eq!(c.order_client_id, key(&order_client_id))
                }
                other => panic!("expected OrderCanceled, got {other:?}"),
            }
        }
        Some(Event::OrderRejected(e)) if !market_open => {
            println!(
                "EXEC PATH: the market for {execution_pair} is closed: acceptance NOT asserted ({e:?})"
            );
        }
        other => panic!(
            "the first order on {execution_pair} (was `{}`) must be accepted once the bridge has subscribed it; got {other:?}",
            before.subscription
        ),
    }
    let after = row_of(&reads, execution_pair);
    assert_eq!(after.subscription, "T", "the exec path must leave {execution_pair} tradable");
    println!(
        "EXEC PATH: {execution_pair} subscription {} -> {}",
        before.subscription, after.subscription
    );

    // The SECOND order, at an explicit price, on the same session and pair: it is placed through the login-time snapshot
    // lookup (`findOffer`), not a fresh quote. It is accepted whether the snapshot's STATUS followed the subscription (it
    // does: MEASURED on a second session) or the lookup's one fresh re-read caught it; the time says which is likelier.
    if market_open {
        let order_client_id2 = format!("fxsubx{}", now_ms());
        let px = far_below_bid(&after, 2.0);
        let started = Instant::now();
        client.submit(&order(&order_client_id2, execution_pair, Some(px)), &table()).unwrap();
        match next_event(&mut rx, 60) {
            Some(Event::OrderSubmitted(e)) => assert_eq!(e.order_client_id, key(&order_client_id2)),
            other => panic!("expected OrderSubmitted, got {other:?}"),
        }
        match next_event(&mut rx, 60) {
            Some(Event::OrderAccepted(e)) => {
                println!(
                    "EXEC PATH: second limit on {execution_pair} AT {px} (explicit price: the snapshot lookup) RESTING venue_order_id={:?} after {} ms",
                    e.venue_order_id,
                    started.elapsed().as_millis()
                );
                client
                    .cancel(
                        key(order_client_id2.as_str()),
                        &table(),
                        OrderCancelIntent::Unspecified,
                    )
                    .unwrap();
                match next_event(&mut rx, 60) {
                    Some(Event::OrderCanceled(c)) => {
                        assert_eq!(c.order_client_id, key(&order_client_id2))
                    }
                    other => panic!("expected OrderCanceled, got {other:?}"),
                }
            }
            other => panic!(
                "the second order on the now tradable {execution_pair} must be accepted; got {other:?}"
            ),
        }
    }

    // A CFD (an index, a commodity, a share) that is NOT tradable is never subscribed: the order that names it reaches the
    // exec thread without any facts admission, the shim refuses it by name (`-14`), and the row is left exactly as it was.
    let cfd = table_before
        .iter()
        .find(|o| {
            o.instrument_type != INSTRUMENT_FOREX
                && o.subscription != "T"
                && !o.instrument.contains('/')
                && o.instrument == o.instrument.to_ascii_uppercase()
        })
        .cloned();
    if let Some(cfd) = cfd {
        let order_client_id3 = format!("fxcfd{}", now_ms());
        client.submit(&order(&order_client_id3, &cfd.instrument, None), &table()).unwrap();
        match next_event(&mut rx, 60) {
            Some(Event::OrderSubmitted(e)) => assert_eq!(e.order_client_id, key(&order_client_id3)),
            other => panic!("expected OrderSubmitted, got {other:?}"),
        }
        match next_event(&mut rx, 60) {
            Some(Event::OrderRejected(e)) => {
                println!(
                    "CFD PATH: {} (`{}`, type {}) REFUSED: {e:?}",
                    cfd.instrument, cfd.subscription, cfd.instrument_type
                );
                assert!(
                    subscription_refused_as(&e, RefusalFxcmSubscribeId::TypeRefused),
                    "a CFD must be refused by name, not subscribed: {e:?}"
                );
            }
            other => panic!("a CFD that is not tradable must be refused; got {other:?}"),
        }
        let still = reads.offers().expect("an Offers table");
        let row = still.iter().find(|o| o.instrument == cfd.instrument).expect("listed");
        assert_eq!(row.subscription, cfd.subscription, "the bridge must not write for a CFD");
    } else {
        println!("CFD PATH: SKIPPED, the table lists no non-forex row that is not tradable");
    }

    // THE PERMISSION PATH: a pair the ACCOUNT may not trade (the demo's USD/HKD) is refused BY NAME before anything is sent,
    // never as FXCM's bare `ORA-20102: Access Violation`, and a row that is not tradable is not subscribed for nothing. An
    // account FXCM HAS enabled for it simply places and cancels the order: the permission is the venue's to give.
    if let Some(before) = reads
        .offers()
        .expect("an Offers table")
        .into_iter()
        .find(|o| o.instrument == name_of(DENIED))
    {
        let order_client_id4 = format!("fxden{}", now_ms());
        client.submit(&order(&order_client_id4, DENIED, None), &table()).unwrap();
        match next_event(&mut rx, 60) {
            Some(Event::OrderSubmitted(e)) => assert_eq!(e.order_client_id, key(&order_client_id4)),
            other => panic!("expected OrderSubmitted, got {other:?}"),
        }
        match next_event(&mut rx, 60) {
            Some(Event::OrderRejected(e)) => {
                println!("PERMISSION PATH: {DENIED} (`{}`) REFUSED: {e:?}", before.subscription);
                assert!(
                    not_permitted(&e),
                    "the refusal must say the ACCOUNT may not trade it: {e:?}"
                );
                assert_eq!(
                    row_of(&reads, DENIED).subscription,
                    before.subscription,
                    "a pair no order can use must not be subscribed for nothing"
                );
            }
            Some(Event::OrderAccepted(_)) => {
                println!("PERMISSION PATH: {DENIED} was ACCEPTED: this account may trade it");
                client
                    .cancel(
                        key(order_client_id4.as_str()),
                        &table(),
                        OrderCancelIntent::Unspecified,
                    )
                    .unwrap();
                match next_event(&mut rx, 60) {
                    Some(Event::OrderCanceled(c)) => {
                        assert_eq!(c.order_client_id, key(&order_client_id4))
                    }
                    other => panic!("expected OrderCanceled, got {other:?}"),
                }
            }
            other => {
                panic!("the order on {DENIED} must be refused by name or accepted; got {other:?}")
            }
        }
    } else {
        println!("PERMISSION PATH: SKIPPED, {DENIED} is not in the Offers table");
    }
    client.detach();

    // 2. THE FACTS PATH: what the control door asks.
    let before = row_of(&reads, facts_pair);
    assert_ne!(before.subscription, "T", "{facts_pair} must start not tradable");
    match vike_fxcm::account::reads::quoted_facts(ACCOUNT, facts_pair) {
        Ok(f) => println!(
            "FACTS PATH: {facts_pair} (was `{}`): tick {} lot {} quote {:?}",
            before.subscription,
            f.properties.tick_size,
            f.properties.step_size,
            f.quote.as_ref().map(|q| (&q.quote_currency, q.account_per_quote.get()))
        ),
        Err(why) => panic!(
            "the facts of {facts_pair} (was `{}`) must come back: {why}",
            before.subscription
        ),
    }
    let after = row_of(&reads, facts_pair);
    assert_eq!(after.subscription, "T", "the facts path must leave {facts_pair} tradable");
    println!(
        "FACTS PATH: {facts_pair} subscription {} -> {}",
        before.subscription, after.subscription
    );

    // 3. THE PRICE LANE: a pair that is not tradable is wanted and a tick arrives.
    let before = row_of(&reads, price_pair);
    assert_ne!(before.subscription, "T", "{price_pair} must start not tradable");
    let ticks = Arc::new(vike_data::RecordingSink::default());
    let engine = vike_fxcm::feed::process_engine().expect("fxcm's row is served");
    let mut stream = vike_bridge_core::data_client::bus::client::DataClientBusClient::new(
        engine,
        Arc::clone(&ticks) as Arc<dyn vike_data::DataClientSink>,
        || {},
    );
    vike_data::DataClient::subscribe_quotes(&mut stream, vike_marketdata::Symbol::new(price_pair))
        .expect("the price lane accepts the pair");
    let until = Instant::now() + Duration::from_secs(40);
    while ticks.quotes().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
    }
    let first = ticks.quotes().first().map(|q| q.2.clone());
    let after = row_of(&reads, price_pair);
    println!(
        "PRICE PATH: {price_pair} (was `{}`): first tick {first:?}; subscription now {}",
        before.subscription, after.subscription
    );
    vike_data::DataClient::shutdown(&mut stream);
    assert_eq!(after.subscription, "T", "the price lane must leave {price_pair} tradable");
    if market_open {
        assert!(first.is_some(), "no tick for {price_pair} within 40 s");
    }

    let table_after = reads.offers().expect("an Offers table");
    println!("TABLE CHANGES: {:?}", status_changes(&table_before, &table_after));
    println!(
        "TABLE AFTER: rows={} T={} V={} D={}",
        table_after.len(),
        count(&table_after, "T"),
        count(&table_after, "V"),
        count(&table_after, "D")
    );
    println!("SUBSCRIBE SMOKE DONE");
}
