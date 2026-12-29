//! The narrower witness for the six hooks the equivalence tape never makes the engine emit.

use std::path::Path;

use vike_marketdata::TickQuote;
use vike_model::{Strategy, SymbolId};
use vike_rust_strategy::abi;
use vike_rust_strategy::host::StrategyFileHost;

use super::drive::load_or_panic;
use super::{PARAMS_TOML, SYMBOL};
use vike_rust_strategy::test_support::OrderBrokerRecording;

// ---------------------------------------------------------------------------------------------
// The narrower witnesses — the six hooks the equivalence tape never makes the engine emit
// ---------------------------------------------------------------------------------------------

/// The six hooks the equivalence comparison CANNOT prove, and what is done about that instead.
///
/// ⚠ **Say which, and why, rather than leaving them quietly untested.** `on_feed_status`,
/// `on_tick_mark`, `on_tick_quote_reference`, `on_flow_toxicity`, `on_order_event`, `on_order_resized` and `on_strategy_params` are driven
/// here for the payloads the comparison's run never hands them: `on_strategy_params` is live-only, and
/// `run_ticks` hears the first four only on the events a run's caller supplies beside its market
/// (`vike_simulator::TickEvent::Reference`, `Mark`, `Flow`, `FeedStatus`) and on a traded foreign leg,
/// none of which the equivalence tape carries. So there is no engine behaviour for two mechanisms to
/// agree or disagree about, and folding them into the bit-for-bit comparison would have meant
/// comparing two runs in which they never happened — an agreement that says nothing, which is
/// exactly the failure mode this file exists to avoid producing.
///
/// What IS honest is narrower and stated as such: drive each hook through the real
/// `StrategyFileHost` host wrapper against a real `dlopen`ed artifact built by the real builder, and
/// read back what reached the user strategy. Everything the equivalence test proves about the
/// PIPELINE is still in play — the template's export, the loader's bind, the host's thunks, the
/// guest's decode, the `catch_unwind` on both sides. What is NOT proven is that an engine would
/// route them the same way, because no engine routes them at all.
///
/// The evidence channel is the fixture's own: each of these hooks submits a SELF-DESCRIBING order, its label
/// `"<hook>:<payload>"` (on the mount's own symbol: a symbol is an id since `ABI_VERSION` 20), so this reads back not merely that the hook fired but which payload
/// crossed — the venue string, an order event's two ids and their absence, the reason text, the `None` barrier.
///
/// ⚠ Called from inside the one `build_fixture_strategy_file` caller rather than from a `#[test]` of its
/// own, for the reason that test's own doc gives: under `nextest` a second test is a second
/// PROCESS, and two processes racing one cold `build_strategy_file` share a scratch target directory.
/// A refused modify's error (`ABI_VERSION` 21): a text and a carried error, rebuilt in the file's own tables.
fn modify_error() -> vike_errors::ErrorCode {
    let carried =
        vike_errors::ParamValue::error(vike_model::RefusalOrderDenial::Halted.error_code());
    let params = [vike_errors::ParamValue::text("risk: halted"), carried];
    vike_errors::ErrorCode::new(vike_errors::ErrorId(11), &params).expect("two params")
}

/// A venue's refusal (`ABI_VERSION` 21): its venue, a float and a signed integer.
fn venue_error() -> vike_errors::ErrorCode {
    use vike_errors::ParamValue;
    let bybit = ParamValue::Venue(vike_model::Venue::Bybit.code());
    let params = [bybit, ParamValue::float(2.5), ParamValue::Int(-1)];
    vike_errors::ErrorCode::new(vike_errors::ErrorId(12), &params).expect("three params")
}

