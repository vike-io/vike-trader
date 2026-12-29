//! **The drain's fast path for one buffered submission** (`CoreThread::drain_submission_alone`) leaves exactly what the
//! general drain (`CoreThread::drain_buffered_general`, which `CoreCold::drain_general` forces) leaves for it. Each case
//! below (an order sent, and each refusal of the drain and of the gate behind it, in their order) runs on both drains
//! twice: on a core with no journal (the fast path's own lowering, `CoreThread::lower_drained_submit`) and on a
//! journaling one. Both drains must agree on what the strategy heard, the operator's denied list, what reached each
//! venue, the in-bar facts each book was told, the ring's notes, the ids minted, the engines' state digest and every
//! journal record.
//!
//! The PLAIN fork's own cases close the list: each verb that buffers a plain row, the late judges' lane (a capped
//! mount, a book that asks for the in-bar facts, an account rule's cut, each lowered by the plain lowering; a row that
//! is not plain and a row carrying a fill's price, each kept on the lowering it had), a stopped account, a leg named by
//! its account on a second engine, a labelled stream. Then the copy a core that states execution reports takes, and the
//! recycled box. Then the engine's plain door (`Engine::submit_order_owned_plain`, which the plain lowering takes on a
//! core that hands its order over): an order of another kind never takes it, a plain order carries nothing of the
//! order its box last carried, and a limit at no finite price takes the door every order takes. Which door an order
//! came by, a book sees only when it is asked to answer by return (`RecordingClient::born_plain`): the cases run once
//! more on a core of a history core's shape (`Case::born`), each held to its door.
//!
//! The trading status's kept all-clear (`CoreCold::status_clear`) closes the file: a status refresh drops it.

use super::*;
use crate::scratch::Scratch;
use vike_order_sessions::OrderSessions;

/// What a run leaves that a strategy, a venue, the operator or the journal can tell.
#[derive(Debug, PartialEq)]
struct Left {
    heard: String,
    denied: String,
    /// Every request an engine's client was sent, each with its engine's index.
    sent: String,
    /// The in-bar facts each engine's book was told (`RecordingClient::in_bar_facts`).
    told: String,
    /// The ring's notes of the drive (`CoreCold::recent_notes`).
    said: String,
    minted: String,
    digest: u64,
    journal: Vec<serde_json::Value>,
}

/// A run: what it left, and what it says of itself (the premises a case is held to).
struct Ran {
    left: Left,
    /// How many drains took the fast path (`CoreCold::drained_alone`).
    alone: usize,
    /// How many rows the fast path's PLAIN fork took (`CoreThread::drained_plain`).
    plain: usize,
    /// Whether the core journals (`RARE_JOURNAL`).
    journals: bool,
    /// Whether the core states execution reports (`RARE_EXECUTION_REPORTS`).
    reports: bool,
    /// Whether the core's spare box (`CoreHot::spare_request`) still holds an order: one LENT to its engine
    /// (`Engine::submit_order_as`) stays in its box, one handed over (`Engine::submit_order_owned`, a plain order's
    /// `Engine::submit_order_owned_plain`) is moved out of it and the box comes back emptied.
    kept: bool,
    /// The roomiest storage a request's links hold (`Vec::capacity` of `OrderRequest::linked_order_ids`), among the
    /// core's spare box and every order an engine registered: the mark of the box [`spare_of_another_kind`] preloads,
    /// which a request keeps only when it was written in that very box.
    links_room: usize,
    /// The door each order sent to be answered by return came by, engine by engine (`RecordingClient::born_plain`):
    /// `true` the plain one. Empty on a core that asks no book to answer so: every core but [`Case::born`]'s.
    born_plain: Vec<bool>,
}

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    setup: fn(&mut Core),
    /// The mount's leverage cap, if its budget states one.
    cap: Option<f64>,
    calls: Calls,
    /// Whether the order reaches the venue, where the case pins it.
    sent: Option<bool>,
    /// Whether the book asks for the in-bar facts (`RecordingClient::wants_in_bar_facts`): every drain of such a core
    /// takes the late judges (`RARE_DRAINS_LATE`).
    asks: bool,
    /// Whether the mount trades the account `MAIN` of its venue and declares the leg [`ALT_LEG`], on the account `ALT`
    /// a second engine runs.
    alt: bool,
    /// A premise: a piece of what the run left, as [`Left`] prints it (none when empty).
    shows: &'static str,
    /// Whether the core has a history core's shape (`CoreThread::answers_by_return`: registries that free their
    /// finished orders, a bus that drops what it folded, books that say they hold no event), so a drain's submit is
    /// sent to be answered BY RETURN and its book records the door it came by (`Ran::born_plain`). Only a core with
    /// no journal asks so.
    born: bool,
}

