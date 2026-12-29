#![cfg(feature = "trade")]
//! **What the daemon's reconcile client has been TOLD about the symbols the engine admitted**
//! (decisions 0173 and 0174), as the node can know it: the lease remembers every granted
//! `SymbolFacts` request (the daemon tells its reconcile client on each grant), says so on the
//! `ReconcileClient` it hands the reconcile manager, forgets all of it when the gatewayhub restarts
//! (a new daemon knows nothing), and can ask for them again.
//!
//! The list is what the core's restore step reads to decide whether the venue's silence about an
//! order on an admitted symbol means "gone": it may only claim what the daemon's client really
//! reads, so it is bounded as the client's own list is, and it never holds a refused symbol.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use vike_execution::MAX_EXTRA_SYMBOLS;
use vike_execution::recon::ReconcileClient;
use vike_gatewayhub_client::proto::{
    SymbolPropertiesRefusal, SymbolPropertiesRefusalCode, SymbolPropertiesWire, TradeDown, TradeUp,
};
use vike_gatewayhub_client::test_support::fake_trade_peer;

use fake_trade_peer::{Step, TradePeer, TradePeerConfig, default_script, open};
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(5);
/// The one symbol the default fake daemon grants facts for.
const SOL: &str = "SOLUSDT.P";

fn facts() -> SymbolPropertiesWire {
    vike_gatewayhub_client::test_support::fake_trade_peer::symbol_facts(1.0, None)
}

fn facts_asked(peer: &TradePeer) -> usize {
    peer.ups().iter().filter(|f| matches!(f, TradeUp::SymbolProperties { .. })).count()
}

/// A daemon that grants every `*.P` symbol and refuses everything else, and refuses ALL while
/// `refuse_all` is set.
fn grants_perps(refuse_all: Arc<AtomicBool>) -> TradePeerConfig {
    let base = default_script();
    TradePeerConfig::new().with_script(move |frame| match frame {
        TradeUp::SymbolProperties { rid, symbol, .. } => {
            vec![Step::Send(TradeDown::SymbolPropertiesReply {
                rid: *rid,
                properties: if !refuse_all.load(Ordering::SeqCst) && symbol.ends_with(".P") {
                    Ok(facts())
                } else {
                    Err(SymbolPropertiesRefusal {
                        code: SymbolPropertiesRefusalCode::NoInstrument,
                        reason: format!("binance: no instrument {symbol}"),
                        refusal_id: None,
                    })
                },
            })]
        }
        other => base(other),
    })
}

fn told(session: &vike_gatewayhub_client::trade::TradeLease) -> Option<Vec<String>> {
    session.recon_client().admitted_symbols()
}

#[test]
fn a_granted_commit_is_told_and_a_refused_one_is_not() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, _lane) = open(&peer, "tradehub-told-1");
    assert_eq!(
        told(&session),
        Some(Vec::new()),
        "a list, empty: a claim of nothing, not an absence"
    );
    assert!(!session.has_told(SOL));

    assert!(session.admit_symbol(SOL).is_ok());
    assert!(session.admit_symbol("NOPE").is_err());

    assert_eq!(told(&session), Some(vec![SOL.to_string()]));
    assert!(session.has_told(SOL));
    assert!(!session.has_told("NOPE"), "a refusal tells the daemon's client nothing");
    // A repeat is not a second slot.
    assert!(session.admit_symbol(SOL).is_ok());
    assert_eq!(told(&session), Some(vec![SOL.to_string()]));
}