pub(super) fn assert_live_only_hooks_reach_the_strategy_file(so: &Path) {
    use abi::{BrokerRef, OrderEventAbi, StrategyFileStatusAbi};

    let strategy_file = load_or_panic(so);
    let mut broker = OrderBrokerRecording::default();
    {
        let mut strategy: Box<dyn Strategy<OrderBrokerRecording>> =
            Box::new(StrategyFileHost::new(strategy_file.vtable, PARAMS_TOML, "{}"));

        strategy.on_feed_status(&mut broker, vike_model::FeedStatus::Stale);
        strategy.on_tick_mark(
            &mut broker,
            &vike_model::TickMark {
                symbol: vike_marketdata::Symbol::new("btcusdt"),
                price: 64_321.5,
                timestamp: 1_700_000_000_005,
            },
        );
        strategy.on_tick_quote_reference(
            &mut broker,
            vike_model::Venue::Binance,
            &TickQuote {
                timestamp: 1,
                local_timestamp: 0,
                bid: 99.0,
                ask: 101.0,
                bid_size: 0.0,
                ask_size: 0.0,
                symbol: SYMBOL.into(),
            },
        );
        strategy.on_flow_toxicity(
            &mut broker,
            vike_model::FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 7 },
        );
        strategy.on_order_event(
            &mut broker,
            &vike_model::OrderEvent {
                order_strategy_id: vike_model::OrderStrategyId::new(5),
                rebalance_strategy_id: vike_model::OrderStrategyId::new(2),
                kind: vike_model::OrderEventKind::Canceled {
                    cause: vike_model::events::CancelCause::VenueUnknown,
                    error: None,
                },
            },
        );
        // ...and the ABSENT ids (`ABI_VERSION` 18), which cross as 0 and must read back as no id at all.
        strategy.on_order_event(
            &mut broker,
            &vike_model::OrderEvent {
                order_strategy_id: None,
                rebalance_strategy_id: None,
                kind: vike_model::OrderEventKind::Accepted,
            },
        );
        // ...and the typed kinds of `ABI_VERSION` 16: a denial crosses as its TYPE, a refused modify is heard; since
        // 21 every refusal's error crosses typed (a carried one, a venue and a text included) and a reject its cause.
        let event = |kind| vike_model::OrderEvent {
            order_strategy_id: vike_model::OrderStrategyId::new(5),
            rebalance_strategy_id: None,
            kind,
        };
        let denial = vike_model::RefusalOrderDenial::Halted;
        let denied = vike_model::OrderEventKind::Denied {
            error: vike_errors::NestedError::new(denial.error_code()),
            denial,
        };
        strategy.on_order_event(&mut broker, &event(denied));
        let error = vike_errors::NestedError::new(modify_error());
        let modify = vike_model::OrderEventKind::ModifyDenied { error, denial };
        strategy.on_order_event(&mut broker, &event(modify));
        let venue = vike_model::OrderEventKind::ModifyRejected {
            error: vike_errors::NestedError::new(venue_error()),
        };
        strategy.on_order_event(&mut broker, &event(venue));
        let cause = Some(vike_model::events::RejectCause::PostOnlyWouldCross);
        let crossed = vike_model::OrderEventKind::Rejected {
            error: vike_errors::NestedError::new(venue_error()),
            cause,
        };
        strategy.on_order_event(&mut broker, &event(crossed));
        // ...and an account rule's cut (sdk-17): the order's id and both sizes, by value.
        let order = vike_model::OrderStrategyId::new(5).expect("an id");
        strategy.on_order_resized(&mut broker, order, 10.0, 6.0);
        // ...and the trading status, its not-running cause's block crossing with it.
        let block = vike_model::ArmingBlock::NoCredentials;
        strategy.on_trading_status(
            &mut broker,
            &vike_model::TradingStatus::new(
                vike_model::accounts::account_keys::AccountRef::from_word("bybit#HEDGE").ok(),
                vike_model::TradingState::Halted,
                vike_model::TradingStatusCause::of_arming(block)
                    .expect("a block it does not run under"),
                1_700_000_000_000,
            )
            .expect("a cause at its step"),
        );
        strategy.on_strategy_params(
            &mut broker,
            &vike_model::StrategyParams::PositionController(
                vike_model::PositionControllerParams::new(
                    5_000,
                    1.5,
                    // Every leg UNARMED — four `None`s. This is the value a TOML hop could not have
                    // carried AT ALL (`toml` refuses `serialize_none`), so seeing `none` come back is
                    // what makes this a witness for the ENCODING and not only for the dispatch.
                    vike_model::TripleBarrier::default(),
                    0.75,
                ),
            ),
        );
    }

    let halted = vike_model::RefusalOrderDenial::Halted.error_code();
    let expected: Vec<(String, i32, f64)> = vec![
        ("feed:stale".to_string(), 1, 2.0),
        ("mark:btcusdt:1700000000005".to_string(), 1, 64_321.5),
        (format!("refq:binance:{SYMBOL}"), 1, 100.0),
        ("flow:7".to_string(), 1, 0.25),
        ("flow:7".to_string(), -1, 0.75),
        ("ord:5:2:canceled:VenueUnknown|None".to_string(), 1, 1.0),
        ("ord:none:none:accepted:".to_string(), 1, 1.0),
        (format!("ord:5:none:denied:{halted:?}|order.risk.halted"), 1, 1.0),
        (format!("ord:5:none:modify_denied:{:?}|order.risk.halted", modify_error()), 1, 1.0),
        (format!("ord:5:none:modify_rejected:{:?}", venue_error()), 1, 1.0),
        (format!("ord:5:none:rejected:{:?}|Some(PostOnlyWouldCross)", venue_error()), 1, 1.0),
        // an account rule's cut (sdk-17): its id and the size asked in the label, the size sent as the scalar
        ("resized:5:10".to_string(), 1, 6.0),
        (
            "status:bybit#HEDGE:halted:AccountNotRunning(Arming(NotRunningBlock(NoCredentials)))"
                .to_string(),
            1,
            1_700_000_000_000.0,
        ),
        ("params:controller:5000:0.75:none".to_string(), 1, 1.5),
    ];
    // the witness rides the label of a market order on the mount's own symbol (`ABI_VERSION` 20)
    let expected: Vec<(SymbolId, String, i32, f64)> =
        expected.into_iter().map(|(what, side, qty)| (SymbolId::OWN, what, side, qty)).collect();
    assert_eq!(
        broker.submits, expected,
        "a live-only hook did not reach the strategy file, or reached it with a mangled payload. Each \
         entry is `(own symbol, <hook>:<payload>, side, scalar)` written by the fixture itself — read the \
         first differing row: a MISSING row means the hook was never delivered, a row with the \
         wrong payload means the mirror lost a field on the way across."
    );

    // ...and the REFUSAL half of the exhaustive mapping, driven through the same real artifact.
    // Without this, `abi::OrderEventAbi::to_order_lifecycle`'s unknown-kind arm is proven only by a unit test that
    // never crosses a `.so` boundary — and the arm exists precisely so a kind this build does not
    // know is never delivered as a guessed transition.
    let handle =
        (strategy_file.vtable.create)(PARAMS_TOML.as_ptr(), PARAMS_TOML.len(), "{}".as_ptr(), 2);
    assert!(!handle.is_null(), "create must succeed for the BadParams probe");
    let mut probe_broker = OrderBrokerRecording::default();
    let broker_ref = BrokerRef {
        ctx: std::ptr::from_mut(&mut probe_broker).cast(),
        vtable: vike_rust_strategy::host::broker_vtable::<OrderBrokerRecording>(),
    };
    let bad = OrderEventAbi {
        order_strategy_id: 1,
        rebalance_strategy_id: 0,
        // A code no `ORDER_EVENT_*` constant names. If a seventh `OrderEventKind` variant is ever
        // added AND given this code, this probe starts testing delivery instead of refusal —
        // which is why it picks a number far above the six, and why the assertion below names
        // what it is really claiming.
        kind: 9_999,
        cancel_cause: 0,
        denial: 0,
        reject_cause: abi::REJECT_CAUSE_NONE,
        errors: abi::SliceAbi::empty(),
    };
    let status =
        (strategy_file.vtable.on_order_event)(handle, broker_ref, &bad as *const OrderEventAbi);
    (strategy_file.vtable.destroy)(handle);
    assert_eq!(
        status,
        StrategyFileStatusAbi::BadParams,
        "an order-event kind this build does not know must be REFUSED whole. Delivering a guessed \
         transition would make a live order look dead to a strategy's retry machine and free a \
         slot that is still occupied."
    );
    assert!(
        probe_broker.submits.is_empty(),
        "a refused order event must not have reached user code at all, and it did: {:?}",
        probe_broker.submits
    );

    assert_the_four_returning_hooks_answer_as_compiled_in(so);
}