/// The leg a case's mount names by its account (`Case::alt`, decision 0293): the mount's own symbol on the second
/// account of its venue.
const ALT_LEG: &str = "X@deribit/ALT";

/// How much room [`spare_of_another_kind`] gives its box's links: more than any request the lowering writes holds.
const SPARE_LINKS: usize = 37;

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

/// [`reducing_long`], on a gate that blocks a reduce-only order past the position (`RiskLimits`'
/// `block_reduce_only_overshoot`).
fn reducing_long_overshoot_blocked(c: &mut Core) {
    reducing_long(c);
    c.hot.engine.gate.limits.block_reduce_only_overshoot = true;
}

/// A reduce-only MARKET order of `qty` selling the mount's own symbol, labelled `close`: a strategy's market close.
fn closing(b: &mut LiveBroker, qty: f64) {
    OrderBroker::place(b, SymbolId::OWN, "close", -1, qty, OrderPlacement::Market, true);
}

/// The mount's account stopped (decision 0169): its engine is a tombstone.
fn stopped(c: &mut Core) {
    c.cold.retired_engines.with(&mut c.rare, |v| v.push(0));
}

/// The mount's stream labelled DELAYED (decision 0140), as its feed reports it.
fn delayed(c: &mut Core) {
    c.dispatch(Ingest::DataDelay(Box::new(vike_execution::DataDelayUpdate {
        venue: VENUE,
        symbol: SYM.into(),
        stream: vike_model::StreamWord::Lane(vike_model::StreamLabel::Quotes),
        delay: vike_model::StreamDelay::DELAYED,
    })));
}

/// A limit of `qty` at `price` on `side` on `symbol`, placed through the seam under `label`.
fn place(b: &mut LiveBroker, symbol: SymbolId, label: &str, side: i32, qty: f64, price: f64) {
    OrderBroker::place(b, symbol, label, side, qty, OrderPlacement::Limit { price }, false);
}

/// The plain limit most cases place: a buy of 1 at 100 on the mount's own symbol, labelled `bid`.
fn bid(b: &mut LiveBroker) {
    place(b, SymbolId::OWN, "bid", 1, 1.0, 100.0);
}