/// **The claim follows the daemon client's reading, whatever the lease told it.** okx's reconcile client
/// reads each instrument it was told (with that instrument's own contract size), so its lease mirrors
/// the list. dukascopy is an `Admits` venue whose daemon has no reconcile client to read it: a mirrored
/// claim there would let the restore planner retire a resting order on an admitted symbol as "gone", so
/// it answers `Some([])` however much it was told. The planner's HOLD on `Some([])` is
/// `vike-tradehub-core`'s `reconcile_admitted_scope`.
#[test]
fn only_a_venue_whose_client_reads_the_told_symbols_claims_them() {
    for (venue, claim) in [("okx", Some(vec![SOL.to_string()])), ("dukascopy", Some(Vec::new()))] {
        let mut config = TradePeerConfig::new();
        config.features.push(vike_gatewayhub_client::proto::trade_venue_feature(venue));
        config.route_key =
            vike_model::accounts::account_keys::AccountRef::from_word(venue).expect("a key");
        let peer = TradePeer::start(config);
        let (events, _lane) = fake_trade_peer::lane();
        let account = vike_gatewayhub_client::trade::TradeAccount {
            route_key: vike_model::accounts::account_keys::AccountRef::from_word(venue)
                .expect("a key"),
            ..fake_trade_peer::account(&format!("tradehub-told-{venue}"))
        };
        let session =
            vike_gatewayhub_client::trade::TradeLeaseBuilder::new(peer.link(), account, events)
                .with_timings(fake_trade_peer::fast_trade_timings())
                .open()
                .expect("the fake peer opens the lease");
        assert!(session.admit_symbol(SOL).is_ok());
        assert!(session.has_told(SOL), "{venue}: the lease did tell the daemon");
        assert_eq!(told(&session), claim, "{venue}");
    }
}

/// **The kind claim is the venue's, not the lease's** (the kind twin of the symbol claim above): the
/// lease cannot ask the daemon's client whether its open-order read lists trigger orders, so a venue
/// claims it only from `RECONCILE_LISTS_TRIGGER_ORDERS`. binance's perp lane appends `openAlgoOrders` and
/// okx's client reads `orders-algo-pending` (its fired stop's fill is named by `orders-algo-history`) and
/// bybit's `order/realtime` lists its conditional stop and deribit's `get_open_orders_by_instrument`
/// (`type: "all"`) lists its `untriggered` one (all proven by the bridge conformance harness), so all of
/// them claim.
#[test]
fn only_a_venue_whose_client_lists_trigger_orders_claims_them() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, _lane) = open(&peer, "tradehub-kind-binance");
    assert!(session.recon_client().lists_trigger_orders(), "binance lists its algo stops");

    for (venue, claims) in [("okx", true), ("bybit", true), ("deribit", true)] {
        let mut config = TradePeerConfig::new();
        config.features.push(vike_gatewayhub_client::proto::trade_venue_feature(venue));
        config.route_key =
            vike_model::accounts::account_keys::AccountRef::from_word(venue).expect("a key");
        let peer = TradePeer::start(config);
        let (events, _lane) = fake_trade_peer::lane();
        let account = vike_gatewayhub_client::trade::TradeAccount {
            route_key: vike_model::accounts::account_keys::AccountRef::from_word(venue)
                .expect("a key"),
            ..fake_trade_peer::account(&format!("tradehub-kind-{venue}"))
        };
        let session =
            vike_gatewayhub_client::trade::TradeLeaseBuilder::new(peer.link(), account, events)
                .with_timings(fake_trade_peer::fast_trade_timings())
                .open()
                .expect("the fake peer opens the lease");
        assert_eq!(
            session.recon_client().lists_trigger_orders(),
            claims,
            "{venue}: the claim is RECONCILE_LISTS_TRIGGER_ORDERS' answer, whatever the lease told"
        );
    }
}

/// **hyperliquid's daemon client reads every coin of the address, so the lease claims what it told**
/// (its reports span the account: a restored order on an admitted coin is judged by the report, not
/// held for ever beside a gone order). The coin keeps its case.
#[test]
fn hyperliquids_account_wide_client_claims_the_coins_it_was_told() {
    let base = default_script();
    let mut config = TradePeerConfig::new().with_script(move |frame| match frame {
        TradeUp::SymbolProperties { rid, .. } => {
            vec![Step::Send(TradeDown::SymbolPropertiesReply {
                rid: *rid,
                properties: Ok(facts()),
            })]
        }
        other => base(other),
    });
    config.features.push(vike_gatewayhub_client::proto::trade_venue_feature("hyperliquid"));
    config.route_key =
        vike_model::accounts::account_keys::AccountRef::from_word("hyperliquid").expect("a key");
    let peer = TradePeer::start(config);
    let (events, _lane) = fake_trade_peer::lane();
    let account = vike_gatewayhub_client::trade::TradeAccount {
        route_key: vike_model::accounts::account_keys::AccountRef::from_word("hyperliquid")
            .expect("a key"),
        ..fake_trade_peer::account("tradehub-told-hl")
    };
    let session =
        vike_gatewayhub_client::trade::TradeLeaseBuilder::new(peer.link(), account, events)
            .with_timings(fake_trade_peer::fast_trade_timings())
            .open()
            .expect("the fake peer opens the lease");
    assert_eq!(told(&session), Some(Vec::new()), "nothing told yet: a claim of nothing");
    assert!(session.admit_symbol("kPEPE").is_ok());
    assert_eq!(told(&session), Some(vec!["kPEPE".to_string()]), "case kept, and claimed");
}

