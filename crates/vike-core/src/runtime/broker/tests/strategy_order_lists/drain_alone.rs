//! **The drain's fast path for one buffered submission** (`CoreThread::drain_submission_alone`) leaves exactly what the
//! general drain (`CoreThread::drain_buffered_general`, which `CoreCold::drain_general` forces) leaves for it. Each case
//! below (an order sent, and each refusal of the drain and of the gate behind it, in their order) runs on both drains
//! twice: on a core with no journal (the fast path's own lowering, `CoreThread::lower_drained_submit`) and on a
//! journaling one. Both drains must agree on what the strategy heard, the operator's denied list, what reached the
//! venue, the ids minted, the engine's state digest and every journal record.
//!
//! The trading status's kept all-clear (`CoreCold::status_clear`) closes the file: a status refresh drops it.

use super::*;
use crate::scratch::Scratch;

/// What a run leaves that a strategy, the venue, the operator or the journal can tell.
#[derive(Debug, PartialEq)]
struct Left {
    heard: String,
    denied: String,
    sent: String,
    minted: String,
    digest: u64,
    journal: Vec<serde_json::Value>,
}

struct Case {
    name: &'static str,
    setup: fn(&mut Core),
    /// The mount's leverage cap, if its budget states one.
    cap: Option<f64>,
    calls: Calls,
    /// Whether the order reaches the venue, where the case pins it.
    sent: Option<bool>,
}

fn nothing(_: &mut Core) {}

fn halt(c: &mut Core) {
    c.hot.engine.trading_state = vike_model::TradingState::Halted;
}

/// `Reducing`, with a long of 2 on the mount's symbol to close.
fn reducing_long(c: &mut Core) {
    c.hot.engine.trading_state = vike_model::TradingState::Reducing;
    let key = (vike_model::InstrumentKey::new(VENUE, SYM), vike_model::events::PositionSide::Both);
    let held =
        vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() };
    c.hot.engine.account.positions.insert(key, held);
}

fn notional_capped(c: &mut Core) {
    c.hot.engine.gate.limits.max_notional_per_order = Some(1.0);
}

/// A limit of `qty` at `price` on `side` on `symbol`, placed through the seam under `label`.
fn place(b: &mut LiveBroker, symbol: SymbolId, label: &str, side: i32, qty: f64, price: f64) {
    OrderBroker::place(b, symbol, label, side, qty, OrderPlacement::Limit { price }, false);
}

fn case(
    name: &'static str,
    setup: fn(&mut Core),
    cap: Option<f64>,
    calls: Calls,
    sent: Option<bool>,
) -> Case {
    Case { name, setup, cap, calls, sent }
}

fn cases() -> Vec<Case> {
    vec![
        case(
            "placed",
            nothing,
            None,
            |b| place(b, SymbolId::OWN, "bid", 1, 1.0, 100.0),
            Some(true),
        ),
        case(
            "unlabelled",
            nothing,
            None,
            |b| place(b, SymbolId::OWN, "", 1, 1.0, 100.0),
            Some(true),
        ),
        case(
            "inherent",
            nothing,
            None,
            |b| b.submit_limit_time_in_force(SymbolId::OWN, 1, 1.0, 100.0, TimeInForce::Gtc, None),
            Some(true),
        ),
        case(
            "undeclared",
            nothing,
            None,
            |b| place(b, SymbolId::UNTRADED, "bid", 1, 1.0, 100.0),
            Some(false),
        ),
        case(
            "lifetime",
            nothing,
            None,
            |b| {
                b.submit_limit_time_in_force(
                    SymbolId::OWN,
                    1,
                    1.0,
                    100.0,
                    TimeInForce::Gtd,
                    Some(0),
                )
            },
            Some(false),
        ),
        case(
            "terms",
            nothing,
            None,
            |b| place(b, SymbolId::OWN, "bid", 1, 1.0, f64::NAN),
            Some(false),
        ),
        case("status", halt, None, |b| place(b, SymbolId::OWN, "bid", 1, 1.0, 100.0), Some(false)),
        case(
            "covered",
            reducing_long,
            None,
            |b| place(b, SymbolId::OWN, "ask", -1, 2.0, 100.0),
            None,
        ),
        case(
            "leverage",
            nothing,
            Some(2.0),
            |b| place(b, SymbolId::OWN, "bid", 1, 1_000.0, 100.0),
            Some(false),
        ),
        case(
            "gate",
            notional_capped,
            None,
            |b| place(b, SymbolId::OWN, "bid", 1, 1.0, 100.0),
            Some(false),
        ),
    ]
}