fn case(
    name: &'static str,
    setup: fn(&mut Core),
    cap: Option<f64>,
    calls: Calls,
    sent: Option<bool>,
) -> Case {
    Case { name, setup, cap, calls, sent, asks: false, alt: false, shows: "", born: false }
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
        // the plain order path's rows (`CoreThread::drain_submission_alone`'s fork): the two plain kinds a verb of
        // each family buffers, and the rows beside them that are NOT plain
        case(
            "market",
            nothing,
            None,
            |b| {
                OrderBroker::place(b, SymbolId::OWN, "buy", 1, 1.0, OrderPlacement::Market, false);
            },
            Some(true),
        ),
        case("target", nothing, None, |b| b.order_target(1.0), Some(true)),
        case(
            "reduce-only",
            reducing_long,
            None,
            |b| {
                let order = OrderPlacement::Limit { price: 100.0 };
                OrderBroker::place(b, SymbolId::OWN, "close", -1, 2.0, order, true);
            },
            None,
        ),
        case(
            "stop",
            nothing,
            None,
            |b| {
                let order = OrderPlacement::Stop { trigger: 95.0 };
                OrderBroker::place(b, SymbolId::OWN, "stop", -1, 1.0, order, false);
            },
            None,
        ),
        // a reduce-only MARKET order is a plain row of its own copy (`REDUCE_ONLY`): a close of the long, which leaves
        // carrying its flag, ...
        Case {
            shows: "reduce_only: true",
            ..case("closing-market", reducing_long, None, |b| closing(b, 2.0), Some(true))
        },
        // ... one past the long on a gate that blocks the overshoot, refused by the engine's gate, ...
        Case {
            shows: "ReduceOnlyOvershoot",
            ..case(
                "closing-overshoot",
                reducing_long_overshoot_blocked,
                None,
                |b| closing(b, 3.0),
                Some(false),
            )
        },
        // ... and one on a flat book under a halt, refused by the drain's trading status (a halt trusts no flag)
        case("closing-halted", halt, None, |b| closing(b, 1.0), Some(false)),
        // The plain rows and core states the fork's review named as never run down the PLAIN copy. `set_holdings`'s
        // own row (its lot walk's, 49: the fallback through `order_target` would size 50). A feed-status hook is lent
        // no price and the engine states no lot grid, so the hook writes its sizing inputs.
        Case {
            shows: "qty: 49.0",
            ..case(
                "holdings",
                nothing,
                None,
                |b| {
                    b.price = 100.0;
                    b.equity = 10_000.0;
                    b.set_quote_rate(1.0);
                    b.set_grid(7.0, 0.0, 0.0, 0.0);
                    b.set_holdings(0.5);
                },
                Some(true),
            )
        },
        // The late judges' lane (`CoreThread::drain_submission_late`), an order it lets out. A PLAIN row that carries no
        // in-bar fact is lowered there by the plain lowering (`CoreThread::apply_journaled_strategy_intent`'s `PLAIN`:
        // the copies the fast path's own lowering takes), and the general drain's twin by the general one: under a
        // mount's cap (`core` holds the premise), ...
        case("capped", nothing, Some(5.0), bid, Some(true)),
        // ... on a core whose book asks for the in-bar facts, a row that carries none (the book is told nothing), ...
        Case {
            asks: true,
            shows: r#"told: "[[]]""#,
            ..case("late", nothing, None, bid, Some(true))
        },
        // ... and under an account rule of `[risk]` that cuts it (`CoreConfig::account_rules`): half the account may
        // be at risk, so a buy of 100 at 100 on its 10 000 leaves as 50.
        Case {
            shows: "qty: 50.0",
            ..case(
                "ruled",
                |c| {
                    let open_risk_percent_max = Some(50.0);
                    c.hot.config.account_rules = Some(vike_model::AccountRules {
                        open_risk_percent_max,
                        ..Default::default()
                    });
                    // the writer of the flag that sends every drain through the late judges (`RARE_DRAINS_LATE`)
                    c.refresh_paper_engines();
                },
                None,
                |b| place(b, SymbolId::OWN, "bid", 1, 100.0, 100.0),
                Some(true),
            )
        },
        // The rows the late judges keep on the general lowering: one that is not plain (an inherent verb's limit, under
        // a mount's cap), ...
        case(
            "capped-inherent",
            nothing,
            Some(5.0),
            |b| b.submit_limit_time_in_force(SymbolId::OWN, 1, 1.0, 100.0, TimeInForce::Gtc, None),
            Some(true),
        ),
        // ... and a plain row carrying a fill's price (`BufferedSubmitTerms::delivered_at`): the one term a plain row
        // can carry, lowered on the told lane. Noted by the door the fill wrapper notes it by after a fill's hook
        // (`runtime/cold/in_bar_facts.rs`'s `StrategyInBarFacts`), called here from the hook itself: no fill is delivered.
        Case {
            asks: true,
            shows: "delivered_at: Some(99.0)",
            ..case(
                "told",
                nothing,
                None,
                |b| {
                    bid(b);
                    assert!(b.in_bar_facts, "premise: the slot's broker notes the facts");
                    b.note_delivered_at(99.0);
                },
                Some(true),
            )
        },
        // a stopped account: refused at the drain, before the mint (the lowering's own refusal of one is behind it)
        Case { shows: "AccountStopped", ..case("stopped", stopped, None, bid, Some(false)) },
        // a leg named by its account: the request names the account, and the second engine's book is sent it
        Case {
            alt: true,
            shows: "[(1, OrderRequest",
            ..case(
                "account-leg",
                nothing,
                None,
                |b| {
                    let leg = OrderBroker::symbol(b, ALT_LEG).expect("the declared leg");
                    place(b, leg, "hedge", -1, 1.0, 100.0);
                },
                Some(true),
            )
        },
        // a labelled stream: the order carries its label and the ring says so
        Case { shows: "data_delay: Some(", ..case("delayed", delayed, None, bid, Some(true)) },
    ]
}

/// The cases whose row is NOT plain (`BufferedSubmit::plain` unset, or a reduce-only limit): an inherent verb's limit
/// (also under a mount's cap), a lifetime, a limit at no finite price, a reduce-only limit, a stop. Every other case's
/// row takes the PLAIN fork, a reduce-only market order's its `REDUCE_ONLY` copy.
const NOT_PLAIN: [&str; 6] =
    ["inherent", "lifetime", "terms", "reduce-only", "stop", "capped-inherent"];