/// **A LOOK is never claimed as read.** A Preview, the Telegram look and an order the door then
/// refuses all read a symbol's facts without admitting it (`symbol_facts`, a probe: the daemon tells
/// its reconcile client nothing), so the lease must not list the symbol: the core would otherwise
/// read the venue's silence about an order on it as "gone" and retire it. Nor does a restart owe it.
#[test]
fn a_previewed_symbol_is_not_told_and_a_restart_does_not_owe_it() {
    let peer = TradePeer::start(grants_perps(Arc::new(AtomicBool::new(false))));
    let (session, _lane) = open(&peer, "tradehub-told-preview");
    assert!(session.symbol_facts("ETHUSDT.P").is_ok(), "the look is answered");
    assert_eq!(told(&session), Some(Vec::new()));
    assert!(!session.has_told("ETHUSDT.P"));

    assert!(session.admit_symbol(SOL).is_ok());
    peer.restart();
    assert!(wait_until(WAIT, || told(&session) == Some(Vec::new())));
    assert!(session.retell_symbols().is_empty());
    assert_eq!(told(&session), Some(vec![SOL.to_string()]), "only the committed symbol is retold");
    let asked_after_restart: Vec<String> = peer
        .ups()
        .iter()
        .filter_map(|f| match f {
            TradeUp::SymbolProperties { symbol, probe: false, .. } => Some(symbol.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(asked_after_restart, [SOL, SOL], "ETHUSDT.P was only ever a look");
}
/// The daemon's reconcile client keeps at most `MAX_EXTRA_SYMBOLS`, ignoring the rest; a claim of a
/// seventeenth would be a symbol it does not read.
#[test]
fn the_list_is_bounded_as_the_daemons_own_is() {
    let peer = TradePeer::start(grants_perps(Arc::new(AtomicBool::new(false))));
    let (session, _lane) = open(&peer, "tradehub-told-cap");
    for i in 0..=MAX_EXTRA_SYMBOLS {
        assert!(session.admit_symbol(&format!("S{i}USDT.P")).is_ok());
    }
    let held = told(&session).expect("a list");
    assert_eq!(held.len(), MAX_EXTRA_SYMBOLS);
    assert!(!held.contains(&format!("S{MAX_EXTRA_SYMBOLS}USDT.P")), "the 17th is not claimed");
}

/// A gatewayhub restart is a new daemon: its reconcile client was told nothing, so the lease claims
/// nothing, remembers what it had told the old one, and `retell_symbols` tells the new one.
#[test]
fn a_gatewayhub_restart_forgets_the_claim_and_retell_restores_it() {
    let peer = TradePeer::start(grants_perps(Arc::new(AtomicBool::new(false))));
    let (session, _lane) = open(&peer, "tradehub-told-restart");
    assert!(session.admit_symbol(SOL).is_ok());
    assert!(session.admit_symbol("ETHUSDT.P").is_ok());
    assert_eq!(facts_asked(&peer), 2);

    peer.restart();
    assert!(
        wait_until(WAIT, || told(&session) == Some(Vec::new())),
        "the new daemon has been told nothing: {:?}",
        told(&session)
    );
    assert!(!session.has_told(SOL));

    assert_eq!(session.retell_symbols(), Vec::<(String, String)>::new(), "nothing refused");
    assert_eq!(told(&session), Some(vec![SOL.to_string(), "ETHUSDT.P".to_string()]));
    assert_eq!(facts_asked(&peer), 4, "one request per symbol, to the NEW daemon");
    // Nothing is owed any more: a second retell sends nothing.
    assert!(session.retell_symbols().is_empty());
    assert_eq!(facts_asked(&peer), 4);
}

/// A symbol the new daemon refuses stays owed and is NAMED with the daemon's reason; the claim does
/// not include it; a later retell, once the daemon answers, tells it.
#[test]
fn a_symbol_the_new_daemon_refuses_is_named_stays_unclaimed_and_is_retold_later() {
    let refuse = Arc::new(AtomicBool::new(false));
    let peer = TradePeer::start(grants_perps(Arc::clone(&refuse)));
    let (session, _lane) = open(&peer, "tradehub-told-refused");
    assert!(session.admit_symbol(SOL).is_ok());

    peer.restart();
    assert!(wait_until(WAIT, || told(&session) == Some(Vec::new())));
    refuse.store(true, Ordering::SeqCst);
    let failed = session.retell_symbols();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].0, SOL);
    assert!(failed[0].1.contains("no instrument"), "the daemon's own reason: {failed:?}");
    assert_eq!(told(&session), Some(Vec::new()), "not claimed");

    refuse.store(false, Ordering::SeqCst);
    assert!(session.retell_symbols().is_empty());
    assert_eq!(told(&session), Some(vec![SOL.to_string()]));
}

/// Two restarts in a row, the second before anything was retold, still owe the symbols of the first.
#[test]
fn what_is_owed_survives_a_second_restart() {
    let peer = TradePeer::start(grants_perps(Arc::new(AtomicBool::new(false))));
    let (session, _lane) = open(&peer, "tradehub-told-twice");
    assert!(session.admit_symbol(SOL).is_ok());

    peer.restart();
    assert!(wait_until(WAIT, || told(&session) == Some(Vec::new())));
    peer.restart();
    std::thread::sleep(Duration::from_millis(300));

    assert!(session.retell_symbols().is_empty());
    assert_eq!(told(&session), Some(vec![SOL.to_string()]));
}

/// **A silent daemon costs the caller's bound, not `request_reply`** (the tradehub's boot re-admission):
/// the look and the commit both come back `Unavailable` once the bound passes, and the daemon is never
/// recorded as told.
#[test]
fn a_facts_request_gives_up_at_the_callers_bound() {
    let base = default_script();
    let peer = TradePeer::start(TradePeerConfig::new().with_script(move |frame| match frame {
        TradeUp::SymbolProperties { .. } => Vec::new(),
        other => base(other),
    }));
    let (session, _lane) = open(&peer, "tradehub-told-silent");
    let bound = Duration::from_millis(150);
    let started = std::time::Instant::now();
    let look = session.symbol_facts_within(SOL, bound).expect_err("nobody answers");
    let commit = session.admit_symbol_within(SOL, bound).expect_err("nobody answers");
    assert!(matches!(
        look,
        vike_gatewayhub_client::trade::SymbolPropertiesRequestError::Unavailable(_)
    ));
    assert!(matches!(
        commit,
        vike_gatewayhub_client::trade::SymbolPropertiesRequestError::Unavailable(_)
    ));
    assert!(started.elapsed() < Duration::from_secs(3), "the bound, not request_reply");
    assert!(!session.has_told(SOL), "an unanswered commit tells nothing");
}

/// **The leverage the daemon confirmed rides the COMMIT's reply and nothing else's** (decision 0182's
/// per-symbol twin): a look never carries one, a commit against a daemon that made the venue hold the
/// account's figure hands it to the node (`admit_symbol_confirmed`), the plain `admit_symbol` still just
/// admits, and a daemon that predates the field (no key on the wire) confirms nothing: `None`, the symbol
/// stays at the engine's rate exactly as before.
#[test]
fn a_commit_hands_the_node_the_leverage_the_daemon_confirmed_and_a_look_never_does() {
    let base = default_script();
    let confirming = TradePeerConfig::new().with_script(move |frame| match frame {
        TradeUp::SymbolProperties { rid, probe, .. } => {
            vec![Step::Send(TradeDown::SymbolPropertiesReply {
                rid: *rid,
                properties: Ok(SymbolPropertiesWire {
                    leverage: (!probe).then_some(10.0),
                    ..facts()
                }),
            })]
        }
        other => base(other),
    });
    let peer = TradePeer::start(confirming);
    let (session, _lane) = open(&peer, "tradehub-told-leverage");

    assert_eq!(
        session.symbol_facts(SOL).expect("a look").leverage,
        None,
        "a look confirms nothing"
    );
    assert_eq!(session.admit_symbol_confirmed(SOL).ok(), Some(Some(10.0)));
    assert_eq!(
        session.admit_symbol_confirmed_within(SOL, WAIT).ok(),
        Some(Some(10.0)),
        "the bounded twin answers the same"
    );
    assert!(session.admit_symbol(SOL).is_ok(), "the verb that ignores the figure still admits");
    assert!(session.has_told(SOL));

    // A daemon that predates the field answers a commit with no figure at all.
    let old = TradePeer::start(TradePeerConfig::new());
    let (session, _lane) = open(&old, "tradehub-told-leverage-old");
    assert_eq!(session.admit_symbol_confirmed(SOL).ok(), Some(None));
}

/// **A session says it converts a quote currency only once the node tells it to** (decision 0183, phase 1):
/// every facts request carries `quoted`, look and commit alike (a daemon that refused the commit of a
/// symbol it answered the look of would leave its reconcile client untold), and it is off until
/// `convert_quotes(true)` and off again after `convert_quotes(false)`.
#[test]
fn a_session_asks_quoted_only_after_it_says_it_converts() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, _lane) = open(&peer, "tradehub-told-quoted");
    session.symbol_facts(SOL).expect("a look");
    session.convert_quotes(true);
    session.symbol_facts(SOL).expect("a look");
    session.admit_symbol(SOL).expect("a commit");
    session.convert_quotes(false);
    session.symbol_facts(SOL).expect("a look");
    let asked: Vec<(bool, bool)> = peer
        .ups()
        .iter()
        .filter_map(|f| match f {
            TradeUp::SymbolProperties { probe, quoted, .. } => Some((*probe, *quoted)),
            _ => None,
        })
        .collect();
    assert_eq!(asked, [(true, false), (true, true), (false, true), (true, false)]);
}

