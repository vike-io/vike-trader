//! A start parked behind a gateway that is not logged in yet (owner ruling 2026-11-16).

use super::*;

// ---- a start parked behind a gateway that is not logged in yet (owner ruling 2026-11-16) ----------------

/// How often the lane was asked to start `venue`'s adapter, a refused start included.
fn start_calls(lane: &TradeLaneScript, venue: &str) -> usize {
    lane.calls()
        .iter()
        .filter(|c| matches!(c, TradeCall::Start { account, .. } if account.venue.word() == venue))
        .count()
}

/// A lane whose IBKR start is refused `venue unreachable` (IB Gateway not logged in: its port does not answer),
/// beside a binance account, and the hub over it, with the gateway CLOSED.
fn parked_rig() -> (Arc<FakeGateway>, Arc<Rows>, TradeLaneScript, SocketlessHub) {
    let gw = FakeGateway::start();
    gw.close();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let lane = TradeLaneScript::new(&["ibkr", "binance"])
        .with_link_watch("ibkr", watch(&gw, &rows))
        .with_start(
            "ibkr",
            None,
            ScriptedStart::refuse(ArmingBlock::VenueUnreachable, "ibkr: connection refused"),
        );
    let hub = hub_over(lane.clone());
    (gw, rows, lane, hub)
}

/// The parked refusal's words after its id, or a failure naming the reply.
fn parked_words(reply: AdapterReply) -> String {
    match reply {
        AdapterReply::NotRunning { block_word, refusal_text } => {
            assert_eq!(block_word.block(), ArmingBlock::VenueUnreachable, "{refusal_text}");
            let id = format!("error [{}]: ", RefusalGatewayhubTradeId::StartParked.word());
            refusal_text
                .strip_prefix(&id)
                .unwrap_or_else(|| panic!("the parked refusal shows its id: {refusal_text}"))
                .to_string()
        }
        other => panic!("expected the parked refusal, got {other:?}"),
    }
}

/// The server start no longer waits for IB Gateway (owner ruling 2026-11-16): a start that finds it not logged in
/// is PARKED with the words `trade health` shows, every other venue starts at once, no adapter is built and no
/// order is sent while it waits, and the gateway's login starts the parked one on the next probe, in the same daemon.
#[test]
fn a_start_before_the_gateway_logs_in_is_parked_and_comes_up_on_the_next_probe_with_no_restart() {
    let (gw, rows, lane, hub) = parked_rig();

    let first = open(&hub, "tradehub-1", None);
    let words = parked_words(start(&first.lease, 7));
    assert!(words.starts_with(GATEWAY_NOT_LOGGED_IN), "{words}");

    // Every other venue starts at once.
    let binance = hub
        .open(TradeLeaseOpenRequest {
            account: vike_execution::testing::account_key("binance"),
            ..request("tradehub-1", None)
        })
        .expect("the binance open is accepted");
    let (_, reply) =
        crate::adapter_start(&binance.lease, "binance", 1, false, Duration::from_secs(2));
    assert!(matches!(reply, AdapterReply::Running { .. }), "{reply:?}");
    assert!(
        hub.session_status(vike_execution::testing::account_key("binance"))
            .is_some_and(|s| s.adapter_up)
    );

    // The tradehub detaches after a refused start, and asks again on its backoff: the parked session stays.
    assert_eq!(
        first.lease.handle(TradeUp::Detach { phase: DetachPhase::Final }),
        TradeLeaseHoldFlow::End
    );
    first.lease.close();
    first.lease.finish();
    assert_eq!(hub.sessions(), 2, "a client's final detach does not retire a parked session");
    let again = open(&hub, "tradehub-1", None);
    assert!(parked_words(start(&again.lease, 8)).starts_with(GATEWAY_NOT_LOGGED_IN));

    // An order sent meanwhile is rejected with the words and reaches no venue.
    let conn = connection(Arc::clone(&again.lease));
    assert_eq!(
        again.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-parked") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(conn.wait_reason(GATEWAY_NOT_LOGGED_IN), "the order is rejected with the parked words");

    // The supervisor runs its passes and asks the closed gateway for no start.
    let before = rows.reads();
    assert!(wait_until(WAIT, || rows.reads() >= before + 3), "the parked start's supervisor runs");
    assert_eq!(start_calls(&lane, "ibkr"), 1, "no start reached the gateway after the first");
    assert!(
        lane.adapter("ibkr", None).is_none(),
        "no IBKR adapter while the gateway is not logged in"
    );
    assert!(!adapter_up(&hub));

    // The gateway logs in: the parked start comes up on the next probe, in this daemon.
    let _ = lane.clone().with_start("ibkr", None, ScriptedStart::live());
    gw.reopen();
    assert!(wait_until(REBUILD_WAIT, || adapter_up(&hub)), "the parked start came up");
    assert_eq!(start_calls(&lane, "ibkr"), 2, "the supervisor's one start");
    assert!(wait_until(WAIT, || conn.ended()), "the parked session's lease ends at its new epoch");

    // The tradehub's next ask is answered from the running adapter: its engine is built from that reply.
    let up = open(&hub, "tradehub-1", None);
    assert!(matches!(expect_frame(&up.lease), TradeDown::ReconcileNow { .. }));
    assert!(matches!(start(&up.lease, 9), AdapterReply::Running { .. }));
    assert_eq!(start_calls(&lane, "ibkr"), 2, "no second start");
    assert!(
        hub.session_status(vike_execution::testing::account_key("binance"))
            .is_some_and(|s| s.adapter_up)
    );
}

/// A parked start whose account the rows stop is given up, and the gateway's login then starts nothing.
#[test]
fn a_parked_start_the_rows_stop_is_never_started() {
    let (gw, rows, lane, hub) = parked_rig();
    let first = open(&hub, "tradehub-1", None);
    let _ = parked_words(start(&first.lease, 7));
    let _ = lane.clone().with_start("ibkr", None, ScriptedStart::live());
    let before = rows.reads();
    rows.answer_with_the_gateway_back(&gw, Err(ArmingBlock::AccountInactive));
    assert!(wait_until(WAIT, || rows.reads() > before), "the supervisor asked the rows");
    std::thread::sleep(Duration::from_millis(200));
    assert!(gw.is_open());
    assert_eq!(
        start_calls(&lane, "ibkr"),
        1,
        "a stopped account is not started when its gateway logs in"
    );
    assert!(!adapter_up(&hub));
}