/// The four hooks `ABI_VERSION` 8 wired (`symbols`, `params`, `save_state`, `load_state`) and the two
/// 13 wired (`commission_stated`, `stated_slippage`) answer
/// through a real built strategy file exactly as the same source compiled in answers, before and
/// after a `load_state` (the fixture restores two fields from it, which `save_state` reads back).
/// No backtest engine calls them, so this is the narrower witness the other six get, by value.
fn assert_the_four_returning_hooks_answer_as_compiled_in(so: &Path) {
    let params: vike_model::params::Params = toml::from_str(PARAMS_TOML).expect("valid TOML");
    let mut compiled = super::ma_cross::events::<OrderBrokerRecording>(&params);
    let mut file: Box<dyn Strategy<OrderBrokerRecording>> =
        Box::new(StrategyFileHost::new(load_or_panic(so).vtable, PARAMS_TOML, "{}"));
    assert_eq!(file.symbols(), compiled.symbols(), "the declared legs");
    assert!(!compiled.symbols().is_empty(), "the fixture declares legs, or this compares nothing");
    // `ABI_VERSION` 17: the step is declared as the source declares it
    assert_eq!(file.hears_bar_steps(), compiled.hears_bar_steps(), "whether it hears steps");
    assert!(compiled.hears_bar_steps(), "the fixture hears steps, or this compares nothing");
    // `ABI_VERSION` 18: whether it hears its order events, declared as the source declares it
    assert_eq!(file.hears_order_events(), compiled.hears_order_events(), "whether it hears events");
    assert!(
        !compiled.hears_order_events(),
        "the fixture declines its events (not the default), or this compares nothing"
    );
    // `ABI_VERSION` 23: what its hooks hear, declared as the source declares it
    assert_eq!(file.hears(), compiled.hears(), "what its hooks hear");
    assert_ne!(
        compiled.hears(),
        vike_model::StrategyHears::ALL,
        "the fixture states its own (not the default), or this compares nothing"
    );
    assert_eq!(file.commission_stated(), compiled.commission_stated(), "the stated commission");
    assert!(
        compiled.commission_stated().is_some(),
        "the fixture states a commission, or this compares nothing"
    );
    assert_eq!(file.stated_slippage(), compiled.stated_slippage(), "the stated slippage");
    assert!(
        compiled.stated_slippage().is_some(),
        "the fixture states slippage, or this compares nothing"
    );
    assert_eq!(file.params(), compiled.params(), "the live params, `None` barriers included");
    assert!(compiled.params().is_some(), "the fixture publishes params, or this compares nothing");
    let before = compiled.save_state();
    assert_eq!(file.save_state(), before, "the restart state");
    let state = vike_model::StrategyState::from_json_value(&serde_json::json!(
        {"fills": 4, "buy_fills": 1, "pct_scale": 0.5}
    ));
    file.load_state(&state).expect("the strategy file accepts its own state");
    compiled.load_state(&state).expect("the source compiled in accepts it");
    let after = compiled.save_state();
    assert_ne!(after, before, "the load changed what the fixture saves, or this compares nothing");
    assert_eq!(file.save_state(), after, "the state the strategy file restored");
    // `ABI_VERSION` 17: a state the strategy cannot read is ITS refusal, which crosses back word for word,
    // nothing of it applied; bytes that are not msgpack never reach it, a refusal in the host's words.
    let other = vike_model::StrategyState::from_json_value(&serde_json::json!("not its counters"));
    let refused = file.load_state(&other).expect_err("the strategy file refuses it");
    assert_eq!(Some(&refused), compiled.load_state(&other).err().as_ref(), "the very words");
    assert_eq!(file.save_state(), after, "a refused state applies nothing");
    let garbage = vike_model::StrategyState::from_bytes(vec![0xc1]);
    let undecoded = file.load_state(&garbage).expect_err("bytes that are not msgpack");
    assert!(undecoded.reason().contains("could not decode its input"), "{undecoded}");
    assert_ne!(undecoded, refused, "the host's words, never the strategy's");
}