/// **A balance that counts only what its client was told is not asked for while the client is owed symbols**
/// (review 2, MEDIUM-4): ibkr's figure is the cash of the mounted contract's currency, and the daemon withholds it
/// itself once its reconcile client was told the engine holds a stock in another currency. A NEW daemon (a
/// gatewayhub restart) knows nothing until the node tells it again, and a symbol it refuses stays untold: in that
/// window the daemon would hand over the figure of an engine it cannot see, to be adopted into a ledger that
/// holds the foreign stock. So the node reports "no balance" without asking while symbols are OWED, asks as ever
/// once they are told, and does this for no venue whose balance is not one currency's cash.
#[test]
fn a_one_currency_cash_balance_is_not_asked_while_symbols_are_owed() {
    use std::sync::atomic::AtomicUsize;
    use vike_gatewayhub_client::proto::{ReconcileKind, ReconcilePayload};

    let refuse = Arc::new(AtomicBool::new(false));
    let balance_asks = Arc::new(AtomicUsize::new(0));
    let session_for = |venue: &'static str, client: &str| {
        let (refuse, asks) = (Arc::clone(&refuse), Arc::clone(&balance_asks));
        let base = default_script();
        let mut config = TradePeerConfig::new().with_script(move |frame| match frame {
            TradeUp::SymbolProperties { rid, symbol, .. } => {
                vec![Step::Send(TradeDown::SymbolPropertiesReply {
                    rid: *rid,
                    properties: if refuse.load(Ordering::SeqCst) {
                        Err(SymbolPropertiesRefusal {
                            code: SymbolPropertiesRefusalCode::NoInstrument,
                            reason: format!("{venue}: no instrument {symbol}"),
                            refusal_id: None,
                        })
                    } else {
                        Ok(facts())
                    },
                })]
            }
            TradeUp::Reconcile { rid, kind: ReconcileKind::Balance } => {
                asks.fetch_add(1, Ordering::SeqCst);
                vec![Step::Send(TradeDown::ReconcileReply {
                    rid: *rid,
                    page: 0,
                    more: false,
                    payload: ReconcilePayload::Balance(Some(25_000.0)),
                    read: None,
                })]
            }
            other => base(other),
        });
        config.features.push(vike_gatewayhub_client::proto::trade_venue_feature(venue));
        config.route_key =
            vike_model::accounts::account_keys::AccountRef::from_word(venue).expect("a key");
        let peer = TradePeer::start(config);
        let (events, lane) = fake_trade_peer::lane();
        let account = vike_gatewayhub_client::trade::TradeAccount {
            route_key: vike_model::accounts::account_keys::AccountRef::from_word(venue)
                .expect("a key"),
            ..fake_trade_peer::account(client)
        };
        let session =
            vike_gatewayhub_client::trade::TradeLeaseBuilder::new(peer.link(), account, events)
                .with_timings(fake_trade_peer::fast_trade_timings())
                .open()
                .expect("the fake peer opens the lease");
        (session, peer, lane)
    };

    for (venue, withheld_while_owed) in [("ibkr", true), ("bybit", false)] {
        let (session, peer, _lane) = session_for(venue, &format!("tradehub-told-cash-{venue}"));
        balance_asks.store(0, Ordering::SeqCst);
        let client = session.recon_client();
        assert_eq!(client.fetch_balance(), Ok(Some(25_000.0)), "{venue}: nothing owed, asked");

        assert!(session.admit_symbol("AAPL.SMART.USD").is_ok());
        peer.restart();
        assert!(wait_until(WAIT, || told(&session) == Some(Vec::new())));
        let before = balance_asks.load(Ordering::SeqCst);
        let got = client.fetch_balance();
        let asked = balance_asks.load(Ordering::SeqCst) - before;
        if withheld_while_owed {
            assert_eq!(
                (got, asked),
                (Ok(None), 0),
                "{venue}: owed a symbol: not reported, not asked"
            );
        } else {
            assert_eq!(
                (got, asked),
                (Ok(Some(25_000.0)), 1),
                "{venue}: a wallet balance is untouched"
            );
        }

        // a symbol the new daemon refuses stays owed...
        refuse.store(true, Ordering::SeqCst);
        assert_eq!(session.retell_symbols().len(), 1);
        let before = balance_asks.load(Ordering::SeqCst);
        let got = client.fetch_balance();
        let asked = balance_asks.load(Ordering::SeqCst) - before;
        assert_eq!(
            (got.is_ok_and(|b| b.is_none()), asked == 0),
            (withheld_while_owed, withheld_while_owed),
            "{venue}: still owed after a refusal"
        );
        // ...and once it is told, the figure is asked for again
        refuse.store(false, Ordering::SeqCst);
        assert!(session.retell_symbols().is_empty());
        assert_eq!(client.fetch_balance(), Ok(Some(25_000.0)), "{venue}: told, asked");
        refuse.store(false, Ordering::SeqCst);
    }
}