/// The request box of an order of another kind, every field an order kind brings set, its links and legs too, and
/// the four an order of any kind may carry that the plain writer leaves alone (the margin mode, the trigger series,
/// the account, the delay label): what the core's spare box (`CoreHot::spare_request`) holds after a reduce-only
/// trailing stop-limit with a release left it. Its links' storage is roomier than any the lowering makes
/// ([`SPARE_LINKS`]): the box's own mark (`Ran::links_room`).
fn spare_of_another_kind(c: &mut Core) {
    let other = vike_model::orders::client_id::OrderIdKey::EMPTY;
    let mut linked_order_ids = Vec::with_capacity(SPARE_LINKS);
    linked_order_ids.push(other);
    c.hot.spare_request = Some(Box::new(vike_model::OrderRequest {
        order_type: OrderType::Stop,
        trigger_price: Some(95.0),
        trail: Some(1.0),
        limit_offset: Some(0.5),
        reduce_only: true,
        time_in_force: TimeInForce::Day,
        gtd_expiry: Some(9),
        release: Some(vike_model::OrderRelease { at: 9, price: None }),
        attributes: Some(vike_model::OrderAttributes { all_or_none: true, ..Default::default() }),
        trail_percent: Some(2.0),
        adjust: Some(vike_model::OrderStopAdjust {
            at: 105.0,
            to: vike_model::OrderStopAdjustTo::Stop { stop: 99.0 },
        }),
        peg: Some(vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 1.0 }),
        display_quantity: Some(0.5),
        parent_order_id: Some(other),
        linked_order_ids,
        order_list_id: Some(other),
        contingency_type: Some(ContingencyType::Oco),
        weight: 3.0,
        on_close: true,
        combo_legs: spread_legs(None),
        margin_mode: Some(vike_model::MarginMode::Isolated),
        trigger_by: Some(vike_model::TriggerBy::Mark),
        account: Some(vike_model::accounts::account_keys::AccountLabel::Named("OLD".into())),
        data_delay: Some(vike_model::StreamDelay::DELAYED),
        ..Default::default()
    }));
}

/// A deribit engine on `X` for the account `route_key` names.
fn account_engine(route_key: &str) -> vike_execution::Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(VENUE, SYM, RecordingClient::<OrderSessions>::default());
    e.route_key = vike_execution::testing::account_key(route_key);
    // What `spawn_core` turns on for a mounted engine, which `core_of` does not: the lifecycle buffer.
    e.collect_applied_fills = true;
    e
}

/// A core on deribit with one mount on `X` (id `ol`, capped at `case.cap`, its book and its accounts `case`'s),
/// journaling into `dir` when `journal`, every dispatch at one stamp and one id session, so two runs fold alike; what
/// the strategy hears lands in `heard`.
fn core(dir: &Scratch, journal: bool, case: &Case, heard: &Heard) -> Core {
    let (mut primary, mut extras, account, symbols) = if case.alt {
        let leg = MountLeg::named(ALT_LEG, VENUE).expect("a leg on another account of the venue");
        let main = vike_model::accounts::account_keys::AccountLabel::Named("MAIN".into());
        let alt = vec![(10_000.0, account_engine("deribit#ALT"))];
        (account_engine("deribit#MAIN"), alt, Some(main), vec![leg])
    } else {
        let client = RecordingClient::<OrderSessions> {
            wants_in_bar_facts: case.asks,
            ..RecordingClient::<OrderSessions>::default()
        };
        (engine_on(VENUE, SYM, client), Vec::new(), None, Vec::new())
    };
    if case.born {
        for e in std::iter::once(&mut primary).chain(extras.iter_mut().map(|(_, e)| e)) {
            e.registry.free_finished();
            e.client.has_no_events = true;
        }
    }
    let mount = Mount {
        order_client_id_code: None,
        account,
        symbols,
        controller_id: Some("ol".to_string()),
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYM.into(),
        interval: "1m".into(),
        strategy: Box::new(Lists { calls: case.calls, heard: Arc::clone(heard) }).into(),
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
        mount_budgets: case
            .cap
            .map(|cap| (vike_model::MountId::new("ol"), budget(cap)))
            .into_iter()
            .collect(),
        journal_fence_waits_out_stalls: true,
        journal: journal.then(|| crate::runtime::JournalConfig::at(dir.to_path_buf())),
        ..CoreConfig::default()
    };
    let mut c = core_of(primary, extras, config);
    c.hot.engine.collect_applied_fills = true;
    if case.born {
        c.hot.bus.drop_folded_events();
    }
    assert!(
        c.hot.mounts.first().is_some_and(Option::is_some),
        "{}: premise, the mount runs: {:?}",
        case.name,
        c.hot.recent
    );
    assert_eq!(
        c.rare & RARE_DRAINS_LATE != 0,
        case.asks,
        "{}: premise, every drain takes the late judges exactly where a book asks for the in-bar facts",
        case.name
    );
    assert_eq!(
        c.rare & RARE_MOUNT_LEVERAGE_CAP != 0,
        case.cap.is_some(),
        "{}: premise, the mount's drains take the late judges exactly where its budget caps its leverage",
        case.name
    );
    c
}

/// One drive of the strategy, its lifecycle delivered.
fn drive(c: &mut Core) {
    c.drive_strategy_feed_status(VENUE, SYM.into(), FeedStatus::Disconnected);
    c.dispatch_applied_fills();
}

