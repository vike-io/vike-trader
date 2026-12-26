//! The one-shot questions a lease asks the lane: symbol facts and venue reads, and their bounds.

use super::*;

/// `SymbolFacts` over the real lease path: the lane's answer comes back as `SymbolPropertiesReply` with the
/// request's `rid`, for the lease's own venue, with no adapter started; a refusal keeps its words.
#[test]
fn a_symbol_facts_request_is_answered_by_the_lane_for_the_leases_venue() {
    let facts = SymbolPropertiesWire {
        properties: SymbolProperties { tick_size: 0.1, step_size: 0.001, ..Default::default() },
        ..SymbolPropertiesWire::default()
    };
    let lane = TradeLaneScript::new(&["binance"])
        .with_symbol_facts("SOLUSDT.P", Ok(facts.clone()))
        .with_symbol_facts(
            "NOPE",
            Err(SymbolPropertiesRefusal {
                code: SymbolPropertiesRefusalCode::NoInstrument,
                reason: "binance: no instrument NOPE in the venue's list".to_string(),
                refusal_id: None,
            }),
        );
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let ask = |rid, symbol: &str| {
        assert_eq!(
            lease.handle(TradeUp::SymbolProperties {
                rid,
                symbol: symbol.to_string(),
                probe: true,
                quoted: false,
                forget: false,
                modes: false
            }),
            TradeLeaseHoldFlow::Continue
        );
        match expect_frame(&lease) {
            TradeDown::SymbolPropertiesReply { rid: echoed, properties: facts } => {
                assert_eq!(echoed, rid);
                facts
            }
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(ask(11, "SOLUSDT.P"), Ok(facts));
    assert_eq!(
        ask(12, "NOPE"),
        Err(SymbolPropertiesRefusal {
            code: SymbolPropertiesRefusalCode::NoInstrument,
            reason: "binance: no instrument NOPE in the venue's list".to_string(),
            refusal_id: None,
        })
    );
    let asked: Vec<_> = lane
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            TradeCall::SymbolFacts { account, symbol, .. } => {
                Some((account.venue.word().to_string(), symbol))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [
            ("binance".to_string(), "SOLUSDT.P".to_string()),
            ("binance".to_string(), "NOPE".to_string())
        ]
    );
}

/// The reads a `VenueRead` frame is answered with, on one lease: each ask and the frame it earns.
fn venue_read_asker(
    lease: &Arc<TradeLeaseHold>,
) -> impl Fn(u64, VenueReadKind) -> Result<VenueRead, String> {
    let lease = Arc::clone(lease);
    move |rid, kind| {
        assert_eq!(lease.handle(TradeUp::VenueRead { rid, kind }), TradeLeaseHoldFlow::Continue);
        match expect_frame(&lease) {
            TradeDown::VenueReadReply { rid: echoed, answer, .. } => {
                assert_eq!(echoed, rid);
                answer
            }
            other => panic!("{other:?}"),
        }
    }
}

fn pusd(balance: f64) -> VenueRead {
    VenueRead::Balance(VenueReadBalance {
        asset: "pUSD".into(),
        balance,
        allowances: Vec::new(),
        other_assets: Vec::new(),
    })
}

/// **An operator's venue read over the real lease path**: the lane's answer comes back as `VenueReadReply`
/// with the request's `rid`, for the lease's own account, with NO adapter started; a read the lane has no
/// answer for says `not offered by <venue>` in the one sentence the model spells.
#[test]
fn a_venue_read_is_answered_by_the_lane_for_the_leases_account_with_no_adapter_started() {
    let lane = TradeLaneScript::new(&["binance"]).with_venue_read(
        "binance",
        VenueReadKind::Balance,
        Ok(pusd(20.0)),
    );
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let ask = venue_read_asker(&lease);
    assert_eq!(ask(21, VenueReadKind::Balance), Ok(pusd(20.0)));
    assert_eq!(
        ask(22, VenueReadKind::OpenOrders),
        Err(vike_model::not_offered_words("binance", VenueReadKind::OpenOrders))
    );
    let asked: Vec<_> = lane
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            TradeCall::VenueRead { account, tier, kind } => {
                Some((account.venue.word().to_string(), tier, kind))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [
            ("binance".to_string(), AccountTier::Demo, VenueReadKind::Balance),
            ("binance".to_string(), AccountTier::Demo, VenueReadKind::OpenOrders)
        ]
    );
    assert_eq!(lane.starts(), 0, "a read starts no adapter");
}

/// **A bridge's refusal of a read crosses with its id** (W3): the answer is the BARE text and the id rides in
/// `refusal_id`, so the node shows it once; free text (the trait default's `not offered`) carries none.
#[test]
fn a_venue_reads_refusal_keeps_its_bridge_id_beside_the_bare_text() {
    let refused = vike_utility::errors::CarriedRefusal::new(
        Some("binance.venue_read.no_key_pair".into()),
        "binance: the account has no key pair".into(),
    );
    let lane = TradeLaneScript::new(&["binance"]).with_venue_read(
        "binance",
        VenueReadKind::Balance,
        Err(refused),
    );
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let frame = |rid, kind| {
        assert_eq!(lease.handle(TradeUp::VenueRead { rid, kind }), TradeLeaseHoldFlow::Continue);
        match expect_frame(&lease) {
            TradeDown::VenueReadReply { rid: echoed, answer, refusal_id } => {
                assert_eq!(echoed, rid);
                (answer, refusal_id)
            }
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        frame(31, VenueReadKind::Balance),
        (
            Err("binance: the account has no key pair".to_string()),
            Some("binance.venue_read.no_key_pair".to_string())
        )
    );
    assert_eq!(
        frame(32, VenueReadKind::OpenOrders),
        (Err(vike_model::not_offered_words("binance", VenueReadKind::OpenOrders)), None)
    );
}

/// **A loop of reads cannot hammer a venue**: while one read of a venue runs, another read of it is
/// refused in words without reaching the lane; the same read of the same account is held for a gap after
/// it was admitted; and the reads that were admitted are the only ones the lane saw.
#[test]
fn reads_are_bounded_one_in_flight_per_venue_and_a_gap_per_read() {
    let lane = TradeLaneScript::new(&["binance"])
        .with_venue_read("binance", VenueReadKind::Balance, Ok(pusd(1.0)))
        .with_venue_read(
            "binance",
            VenueReadKind::OpenOrders,
            Ok(VenueRead::OpenOrders { orders: Vec::new(), truncated: false }),
        )
        .with_venue_read_delay(Duration::from_millis(200));
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    // Two reads back to back: the first holds the venue's slot for the lane's 200 ms.
    assert_eq!(
        lease.handle(TradeUp::VenueRead { rid: 1, kind: VenueReadKind::Balance }),
        TradeLeaseHoldFlow::Continue
    );
    assert_eq!(
        lease.handle(TradeUp::VenueRead { rid: 2, kind: VenueReadKind::OpenOrders }),
        TradeLeaseHoldFlow::Continue
    );
    let (mut busy, mut answered) = (None, None);
    for _ in 0..2 {
        match expect_frame(&lease) {
            TradeDown::VenueReadReply { rid: 2, answer, .. } => busy = Some(answer),
            TradeDown::VenueReadReply { rid: 1, answer, .. } => answered = Some(answer),
            other => panic!("{other:?}"),
        }
    }
    let busy = busy.expect("rid 2 was answered").expect_err("the venue's slot was taken");
    assert!(busy.contains("another read of this venue is under way"), "{busy}");
    assert_eq!(answered.expect("rid 1 was answered"), Ok(pusd(1.0)));

    // The same read again at once: inside the gap.
    let ask = venue_read_asker(&lease);
    let held = ask(3, VenueReadKind::Balance).expect_err("held for the gap");
    assert!(held.contains("was read a moment ago"), "{held}");

    let reached: Vec<_> = lane
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            TradeCall::VenueRead { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(reached, [VenueReadKind::Balance], "a refused read never reaches the lane");
}

fn held(qty: f64) -> VenueRead {
    VenueRead::Positions {
        positions: vec![vike_model::VenueReadPosition {
            symbol: "1484".into(),
            title: "Solana Up or Down".into(),
            outcome: "Down".into(),
            qty,
            average_price: Some(0.2099),
            price: Some(0.0),
            value: Some(0.0),
            redeemable: true,
        }],
        truncated: false,
    }
}

/// **The positions kind rides the same bounded path**: the lane's answer comes back whole for the lease's
/// account with no adapter started, the gap is kept per KIND (a balance read right after it is not held;
/// the same positions read again is), and a figure that is not a number is an error in words, never a
/// frame that ends the lease.
#[test]
fn a_positions_read_is_answered_by_the_lane_and_bounded_like_the_others() {
    let lane = TradeLaneScript::new(&["binance"])
        .with_venue_read("binance", VenueReadKind::Positions, Ok(held(11.11)))
        .with_venue_read("binance", VenueReadKind::Balance, Ok(pusd(20.0)));
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let ask = venue_read_asker(&lease);
    assert_eq!(ask(31, VenueReadKind::Positions), Ok(held(11.11)));
    assert_eq!(ask(32, VenueReadKind::Balance), Ok(pusd(20.0)), "the gap is per kind");
    let again = ask(33, VenueReadKind::Positions).expect_err("held for the gap");
    assert!(again.contains("was read a moment ago"), "{again}");
    assert_eq!(lane.starts(), 0, "a read starts no adapter");

    let nan = TradeLaneScript::new(&["binance"]).with_venue_read(
        "binance",
        VenueReadKind::Positions,
        Ok(held(f64::NAN)),
    );
    let hub = hub_with(&nan, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let why = venue_read_asker(&lease)(34, VenueReadKind::Positions).expect_err("refused");
    assert!(why.contains("not a number"), "{why}");
    assert_eq!(lease.handle(TradeUp::Ping), TradeLeaseHoldFlow::Continue);
}

/// **A figure that is not a number never reaches the wire**: `NaN` writes as `null`, which the client
/// cannot decode as a float, so the daemon answers in words instead (and the lease goes on).
#[test]
fn a_read_whose_figure_is_not_a_number_is_an_error_in_words_not_a_frame_that_ends_the_lease() {
    let lane = TradeLaneScript::new(&["binance"]).with_venue_read(
        "binance",
        VenueReadKind::Balance,
        Ok(pusd(f64::NAN)),
    );
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let why = venue_read_asker(&lease)(5, VenueReadKind::Balance).expect_err("refused");
    assert!(why.contains("not a number"), "{why}");
    assert_eq!(lease.handle(TradeUp::Ping), TradeLeaseHoldFlow::Continue);
}

/// **A committed admission carries the leverage the lane confirmed for the symbol, and nothing else does**
/// (decision 0182's per-symbol twin). A look (`probe`) never asks the lane about leverage, so a Preview
/// changes nothing at the venue; neither does a commit before any adapter runs (there is no figure the
/// node asked); a commit with a running adapter asks the lane with THAT adapter's own start, and its
/// `Ok` rides the reply while a refusal, or a lane with no answer, leaves the facts exactly as the lookup
/// made them.
#[test]
fn a_committed_symbol_carries_the_leverage_the_lane_confirmed_and_a_look_never_does() {
    let facts = SymbolPropertiesWire {
        properties: SymbolProperties { tick_size: 0.1, step_size: 0.001, ..Default::default() },
        ..SymbolPropertiesWire::default()
    };
    let lane = TradeLaneScript::new(&["binance"])
        .with_symbol_facts("SOLUSDT.P", Ok(facts.clone()))
        .with_symbol_facts("ETHUSDT.P", Ok(facts.clone()))
        .with_symbol_facts("BNBUSDT.P", Ok(facts.clone()))
        .with_symbol_leverage("binance", "SOLUSDT.P", Ok(10.0))
        .with_symbol_leverage("binance", "ETHUSDT.P", Err("an open position is held at 3x".into()));
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let ask = |rid, symbol: &str, probe| {
        let frame = TradeUp::SymbolProperties {
            rid,
            symbol: symbol.to_string(),
            probe,
            quoted: false,
            forget: false,
            modes: false,
        };
        assert_eq!(lease.handle(frame), TradeLeaseHoldFlow::Continue);
        match expect_frame(&lease) {
            TradeDown::SymbolPropertiesReply { rid: echoed, properties: facts } => {
                assert_eq!(echoed, rid);
                facts
            }
            other => panic!("{other:?}"),
        }
    };
    let leverage_asks = || {
        lane.calls()
            .into_iter()
            .filter_map(|c| match c {
                TradeCall::SymbolLeverage { symbol, start, .. } => {
                    Some((symbol, start.account_leverage))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // No adapter yet: a commit is answered with the facts alone and the lane is not asked.
    assert_eq!(ask(1, "SOLUSDT.P", false), Ok(facts.clone()));
    assert!(leverage_asks().is_empty(), "no adapter, no figure the node asked");

    // The account's adapter comes up having asked for 10x.
    let mut s = start_args();
    s.rid = 7;
    s.route_key = vike_execution::testing::account_key("binance");
    s.account_leverage = Some(10.0);
    assert_eq!(lease.handle(TradeUp::AdapterStart(s)), TradeLeaseHoldFlow::Continue);
    assert!(matches!(expect_frame(&lease), TradeDown::AdapterReply { rid: 7, .. }));

    // A LOOK: the same facts, and the lane is not asked a thing about leverage.
    assert_eq!(ask(2, "SOLUSDT.P", true), Ok(facts.clone()));
    assert!(leverage_asks().is_empty(), "a look must change nothing at the venue");

    // The COMMIT: the lane's confirmation rides the reply, next to the unchanged facts.
    let committed = ask(3, "SOLUSDT.P", false).expect("granted");
    assert_eq!(committed.leverage, Some(10.0));
    assert_eq!(committed.properties, facts.properties);

    // A refusal and a lane with no answer for the symbol: the facts as the lookup made them, no figure.
    assert_eq!(ask(4, "ETHUSDT.P", false), Ok(facts.clone()));
    assert_eq!(ask(5, "BNBUSDT.P", false), Ok(facts.clone()));
    assert_eq!(
        leverage_asks(),
        [
            ("SOLUSDT.P".to_string(), Some(10.0)),
            ("ETHUSDT.P".to_string(), Some(10.0)),
            ("BNBUSDT.P".to_string(), Some(10.0)),
        ],
        "every commit with a running adapter asked, with that adapter's own start"
    );
}

/// **A symbol quoted in another currency than the account's is answered only to a node that asked to
/// convert** (decision 0183, phase 1). A plain look goes to the lane's `symbol_facts` (whose fence refuses
/// it); the same look with `quoted` goes to `symbol_facts_quoted` and carries the quote currency and the
/// rate; a lane with no quoted answer scripted answers what the plain one does, and the commit follows the
/// same door (a daemon that would refuse the commit would leave the reconcile client untold).
#[test]
fn a_quoted_look_reaches_the_quoted_lane_and_a_plain_one_does_not() {
    let plain = SymbolPropertiesWire {
        properties: SymbolProperties { tick_size: 0.00001, step_size: 1.0, ..Default::default() },
        ..SymbolPropertiesWire::default()
    };
    let cross = SymbolPropertiesWire {
        quote_currency: vike_model::Asset::from_word("GBP"),
        quote_rate: Some(1.35),
        rate_as_of_ms: Some(1_700_000_000_000),
        ..plain.clone()
    };
    let lane = TradeLaneScript::new(&["binance"])
        .with_symbol_facts(
            "EURGBP",
            Err(SymbolPropertiesRefusal {
                code: SymbolPropertiesRefusalCode::Verdict,
                reason: "oanda: EUR_GBP is quoted in GBP ... ".to_string(),
                refusal_id: None,
            }),
        )
        .with_quoted_symbol_facts("EURGBP", Ok(cross.clone()))
        .with_symbol_facts("GBPUSD", Ok(plain.clone()));
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let ask = |rid, symbol: &str, probe, quoted| {
        let frame = TradeUp::SymbolProperties {
            rid,
            symbol: symbol.to_string(),
            probe,
            quoted,
            forget: false,
            modes: false,
        };
        assert_eq!(lease.handle(frame), TradeLeaseHoldFlow::Continue);
        match expect_frame(&lease) {
            TradeDown::SymbolPropertiesReply { rid: echoed, properties: facts } => {
                assert_eq!(echoed, rid);
                facts
            }
            other => panic!("{other:?}"),
        }
    };

    let fence = ask(1, "EURGBP", true, false).expect_err("the fence");
    assert_eq!(fence.code, SymbolPropertiesRefusalCode::Verdict, "{fence:?}");
    assert!(fence.reason.contains("quoted in GBP"), "{fence:?}");
    assert_eq!(ask(2, "EURGBP", true, true), Ok(cross.clone()), "a look from a node that converts");
    assert_eq!(ask(3, "EURGBP", false, true), Ok(cross), "the commit goes the same way");
    assert_eq!(ask(4, "GBPUSD", true, true), Ok(plain), "no quoted answer scripted: the plain one");
    let routed: Vec<(&str, bool)> = lane
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            TradeCall::SymbolFacts { .. } => Some(("plain", false)),
            TradeCall::SymbolFactsQuoted { .. } => Some(("quoted", true)),
            _ => None,
        })
        .collect();
    assert_eq!(routed, [("plain", false), ("quoted", true), ("quoted", true), ("quoted", true)]);
}

/// **A symbol the venue holds in a margin mode other than cross is answered only to a node that books one**
/// (decision 0218). The lane states the mode on its facts; a node that sent `modes` is answered them untouched
/// (a look and a commit), and one that did not (an older node, which would book the symbol cross) is REFUSED by
/// name, the commit included (so the reconcile client is not told a symbol the node will not trade). A symbol that
/// states no mode is answered to both, exactly as before.
#[test]
fn a_symbol_with_a_margin_mode_is_answered_only_to_a_node_that_books_one() {
    use vike_model::MarginMode;
    let properties = SymbolProperties { tick_size: 0.001, step_size: 0.01, ..Default::default() };
    let plain = SymbolPropertiesWire { properties, ..SymbolPropertiesWire::default() };
    let isolated =
        SymbolPropertiesWire { margin_mode: Some(MarginMode::Isolated), ..plain.clone() };
    let spot = SymbolPropertiesWire { margin_mode: Some(MarginMode::Cash), ..plain.clone() };
    let lane = TradeLaneScript::new(&["binance"])
        .with_symbol_facts("RLB", Ok(isolated.clone()))
        .with_symbol_facts("HYPE/USDC", Ok(spot.clone()))
        .with_symbol_facts("BTC", Ok(plain.clone()));
    let hub = hub_with(&lane, hub_config());
    let lease = open(&hub, "tradehub-1").lease;
    let ask = |rid, symbol: &str, probe, modes| {
        let frame = TradeUp::SymbolProperties {
            rid,
            symbol: symbol.to_string(),
            probe,
            quoted: false,
            forget: false,
            modes,
        };
        assert_eq!(lease.handle(frame), TradeLeaseHoldFlow::Continue);
        match expect_frame(&lease) {
            TradeDown::SymbolPropertiesReply { properties: facts, .. } => facts,
            other => panic!("{other:?}"),
        }
    };

    assert_eq!(ask(1, "RLB", true, true), Ok(isolated.clone()), "a look from a node that books it");
    assert_eq!(ask(2, "RLB", false, true), Ok(isolated), "and its commit");
    assert_eq!(ask(3, "HYPE/USDC", true, true), Ok(spot));
    for (rid, probe) in [(4, true), (5, false)] {
        let why = ask(rid, "RLB", probe, false).expect_err("an older node is refused").reason;
        assert!(why.contains("`RLB`") && why.contains("isolated margin only"), "{why}");
        assert!(why.contains("update the node"), "{why}");
    }
    let why = ask(6, "HYPE/USDC", true, false).expect_err("a spot pair too").reason;
    assert!(why.contains("spot pair"), "{why}");
    assert_eq!(ask(7, "BTC", true, false), Ok(plain.clone()), "no mode stated: nothing to refuse");
    assert_eq!(ask(8, "BTC", true, true), Ok(plain));
}