// ---- The daemon names the symbols its client read (`gateway_trade_reconcile_read`) ------------------------

/// What a list-kind reply says the daemon's client read: `None` is a daemon that names nothing.
type Named = Arc<std::sync::Mutex<Option<Vec<String>>>>;

fn order_row(order_client_id: &str) -> vike_model::OrderStatusReport {
    vike_model::OrderStatusReport {
        venue: vike_model::Venue::Binance,
        symbol: SOL.into(),
        venue_order_id: "v1".into(),
        order_client_id: Some(vike_order_sessions::test_support::key(order_client_id)),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: vike_model::OrderStatus::Accepted,
        timestamp: 1,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

/// A daemon that grants every `*.P` symbol, answers an order fetch with `named` on page 0 (one row per
/// page, `pages` pages) and a balance fetch with `scalar_named`, which a scalar reply must not honour.
fn naming_daemon(named: &Named, pages: u32, scalar_named: Option<Vec<String>>) -> TradePeerConfig {
    use vike_gatewayhub_client::proto::{ReconcileKind, ReconcilePayload};
    let (base, named) = (default_script(), Arc::clone(named));
    TradePeerConfig::new().with_script(move |frame| match frame {
        TradeUp::SymbolProperties { rid, symbol, .. } => {
            vec![Step::Send(TradeDown::SymbolPropertiesReply {
                rid: *rid,
                properties: if symbol.ends_with(".P") {
                    Ok(facts())
                } else {
                    Err(SymbolPropertiesRefusal {
                        code: SymbolPropertiesRefusalCode::NoInstrument,
                        reason: format!("binance: no instrument {symbol}"),
                        refusal_id: None,
                    })
                },
            })]
        }
        TradeUp::Reconcile { rid, kind: ReconcileKind::Orders { .. } } => (0..pages)
            .map(|page| {
                Step::Send(TradeDown::ReconcileReply {
                    rid: *rid,
                    page,
                    more: page + 1 < pages,
                    payload: ReconcilePayload::Orders(vec![order_row(&format!("c{page}"))]),
                    read: (page == 0).then(|| named.lock().unwrap().clone()).flatten(),
                })
            })
            .collect(),
        TradeUp::Reconcile { rid, kind: ReconcileKind::Balance } => {
            vec![Step::Send(TradeDown::ReconcileReply {
                rid: *rid,
                page: 0,
                more: false,
                payload: ReconcilePayload::Balance(Some(1.0)),
                read: scalar_named.clone(),
            })]
        }
        other => base(other),
    })
}

fn name(named: &Named, read: Option<&[&str]>) {
    *named.lock().unwrap() = read.map(|r| r.iter().map(|s| (*s).to_string()).collect());
}

const ETH: &str = "ETHUSDT.P";

/// **The lease claims what it told AND the daemon says its client read.** Two commits can be told to a node
/// that the daemon's client never took (the last slot raced, or the adapter was restarted inside one daemon
/// session so its new client was told nothing): the mirror alone would claim a symbol nobody reads, and the
/// restore would retire a resting order on it as gone. The daemon's word narrows the claim, matches without
/// case (the daemon upper-cases what it keeps, the lease keeps the engine's spelling), never widens it, and a
/// reply that names nothing leaves the mirror alone.
#[test]
fn a_daemon_that_names_what_its_client_read_narrows_the_claim() {
    let named: Named = Arc::default();
    let peer = TradePeer::start(naming_daemon(&named, 1, None));
    let (session, _lane) = open(&peer, "tradehub-named-narrow");
    assert!(session.admit_symbol(SOL).is_ok() && session.admit_symbol(ETH).is_ok());
    assert_eq!(
        told(&session),
        Some(vec![SOL.to_string(), ETH.to_string()]),
        "the mirror, before any word"
    );

    let recon = session.recon_client();
    name(&named, Some(&["SOLUSDT.P"]));
    assert_eq!(recon.fetch_order_status_reports(0).map(|r| r.len()), Ok(1));
    assert_eq!(
        told(&session),
        Some(vec![SOL.to_string()]),
        "the daemon's client does not read ETH"
    );
    assert!(session.has_told(ETH), "the lease did tell it: only the CLAIM is narrowed");

    name(&named, Some(&["solusdt.p", "ethusdt.p", "BTCUSDT.P"]));
    recon.fetch_order_status_reports(0).expect("an answer");
    assert_eq!(
        told(&session),
        Some(vec![SOL.to_string(), ETH.to_string()]),
        "matched without case, in the lease's spelling; a symbol it never told (BTC) is never claimed"
    );

    name(&named, Some(&[]));
    recon.fetch_order_status_reports(0).expect("an answer");
    assert_eq!(told(&session), Some(Vec::new()), "a daemon that reads nothing: a claim of nothing");

    name(&named, None);
    recon.fetch_order_status_reports(0).expect("an answer");
    assert_eq!(
        told(&session),
        Some(vec![SOL.to_string(), ETH.to_string()]),
        "a reply that names nothing is the mirror's claim again"
    );
}

/// **Only a daemon that advertises `gateway_trade_reconcile_read` is believed**, and only a LIST reply carries the word.
#[test]
fn the_word_is_believed_only_from_a_daemon_that_advertises_it_and_only_on_a_list_reply() {
    use vike_gatewayhub_client::proto::FEATURE_GATEWAY_TRADE_RECONCILE_READ;

    let named: Named = Arc::default();
    name(&named, Some(&["SOLUSDT.P"]));
    let mut old = naming_daemon(&named, 1, None);
    old.features.retain(|f| f != FEATURE_GATEWAY_TRADE_RECONCILE_READ);
    let peer = TradePeer::start(old);
    let (session, _lane) = open(&peer, "tradehub-named-old");
    assert!(session.admit_symbol(SOL).is_ok() && session.admit_symbol(ETH).is_ok());
    session.recon_client().fetch_order_status_reports(0).expect("an answer");
    assert_eq!(
        told(&session),
        Some(vec![SOL.to_string(), ETH.to_string()]),
        "a daemon that does not advertise the word is not believed about it"
    );

    // A scalar reply that carries the key (a daemon bug) changes nothing.
    let named: Named = Arc::default();
    let peer = TradePeer::start(naming_daemon(&named, 1, Some(Vec::new())));
    let (session, _lane) = open(&peer, "tradehub-named-scalar");
    assert!(session.admit_symbol(SOL).is_ok());
    assert_eq!(session.recon_client().fetch_balance(), Ok(Some(1.0)));
    assert_eq!(told(&session), Some(vec![SOL.to_string()]), "a balance names nothing");
}

/// **The word rides page 0 of a paged answer**, and the pages still concatenate.
#[test]
fn the_word_on_page_zero_of_a_paged_answer_is_taken_for_the_whole_answer() {
    let named: Named = Arc::default();
    name(&named, Some(&["SOLUSDT.P"]));
    let peer = TradePeer::start(naming_daemon(&named, 3, None));
    let (session, _lane) = open(&peer, "tradehub-named-pages");
    assert!(session.admit_symbol(SOL).is_ok() && session.admit_symbol(ETH).is_ok());
    assert_eq!(session.recon_client().fetch_order_status_reports(0).map(|r| r.len()), Ok(3));
    assert_eq!(told(&session), Some(vec![SOL.to_string()]));
}

/// **A new daemon has named nothing yet.** What the old one said about its client is no word of the new
/// one's: a stale narrowed list would leave a symbol the new daemon is retold out of the claim for ever.
#[test]
fn what_the_old_daemon_named_is_forgotten_with_the_old_daemon() {
    let named: Named = Arc::default();
    name(&named, Some(&["SOLUSDT.P"]));
    let peer = TradePeer::start(naming_daemon(&named, 1, None));
    let (session, _lane) = open(&peer, "tradehub-named-restart");
    assert!(session.admit_symbol(SOL).is_ok() && session.admit_symbol(ETH).is_ok());
    session.recon_client().fetch_order_status_reports(0).expect("an answer");
    assert_eq!(told(&session), Some(vec![SOL.to_string()]));

    peer.restart();
    assert!(wait_until(WAIT, || told(&session) == Some(Vec::new())));
    assert!(session.retell_symbols().is_empty());
    assert_eq!(
        told(&session),
        Some(vec![SOL.to_string(), ETH.to_string()]),
        "both retold, and the old daemon's narrowing is gone"
    );
}

/// A venue outside `RECONCILE_READS_ADMITTED` claims nothing whatever a daemon names.
#[test]
fn the_word_never_widens_a_venue_that_claims_nothing() {
    let named: Named = Arc::default();
    name(&named, Some(&["SOLUSDT.P"]));
    let mut config = naming_daemon(&named, 1, None);
    config.features.push(vike_gatewayhub_client::proto::trade_venue_feature("dukascopy"));
    config.route_key =
        vike_model::accounts::account_keys::AccountRef::from_word("dukascopy").expect("a key");
    let peer = TradePeer::start(config);
    let (events, _lane) = fake_trade_peer::lane();
    let account = vike_gatewayhub_client::trade::TradeAccount {
        route_key: vike_model::accounts::account_keys::AccountRef::from_word("dukascopy")
            .expect("a key"),
        ..fake_trade_peer::account("tradehub-named-duka")
    };
    let session =
        vike_gatewayhub_client::trade::TradeLeaseBuilder::new(peer.link(), account, events)
            .with_timings(fake_trade_peer::fast_trade_timings())
            .open()
            .expect("the fake peer opens the lease");
    assert!(session.admit_symbol(SOL).is_ok());
    session.recon_client().fetch_order_status_reports(0).expect("an answer");
    assert_eq!(told(&session), Some(Vec::new()));
}