/// `case` run once, on the general drain when `general`.
fn run_case(case: &Case, journal: bool, general: bool) -> Ran {
    let dir = Scratch::reserved(&format!("drain-alone-{}-{journal}-{general}", case.name));
    let heard: Heard = Arc::default();
    let mut c = core(&dir, journal, case, &heard);
    c.cold.drain_general = general;
    (case.setup)(&mut c);
    // a white-box write of a status input, so the cache is refreshed as every production writer refreshes it
    c.refresh_status();
    // the count is this thread's: what an earlier core of it left is read away
    c.drained_plain();
    // the ring's notes of the drive alone: what the assembly and the setup said is the same on both drains
    let said_before = c.cold.recent_notes.len();
    drive(&mut c);
    let plain = c.drained_plain();
    let journal = if journal {
        crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
            .expect("flush");
        Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("readable")
            .iter()
            .map(|r| {
                vike_order_sessions::test_support::in_table(|| serde_json::to_value(r))
                    .expect("json")
            })
            .collect()
    } else {
        Vec::new()
    };
    let engines = || 0..=c.hot.extra_engines.len();
    let sent: Vec<_> = engines()
        .flat_map(|i| c.engine(i).client.submissions.iter().map(move |r| (i, r)))
        .collect();
    let told: Vec<_> = engines().map(|i| &c.engine(i).client.in_bar_facts).collect();
    let said: Vec<_> = c.cold.recent_notes.iter().skip(said_before).collect();
    let states: Vec<_> = engines().map(|i| c.engine(i).snapshot_state()).collect();
    let registered = engines().flat_map(|i| c.engine(i).registry.values().map(|o| &o.request));
    let links_room = c
        .hot
        .spare_request
        .as_deref()
        .into_iter()
        .chain(registered)
        .map(|r| r.linked_order_ids.capacity())
        .max()
        .unwrap_or(0);
    let left = Left {
        heard: format!("{:?}", heard.lock().unwrap()),
        denied: format!("{:?}", c.cold.denied_orders),
        sent: format!("{sent:?}"),
        told: format!("{told:?}"),
        said: format!("{said:?}"),
        minted: format!("{:?}", c.hot.order_client_id_gen.state()),
        digest: vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&states)),
        journal,
    };
    Ran {
        left,
        alone: c.cold.drained_alone,
        plain,
        journals: c.rare & RARE_JOURNAL != 0,
        reports: c.rare & RARE_EXECUTION_REPORTS != 0,
        kept: c.hot.spare_request.as_deref().is_some_and(|r| !r.order_client_id.is_empty()),
        links_room,
        born_plain: engines().flat_map(|i| c.engine(i).client.born_plain.iter().copied()).collect(),
    }
}

/// How many of `journal`'s records are of `kind` (a record serializes under its variant's name).
fn records(journal: &[serde_json::Value], kind: &str) -> usize {
    journal.iter().filter(|r| r.get(kind).is_some()).count()
}

/// **Every case leaves the same on both drains**, with a journal and without: the same refusal in the same words
/// heard under the same id, the same order sent, the same facts told, the same notes said, the same ids minted, the
/// same state and the same records. The fast path's PLAIN fork takes exactly the plain rows, so each of them is held
/// to the general drain's unforked body, and each row that is not plain to the body it always took.
#[test]
fn one_submission_leaves_the_same_on_the_fast_path_and_the_general_drain() {
    for case in cases() {
        for journal in [false, true] {
            let fast = run_case(&case, journal, false);
            let general = run_case(&case, journal, true);
            assert_eq!(
                (fast.alone, general.alone),
                (1, 0),
                "{} (journal {journal}): the fast path ran once",
                case.name
            );
            assert_eq!(
                (fast.plain, general.plain),
                (usize::from(!NOT_PLAIN.contains(&case.name)), 0),
                "{} (journal {journal}): the PLAIN fork takes a plain row, on the fast path alone",
                case.name
            );
            assert_eq!(
                (fast.journals, fast.reports),
                (journal, journal),
                "{} (journal {journal}): premise, a core states execution reports exactly where it journals",
                case.name
            );
            assert_eq!(fast.left, general.left, "{} (journal {journal})", case.name);
            if let Some(sent) = case.sent {
                assert_eq!(
                    fast.left.sent != "[]",
                    sent,
                    "{} (journal {journal}): premise, the order {} the venue: {}",
                    case.name,
                    if sent { "reached" } else { "never reached" },
                    fast.left.sent
                );
            }
            let left = format!("{:?}", fast.left);
            assert!(
                left.contains(case.shows),
                "{} (journal {journal}): premise, the run shows `{}`: {left}",
                case.name,
                case.shows
            );
        }
    }
}

