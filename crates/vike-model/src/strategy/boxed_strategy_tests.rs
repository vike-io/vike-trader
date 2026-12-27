use super::*;

/// Records which hooks fired via a SHARED counter (`Rc<Cell<_>>`), so the boxed-forwarding
/// test can keep an outside handle and observe what the strategy INSIDE the box actually saw
/// — proving the blanket impl really forwards, not just that the box compiles.
#[derive(Default, Clone)]
struct RecordingStrategy {
    bar_calls: std::rc::Rc<std::cell::Cell<usize>>,
    quote_calls: std::rc::Rc<std::cell::Cell<usize>>,
    last_bar_close: std::rc::Rc<std::cell::Cell<f64>>,
}

impl Strategy<OrderBrokerMock> for RecordingStrategy {
    fn on_bar(&mut self, _broker: &mut OrderBrokerMock, bar: &Bar) {
        self.bar_calls.set(self.bar_calls.get() + 1);
        self.last_bar_close.set(bar.close);
    }
    fn on_tick_quote(&mut self, _broker: &mut OrderBrokerMock, _q: &TickQuote) {
        self.quote_calls.set(self.quote_calls.get() + 1);
    }
}

fn bar(close: f64) -> Bar {
    vike_marketdata::test_support::flat_bar_zero_volume(0, close)
}

fn quote() -> TickQuote {
    TickQuote {
        timestamp: 0,
        local_timestamp: 0,
        bid: 1.0,
        ask: 1.0,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    }
}

#[test]
fn boxed_strategy_forwards_on_bar_and_on_tick_quote_to_the_inner_strategy() {
    let recorder = RecordingStrategy::default();
    // `Box<dyn Strategy<OrderBrokerMock>>` must itself satisfy `Strategy<OrderBrokerMock>` — this line
    // only compiles because of the blanket impl.
    let mut boxed: Box<dyn Strategy<OrderBrokerMock>> = Box::new(recorder.clone());
    let mut broker = OrderBrokerMock::default();

    boxed.on_bar(&mut broker, &bar(123.5));
    boxed.on_tick_quote(&mut broker, &quote());
    boxed.on_tick_quote(&mut broker, &quote());

    // `recorder`'s shared cells see what the strategy INSIDE the box observed.
    assert_eq!(recorder.bar_calls.get(), 1);
    assert_eq!(recorder.quote_calls.get(), 2);
    assert_eq!(recorder.last_bar_close.get(), 123.5);
}

/// `Strategy::on_order_resized` (sdk-17): its default hears nothing, and a box hands the cut on to the strategy inside,
/// its id and both sizes as they came.
#[test]
fn an_order_resized_defaults_to_nothing_and_a_box_forwards_it() {
    let mut broker = OrderBrokerMock::default();
    let order = crate::OrderStrategyId::new(7).expect("an id");
    // the default: a strategy that names no such hook compiles and hears nothing
    RecordingStrategy::default().on_order_resized(&mut broker, order, 10.0, 6.0);
    struct Cuts(std::rc::Rc<std::cell::RefCell<Vec<(crate::OrderStrategyId, f64, f64)>>>);
    impl Strategy<OrderBrokerMock> for Cuts {
        fn on_order_resized(
            &mut self,
            _broker: &mut OrderBrokerMock,
            order: crate::OrderStrategyId,
            asked: f64,
            sent: f64,
        ) {
            self.0.borrow_mut().push((order, asked, sent));
        }
    }
    let heard = std::rc::Rc::default();
    let mut boxed: Box<dyn Strategy<OrderBrokerMock>> = Box::new(Cuts(std::rc::Rc::clone(&heard)));
    boxed.on_order_resized(&mut broker, order, 10.0, 6.0);
    assert_eq!(*heard.borrow(), vec![(order, 10.0, 6.0)]);
}

#[test]
fn boxed_strategy_forwards_save_and_load_state() {
    // a tiny strategy that stores a counter in its state
    struct S {
        n: i64,
    }
    impl<B: OrderBroker> Strategy<B> for S {
        fn save_state(&self) -> Option<crate::StrategyState> {
            crate::StrategyState::of(&self.n).ok()
        }
        fn load_state(
            &mut self,
            state: &crate::StrategyState,
        ) -> Result<(), crate::StrategyStateRefusal> {
            self.n = state.read().map_err(crate::StrategyStateRefusal::new)?;
            Ok(())
        }
    }
    let state = |n: i64| crate::StrategyState::of(&n).ok();
    let mut boxed: Box<dyn Strategy<OrderBrokerMock>> = Box::new(S { n: 7 });
    // save through the box must reach S, not the default None
    assert_eq!(boxed.save_state(), state(7));
    // load through the box must reach S, not the default no-op
    boxed.load_state(&state(42).expect("encodes")).expect("S reads its own state");
    assert_eq!(boxed.save_state(), state(42));
    // and S's refusal comes back through the box, its words kept, nothing applied
    let other = crate::StrategyState::of(&"not a number").expect("encodes");
    let refused = boxed.load_state(&other).expect_err("S refuses a state it cannot read");
    assert!(refused.reason().contains("does not read"), "{refused}");
    assert_eq!(boxed.save_state(), state(42));
}