/// A core on deribit with one mount on `X` (id `ol`, capped at `cap`), journaling into `dir` when `journal`, every
/// dispatch at one stamp and one id session, so two runs fold alike; what the strategy hears lands in `heard`.
fn core(dir: &Scratch, journal: bool, cap: Option<f64>, calls: Calls, heard: &Heard) -> Core {
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("ol".to_string()),
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYM.into(),
        interval: "1m".into(),
        strategy: Box::new(Lists { calls, heard: Arc::clone(heard) }).into(),
    };
    let budget = |cap| crate::runtime::MountBudget {
        max_loss: None,
        max_notional: None,
        loss_action: vike_model::MountLossAction::CancelOnly,
        max_leverage: Some(cap),
    };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(|| 5_000_i64),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        strategy: Some(mount),
        mount_budgets: cap
            .map(|cap| (vike_model::MountId::new("ol"), budget(cap)))
            .into_iter()
            .collect(),
        journal_fence_waits_out_stalls: true,
        journal: journal.then(|| crate::runtime::JournalConfig::at(dir.to_path_buf())),
        ..CoreConfig::default()
    };
    let mut c = core_of(engine_on(VENUE, SYM, RecordingClient::default()), Vec::new(), config);
    c.hot.engine.collect_applied_fills = true;
    c
}

/// One drive of the strategy, its lifecycle delivered.
fn drive(c: &mut Core) {
    c.drive_strategy_feed_status(VENUE, SYM.into(), FeedStatus::Disconnected);
    c.dispatch_applied_fills();
}

/// `case` run once, on the general drain when `general`: what it left, and how many drains took the fast path.
fn run_case(case: &Case, journal: bool, general: bool) -> (Left, usize) {
    let dir = Scratch::reserved(&format!("drain-alone-{}-{journal}-{general}", case.name));
    let heard: Heard = Arc::default();
    let mut c = core(&dir, journal, case.cap, case.calls, &heard);
    c.cold.drain_general = general;
    (case.setup)(&mut c);
    // a white-box write of a status input, so the cache is refreshed as every production writer refreshes it
    c.refresh_status();
    drive(&mut c);
    let journal = if journal {
        crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
            .expect("flush");
        Journal::read_all(&dir, &vike_model::test_support::table())
            .expect("readable")
            .iter()
            .map(|r| vike_model::test_support::in_table(|| serde_json::to_value(r)).expect("json"))
            .collect()
    } else {
        Vec::new()
    };
    let left = Left {
        heard: format!("{:?}", heard.lock().unwrap()),
        denied: format!("{:?}", c.cold.denied_orders),
        sent: format!("{:?}", c.hot.engine.client.submissions),
        minted: format!("{:?}", c.hot.order_client_id_gen.state()),
        digest: vike_model::test_support::in_table(|| {
            vike_execution::state_hash(std::slice::from_ref(&c.hot.engine.snapshot_state()))
        }),
        journal,
    };
    (left, c.cold.drained_alone)
}

/// **Every case leaves the same on both drains**, with a journal and without: the same refusal in the same words
/// heard under the same id, the same order sent, the same ids minted, the same state and the same records.
#[test]
fn one_submission_leaves_the_same_on_the_fast_path_and_the_general_drain() {
    for case in cases() {
        for journal in [false, true] {
            let (fast, alone) = run_case(&case, journal, false);
            let (general, none) = run_case(&case, journal, true);
            assert_eq!(
                (alone, none),
                (1, 0),
                "{} (journal {journal}): the fast path ran once",
                case.name
            );
            assert_eq!(fast, general, "{} (journal {journal})", case.name);
            if let Some(sent) = case.sent {
                assert_eq!(
                    fast.sent != "[]",
                    sent,
                    "{} (journal {journal}): premise, the order {} the venue: {}",
                    case.name,
                    if sent { "reached" } else { "never reached" },
                    fast.sent
                );
            }
        }
    }
}

/// **A route the trading status kept clear is judged again after a status refresh**: the mount's first order leaves
/// (its route kept clear), the account halts, and its second order is refused under its id.
#[test]
fn a_kept_all_clear_is_judged_again_after_a_status_refresh() {
    let dir = Scratch::reserved("drain-alone-kept-clear");
    let heard: Heard = Arc::default();
    let calls: Calls = |b| place(b, SymbolId::OWN, "bid", 1, 1.0, 100.0);
    let mut c = core(&dir, false, None, calls, &heard);
    c.refresh_status();
    // a core whose gate judges (a declared leg's, `CoreThread::status_denial`): on one with nothing to refuse it keeps
    // nothing
    c.rare |= RARE_MOUNT_MULTI;
    drive(&mut c);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "premise: the first order left");
    assert!(
        c.cold.status_clear.first().is_some_and(Option::is_some),
        "premise: its route kept clear"
    );

    halt(&mut c);
    c.refresh_status();
    assert!(c.cold.status_clear.is_empty(), "the refresh dropped it");
    drive(&mut c);

    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the second order never left");
    let heard = heard.lock().unwrap();
    assert_eq!(denials(&heard), [(Some(sid(2)), "halted".to_string())]);
}