/// **A core that states execution reports lowers a plain order by the JOURNALED plain copy, and LENDS it to its
/// engine.** Assembly turns the reports on exactly where it opens a journal, so on such a core the fast path's PLAIN
/// fork lowers by `lower_submit_as::<false, false, true, false>` (`CoreThread::apply_journaled_strategy_intent`), never by
/// the DRAINED copy: its journal holds the mint's record, which only a copy that is not DRAINED writes. There the
/// order is lent (`Engine::submit_order_as`, the box kept with the order in it), where a core with neither hands it
/// over (`Engine::submit_order_owned_plain`, the box back emptied). White-box, the reports' bit alone on a core with no
/// journal (no assembly makes one): the DRAINED plain copy lends its order too, and leaves what the general drain
/// leaves.
#[test]
fn a_core_that_states_execution_reports_takes_the_journaled_plain_copy_and_lends_its_order() {
    let plain = case("reports", nothing, None, bid, Some(true));
    for journal in [false, true] {
        let ran = run_case(&plain, journal, false);
        assert_eq!(
            (ran.journals, ran.reports, ran.plain),
            (journal, journal, 1),
            "journal {journal}: the reports are on exactly on a journaling core, and the row took the PLAIN fork"
        );
        assert_ne!(ran.left.sent, "[]", "premise (journal {journal}): the order reached the venue");
        assert_eq!(
            records(&ran.left.journal, "MintedSubmit"),
            usize::from(journal),
            "journal {journal}: the mint's record, the journaled copy's alone"
        );
        assert_eq!(
            records(&ran.left.journal, "ExecutionReport") > 0,
            journal,
            "journal {journal}: the order's report is journaled where reports are on"
        );
        assert_eq!(
            ran.kept, journal,
            "journal {journal}: a core that states reports lends the order, any other hands it over"
        );
    }
    let alone = case("reports-alone", |c| c.rare |= RARE_EXECUTION_REPORTS, None, bid, Some(true));
    let fast = run_case(&alone, false, false);
    let general = run_case(&alone, false, true);
    assert_eq!(
        (fast.journals, fast.reports, fast.plain),
        (false, true, 1),
        "premise: the reports alone, and the row took the PLAIN fork"
    );
    assert_ne!(fast.left.sent, "[]", "premise: the order reached the venue");
    assert!(fast.kept && general.kept, "both drains lend the order where reports are on");
    assert_eq!(fast.left, general.left, "the reports alone");
}

/// **A plain order carries nothing of the box it is written into** (the core's spare box, `CoreHot::spare_request`, is
/// the last order's, of any kind): written over a box whose every kind field is set, a plain limit leaves on both
/// drains, with a journal and without, exactly what it leaves from a fresh box, the request the venue got included;
/// through the fast path's own request write and through the late judges' (a capped mount's order under its cap).
/// Premise: the order was written in that very box, whose links' storage only it has (`Ran::links_room`).
#[test]
fn a_plain_order_carries_nothing_of_the_box_it_is_written_into() {
    for (cap, names) in
        [(None, ("fresh-box", "recycled-box")), (Some(5.0), ("fresh-late", "recycled-late"))]
    {
        let fresh = case(names.0, nothing, cap, bid, Some(true));
        let recycled = case(names.1, spare_of_another_kind, cap, bid, Some(true));
        for journal in [false, true] {
            for general in [false, true] {
                let clean = run_case(&fresh, journal, general);
                let over = run_case(&recycled, journal, general);
                let at = format!("{} (journal {journal}, general drain {general})", names.1);
                assert_eq!(
                    over.plain,
                    usize::from(!general),
                    "{at}: the fast path took the row down its PLAIN fork"
                );
                assert_ne!(over.left.sent, "[]", "{at}: premise, the order reached the venue");
                assert!(
                    over.links_room >= SPARE_LINKS && clean.links_room < SPARE_LINKS,
                    "{at}: premise, the order was written in the preloaded box and in no other: its links hold \
                     room for {}, a fresh box's for {}",
                    over.links_room,
                    clean.links_room
                );
                assert_eq!(clean.left, over.left, "{at}");
            }
        }
    }
}