/// The step's two declarations and its hook reach the strategy in the box, and a step answers its participants by
/// slot: the slots with a bar, in slot order.
#[test]
fn boxed_strategy_forwards_the_bar_step_and_its_declarations() {
    /// Each step heard: its instant, its participants, slot 2's close.
    type Heard = Vec<(i64, Vec<usize>, Option<f64>)>;
    struct S {
        heard: std::rc::Rc<std::cell::RefCell<Heard>>,
    }
    impl<B: OrderBroker> Strategy<B> for S {
        fn hears_bar_steps(&self) -> bool {
            true
        }
        fn on_bar_step(&mut self, _broker: &mut B, step: &BarStep<'_>) {
            let close = step.bar(SymbolId::from_index(2)).map(|b| b.close);
            let participants = step.participants().map(SymbolId::index).collect();
            self.heard.borrow_mut().push((step.timestamp, participants, close));
        }
    }
    let heard = std::rc::Rc::default();
    let mut boxed: Box<dyn Strategy<OrderBrokerMock>> =
        Box::new(S { heard: std::rc::Rc::clone(&heard) });
    assert!(boxed.hears_bar_steps());
    let (a, c) = (bar(10.0), bar(30.0));
    let bars = [Some(&a), None, Some(&c)];
    boxed.on_bar_step(
        &mut OrderBrokerMock::default(),
        &BarStep { timestamp: 60_000, bars: &bars, joined: &[], left: &[] },
    );
    assert_eq!(*heard.borrow(), vec![(60_000, vec![0, 2], Some(30.0))]);
    // a strategy that overrides nothing hears no step
    let plain: Box<dyn Strategy<OrderBrokerMock>> = Box::new(RecordingStrategy::default());
    assert!(!plain.hears_bar_steps());
}

#[test]
fn the_mock_answers_the_leverage_ceiling_it_is_given() {
    let mut mock = OrderBrokerMock::default();
    assert_eq!(mock.leverage_ceiling(), crate::LeverageCeiling::default());
    mock.leverage = crate::LeverageCeiling { mount: Some(3.0), account: Some(10.0) };
    assert_eq!(
        mock.leverage_ceiling(),
        crate::LeverageCeiling { mount: Some(3.0), account: Some(10.0) }
    );
    assert_eq!(crate::LeverageCeiling::margined_at(Some(0.2)), Some(5.0));
    for none in [None, Some(0.0), Some(-0.5), Some(f64::NAN), Some(f64::INFINITY)] {
        assert_eq!(crate::LeverageCeiling::margined_at(none), None, "{none:?}");
    }
}

#[test]
fn boxed_strategy_forwards_on_trading_status_and_the_mock_answers_its_status() {
    struct S {
        heard: std::rc::Rc<std::cell::Cell<Option<crate::TradingStatus>>>,
    }
    impl<B: OrderBroker> Strategy<B> for S {
        fn on_trading_status(&mut self, broker: &mut B, status: &crate::TradingStatus) {
            // the read inside the hook answers what the broker holds
            assert_eq!(broker.trading_status(None), *status);
            self.heard.set(Some(*status));
        }
    }
    let heard = std::rc::Rc::default();
    let mut boxed: Box<dyn Strategy<OrderBrokerMock>> =
        Box::new(S { heard: std::rc::Rc::clone(&heard) });
    let halted = crate::TradingStatus::new(
        Some(crate::accounts::account_keys::AccountRef::sole_account_of(crate::Venue::Bybit)),
        crate::TradingState::Halted,
        crate::TradingStatusCause::Operator,
        5,
    )
    .expect("a cause at its step");
    let mut broker = OrderBrokerMock { status: halted, ..OrderBrokerMock::default() };
    boxed.on_trading_status(&mut broker, &halted);
    assert_eq!(heard.get(), Some(halted));
}

/// A broker that knows no status answers `Active` on no route: every existing broker trades as before.
#[test]
fn the_default_trading_status_read_is_active() {
    use crate::OrderStrategyId;
    struct Bare;
    const ONE: OrderStrategyId = match OrderStrategyId::new(1) {
        Some(id) => id,
        None => unreachable!(),
    };
    impl OrderBroker for Bare {
        fn place(
            &mut self,
            _: SymbolId,
            _: &str,
            _: i32,
            _: f64,
            _: OrderPlacement,
            _: bool,
        ) -> OrderStrategyId {
            ONE
        }
        fn place_group(
            &mut self,
            _: SymbolId,
            _: Vec<(String, OrderListLeg)>,
        ) -> Vec<OrderStrategyId> {
            Vec::new()
        }
        fn modify(&mut self, _: OrderStrategyId, _: Option<f64>, _: Option<f64>, _: Option<f64>) {}
        fn cancel(&mut self, _: OrderStrategyId) {}
        fn deny(
            &mut self,
            _: SymbolId,
            _: &str,
            _: f64,
            _: vike_errors::ErrorCode,
        ) -> OrderStrategyId {
            ONE
        }
        fn average_price(&self, _: SymbolId) -> f64 {
            0.0
        }
        fn position(&self, _: SymbolId) -> f64 {
            0.0
        }
        fn price(&self, _: SymbolId) -> f64 {
            0.0
        }
        fn equity(&self) -> f64 {
            0.0
        }
        fn bars(&self, _: SymbolId) -> &[Bar] {
            &[]
        }
        fn index(&self) -> usize {
            0
        }
        fn now(&self) -> i64 {
            0
        }
    }
    let status = Bare.trading_status(Some(SymbolId::OWN));
    assert_eq!(status.state(), crate::TradingState::Active);
    assert_eq!((status.cause(), status.since_ms(), status.route()), (None, 0, None));
}