/// **A reduce-only MARKET order takes its engine's plain door WITH its flag, and an order of another kind never takes
/// it** (`Engine::submit_order_owned_plain`). Only a `PLAIN` lowering reaches that door, and only after writing its
/// request plain (`vike_model::OrderRequestPlain::write`, which REWRITES the kind, keeps the caller's reduce-only flag
/// and tests nothing), so the fast path's fork is the only guard and an order that passed it wrongly would leave as a
/// plain market order. A reduce-only market order (a strategy's market close: its row is `BufferedSubmit::plain`) takes
/// the PLAIN fork's `REDUCE_ONLY` copy and reaches its venue a market order carrying the flag; a stop reaches it as it
/// was placed, its trigger on it, and its row never takes the PLAIN fork: on a core with no journal (the one that hands
/// its order to that door) and on a journaling one. Sent to be answered by return (`Case::born`), the close reaches its
/// book by the plain door for a reduce-only order (`ExecutionClient::submit_born_plain_reduce_only`) and the stop by
/// the door every order takes (`ExecutionClient::submit_born`).
#[test]
fn a_reduce_only_market_order_takes_the_plain_door_with_its_flag_and_a_stop_never_does() {
    let stop: Calls = |b| {
        let order = OrderPlacement::Stop { trigger: 95.0 };
        OrderBroker::place(b, SymbolId::OWN, "stop", -1, 1.0, order, false);
    };
    // the order, the terms the venue must get, and whether its row takes the PLAIN fork
    let orders = [
        (
            case("closing-market", reducing_long, None, |b| closing(b, 2.0), None),
            ["order_type: Market", "reduce_only: true"],
            true,
        ),
        (
            case("resting-stop", nothing, None, stop, None),
            ["order_type: Stop", "trigger_price: Some(95.0)"],
            false,
        ),
    ];
    // every run is judged before any is refused, so a failure names each order that left by the wrong path
    let mut wrong = Vec::new();
    for (order, terms, plain) in &orders {
        for (journal, born) in [(false, false), (true, false), (false, true)] {
            let ran = run_case(&Case { born, ..*order }, journal, false);
            assert_eq!(
                (ran.alone, ran.journals),
                (1, journal),
                "{} (journal {journal}): premise, the fast path drained it",
                order.name
            );
            if ran.plain != usize::from(*plain)
                || !terms.iter().all(|term| ran.left.sent.contains(term))
                || ran.born_plain != vec![*plain; usize::from(born)]
            {
                wrong.push(format!(
                    "{} (journal {journal}, by return {born}): the PLAIN fork took {} row(s), the doors of the \
                     orders sent to be answered by return (`true`: the plain one) {:?}, the venue got {}",
                    order.name, ran.plain, ran.born_plain, ran.left.sent
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "an order left by the wrong path:\n{}", wrong.join("\n"));
}

/// **A plain row's order reaches its book by its engine's plain door, any other row's by the door every order takes**
/// (`Engine::submit_order_owned_plain` against `Engine::submit_order_owned`). The two doors leave the same by law, so
/// no other test here tells them apart; a book is handed an order by a door of its own only when it is asked to answer
/// by return (`ExecutionClient::submit_born_plain` against `submit_born`), so every case runs once more on the fast
/// path of a core of a history core's shape (`Case::born`). The fast path's own lowering and the late judges' lane
/// («capped», «late», «ruled») hand a plain row to the plain door; a row that is not plain, and a plain one carrying a
/// fill's price («told», lowered on the told lane), take the door every order takes.
#[test]
fn a_plain_row_reaches_its_book_by_the_plain_door_and_any_other_by_the_door_every_order_takes() {
    // every case is judged before any is refused, so a failure names each order that came by the wrong door
    let mut wrong = Vec::new();
    for case in cases() {
        let ran = run_case(&Case { born: true, ..case }, false, false);
        let left = format!("{:?}", ran.left);
        let sent = ran.left.sent != "[]";
        assert!(
            (ran.alone, ran.journals) == (1, false)
                && case.sent.unwrap_or(sent) == sent
                && left.contains(case.shows),
            "{}: premise, the case runs on this core as on the others (the fast path, no journal, its order sent \
             where pinned, `{}` shown): {left}",
            case.name,
            case.shows
        );
        let plain = !NOT_PLAIN.contains(&case.name) && case.name != "told";
        if ran.born_plain != vec![plain; usize::from(sent)] {
            wrong.push(format!(
                "{}: the doors of the orders sent to be answered by return {:?}, the venue got {}",
                case.name, ran.born_plain, ran.left.sent
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "an order came by the wrong door (`true`: the plain one), or was not sent to be answered by return:\n{}",
        wrong.join("\n")
    );
}

/// **A plain order leaves with none of what the order before it wrote into the box that no plain writer writes.** The
/// plain writer (`vike_model::OrderRequestPlain::write`) leaves the margin mode, the trigger series, the account and
/// the delay label alone: the drain's request write stores them for every order, a plain one too. Two orders through
/// one box: an operator's, naming a margin mode and a trigger series, which the gate refuses (so its box stays the
/// core's spare one with the order in it), then the strategy's plain limit, written into that box: it reaches the
/// venue with neither. On a core with no journal (the plain door) and on a journaling one.
#[test]
fn a_plain_order_leaves_with_no_margin_mode_of_the_order_its_box_last_carried() {
    for journal in [false, true] {
        let dir = Scratch::reserved(&format!("drain-alone-box-margin-{journal}"));
        let heard: Heard = Arc::default();
        let mut c = core(&dir, journal, &case("box-margin", nothing, None, bid, None), &heard);
        notional_capped(&mut c);
        c.refresh_status();
        let named = (Some(vike_model::MarginMode::Cross), Some(vike_model::TriggerBy::Mark));
        let first = vike_model::OrderRequest {
            venue: VENUE,
            symbol: SYM.into(),
            side: 1,
            qty: 1.0,
            order_type: OrderType::Limit,
            price: Some(100.0),
            margin_mode: named.0,
            trigger_by: named.1,
            ..Default::default()
        };
        c.apply_intent(vike_model::OrderIntent::Submit(Box::new(first)), 5_000);
        assert_eq!(
            c.hot.spare_request.as_deref().map(|r| (r.margin_mode, r.trigger_by)),
            Some(named),
            "premise (journal {journal}): the refused order's box is the core's spare one, its terms in it: {:?}",
            c.cold.denied_orders
        );
        assert!(
            c.hot.engine.client.submissions.is_empty(),
            "premise (journal {journal}): the first order never left"
        );

        c.hot.engine.gate.limits.max_notional_per_order = None;
        c.drained_plain();
        drive(&mut c);

        assert_eq!(c.drained_plain(), 1, "journal {journal}: the second order took the PLAIN fork");
        let [sent] = c.hot.engine.client.submissions.as_slice() else {
            panic!(
                "journal {journal}: the second order alone left: {:?}",
                c.hot.engine.client.submissions
            )
        };
        assert_eq!(
            (sent.margin_mode, sent.trigger_by, sent.data_delay, sent.account.is_some()),
            (None, None, None, false),
            "journal {journal}: the plain order carries nothing of the order its box last carried: {sent:?}"
        );
    }
}

/// **A limit at no finite price lowered by the plain lowering takes the door every order takes**
/// (`Engine::submit_order_owned`, the plain writer's `Err`), which refuses it: nothing is sent, and the operator's
/// list holds the refusal the general lowering leaves for the same request. No verb buffers such a row plain
/// (`LiveBroker::place` asks a finite price) and the drain refuses its terms first, so the lowering is entered by
/// hand, as the fast path's own lowering enters it on a core with no journal: the request as the drain writes a plain
/// row's, its order named typed (`CoreHot::submit_names`).
#[test]
fn a_limit_at_no_finite_price_takes_the_door_every_order_takes() {
    let lowered = |plain: bool| {
        let dir = Scratch::reserved(&format!("drain-alone-not-finite-{plain}"));
        let heard: Heard = Arc::default();
        let mut c = core(&dir, false, &case("not-finite", nothing, None, bid, None), &heard);
        c.refresh_status();
        let symbol: vike_marketdata::Symbol = SYM.into();
        let req = Box::new(vike_model::OrderRequest {
            venue: VENUE,
            symbol,
            side: 1,
            qty: 1.0,
            order_type: OrderType::Limit,
            price: Some(f64::NAN),
            timestamp: 5_000,
            ..Default::default()
        });
        if plain {
            c.hot.submit_names = Some((VENUE, symbol));
            c.lower_submit_as::<true, false, true, false>(req, 5_000, EngineRoute::Mount(0));
        } else {
            c.lower_submit::<false, false>(req, 5_000, EngineRoute::Mount(0));
        }
        let refusal = the_listed_denial(&c).error.map(vike_errors::NestedError::written);
        (c.hot.engine.client.submissions.len(), vike_execution::testing::said(refusal.as_ref(), ""))
    };
    let (sent, said) = lowered(true);
    assert_eq!(sent, 0, "the venue was sent nothing");
    assert!(!said.is_empty(), "the refusal has words");
    assert_eq!(
        (sent, said),
        lowered(false),
        "the plain lowering leaves what the general one leaves"
    );
}

/// **A route the trading status kept clear is judged again after a status refresh**: the mount's first order leaves
/// (its route kept clear), the account halts, and its second order is refused under its id.
#[test]
fn a_kept_all_clear_is_judged_again_after_a_status_refresh() {
    let dir = Scratch::reserved("drain-alone-kept-clear");
    let heard: Heard = Arc::default();
    let calls: Calls = |b| place(b, SymbolId::OWN, "bid", 1, 1.0, 100.0);
    let mut c = core(&dir, false, &case("kept-clear", nothing, None, calls, None), &heard);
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
