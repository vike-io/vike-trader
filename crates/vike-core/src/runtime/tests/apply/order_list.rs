//! Order lists (wave 4 of the order kinds): `lower_order_list`'s atomic preflight, the OUO resize a
//! ladder's fills drive through the modify (`cold/contingency.rs`), the double-fill note, a half-filled
//! ladder across a restart, an OTO chain's deeper tiers at its root's share, and the journal's format step.

use super::*;
use vike_order_sessions::OrderSessions;

use vike_model::Venue;
use vike_model::events::{CancelCause, OrderModified, OrderPartiallyFilled};
use vike_model::{ContingencyType, LadderSpec, LadderTarget, OrderStatus};
use vike_order_sessions::test_support::key;

type Core = CoreThread<RecordingClient<OrderSessions>>;

fn core_on(venue: Venue, symbol: &str) -> Core {
    core_of(
        engine_on(venue, symbol, RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig::default(),
    )
}

/// A long ladder of 3 on `venue`'s `symbol`: a limit entry at 100, the stop at 90, and three targets
/// of 1 at 110, 120 and 130. Its order client ids come back `[entry, stop, t1, t2, t3]`.
fn ladder(venue: &str, symbol: &str) -> OrderIntent {
    let spec = vike_model::build_ladder(&LadderSpec {
        venue: Venue::from_word(venue).expect("a roster venue"),
        symbol: symbol.into(),
        side: 1,
        qty: 3.0,
        entry_price: Some(100.0),
        stop_loss: 90.0,
        targets: [110.0, 120.0, 130.0].map(|price| LadderTarget { price, qty: 1.0 }).to_vec(),
        account: None,
    })
    .expect("a valid ladder");
    OrderIntent::OrderList(Box::new(spec))
}

fn feed(c: &mut Core, events: Vec<Event>) {
    for event in events {
        c.dispatch(Ingest::Event(event));
    }
}

/// Place the ladder and fill its entry: the stop and the targets are released, the stop ACCEPTED (a
/// modify changes a resting order only).
fn filled_ladder(c: &mut Core, venue: &str, symbol: &str) -> Vec<OrderClientId> {
    let order_client_ids = c.apply_intent(ladder(venue, symbol), 0);
    feed(c, fill_events(&order_client_ids[0], venue, symbol, 1, 3.0, 100.0));
    accept(c, &order_client_ids[1]);
    order_client_ids
}

/// A PARTIAL fill of `qty` at `px` of the accepted order `order_client_id`.
fn partial_fill(
    c: &mut Core,
    order_client_id: &OrderClientId,
    venue: &str,
    symbol: &str,
    qty: f64,
    px: f64,
) {
    sell_fill(c, order_client_id, (venue, symbol), qty, px, "t-", false);
}

/// One more SELL fill of `qty` at `px` of the accepted order `order_client_id` on `(venue, symbol)` under its own
/// trade id (`trade` prefixes it): partial, or the order's last (`full`).
fn sell_fill(
    c: &mut Core,
    order_client_id: &OrderClientId,
    (venue, symbol): (&str, &str),
    qty: f64,
    px: f64,
    trade: &'static str,
    full: bool,
) {
    let events = fill_events(order_client_id, venue, symbol, -1, qty, px);
    let Some(Event::OrderFilled(mut f)) = events.last().cloned() else { unreachable!() };
    f.fill.trade_id = vike_model::events::TradeId::prefixed(trade, order_client_id);
    let wrap = if full {
        Event::OrderFilled(f.clone())
    } else {
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: f.order_client_id,
            fill: f.fill.clone(),
            timestamp: 0,
        })
    };
    feed(c, vec![Event::Fill(f.fill), wrap]);
}

fn canceled(c: &mut Core, order_client_id: &OrderClientId) {
    c.dispatch(Ingest::Event(Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        timestamp: 0,
        error: None,
        cause: CancelCause::Venue,
        filled_qty: None,
    })));
}

/// The client's ids on every leg of [`ladder`]'s list (`ids` may name fewer legs than it has).
fn named_ladder(venue: &str, symbol: &str, ids: &[&str]) -> OrderIntent {
    let OrderIntent::OrderList(mut spec) = ladder(venue, symbol) else { unreachable!() };
    for (leg, id) in spec.legs.iter_mut().zip(ids) {
        leg.order_client_id = Some(key(id));
    }
    OrderIntent::OrderList(spec)
}

fn said(c: &Core, needle: &str) -> Vec<String> {
    c.hot.recent.iter().filter(|l| l.contains(needle)).map(|l| l.to_string()).collect()
}

/// The ring's notes refusing an order list WHOLE (`NoteCoreOrder`'s three), by id and params.
fn refused_whole(c: &Core) -> Vec<vike_errors::ErrorCode> {
    said_notes(
        c,
        &[
            NoteCoreOrderId::ListLegRefusedWhole.word(),
            NoteCoreOrderId::ListVenueCannotHold.word(),
            NoteCoreOrderId::ListOrderIdInUse.word(),
        ],
    )
}

/// The refusal a note carries (its nested param).
fn carried(code: &vike_errors::ErrorCode) -> Option<vike_errors::ErrorCode> {
    code.params().iter().find_map(|p| match p {
        vike_errors::ParamValue::Error(nested) => nested.get(),
        _ => None,
    })
}

/// A list that passes is placed as a bracket is: its entry alone is sent, every exit is HELD until the
/// entry fills, and each exit is an OUO leg of the book.
#[test]
fn a_ladder_sends_its_entry_alone_and_holds_every_exit() {
    let mut c = core_on(Venue::Deribit, "X");
    let order_client_ids = c.apply_intent(ladder("deribit", "X"), 0);
    assert_eq!(order_client_ids.len(), 5, "entry, stop, three targets");
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "only the entry: {sent:?}");
    assert_eq!(
        sent[0].order_client_id,
        vike_order_sessions::test_support::key(order_client_ids[0].as_str())
    );
    assert!(sent[0].linked_order_ids.is_empty(), "sent as a plain order");
    for exit in &order_client_ids[1..] {
        assert!(c.held_named(exit), "{exit} held pending the entry's fill");
        let exit_leg = c.number_named(exit).expect("numbered");
        assert_eq!(c.cold.contingency.kind_of(exit_leg), Some(ContingencyType::Ouo));
    }
    let held: Vec<vike_errors::ErrorCode> = order_client_ids[1..]
        .iter()
        .map(|order| NoteCoreOrder::ListLegHeld { order: order.clone() }.error_code())
        .collect();
    assert_eq!(said_notes(&c, &[NoteCoreOrderId::ListLegHeld.word()]), held, "{:?}", c.hot.recent);
    // Each held leg's typed note (`note_group`): the list's, on its venue, naming that leg, rendered as the ring says it.
    let notes = c.cold.group_notes.as_deref().unwrap_or_default();
    assert_eq!(notes.len(), 4, "{notes:?}");
    for (note, exit) in notes.iter().zip(&order_client_ids[1..]) {
        assert_eq!(
            (note.group, &note.verdict, note.venue),
            (
                vike_model::OrderGroupKind::OrderList,
                &vike_model::OrderGroupVerdict::LegHeld,
                Venue::Deribit
            ),
        );
        assert_eq!(note.legs, std::slice::from_ref(exit));
        assert_eq!(note.to_string(), format!("order list leg {exit} held pending entry fill"));
    }
}

/// Ruling 2: a target's fill shrinks the stop by what it filled, IN PLACE where the venue modifies
/// (deribit), cancelling nothing; a partial fill of the stop takes what IT filled off the targets in
/// total, the farthest from its fill first, never every target by it.
#[test]
fn a_target_fill_shrinks_the_stop_and_a_stop_fill_spends_the_farthest_target_first() {
    let mut c = core_on(Venue::Deribit, "X");
    let l = filled_ladder(&mut c, "deribit", "X");
    let (stop, t1, t2, t3) = (&l[1], &l[2], &l[3], &l[4]);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        5,
        "the entry's fill released all four exits"
    );

    feed(&mut c, fill_events(t1, "deribit", "X", -1, 1.0, 110.0));
    assert_eq!(c.hot.engine.client.modifies, vec![(stop.to_string(), Some(2.0), None)]);
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "OUO resizes; it cancels no sibling with size left"
    );
    c.dispatch(Ingest::Event(Event::OrderModified(OrderModified {
        order_client_id: vike_order_sessions::test_support::key(stop.as_str()),
        venue_order_id: None,
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: None,
        timestamp: 0,
    })));
    accept(&mut c, t2);
    accept(&mut c, t3);

    partial_fill(&mut c, stop, "deribit", "X", 1.5, 90.0);
    assert_eq!(c.hot.engine.client.cancels, vec![t3.clone()], "t3, the farthest, is spent whole");
    assert_eq!(c.hot.engine.client.modifies.len(), 2, "{:?}", c.hot.engine.client.modifies);
    assert_eq!(
        c.hot.engine.client.modifies[1],
        (t2.to_string(), Some(0.5), None),
        "t2 gives the rest"
    );
    assert!(c.book_named(stop), "a partial fill leaves the stop in the book");
}

/// An entry of 3 that fills 1.5 and has its rest cancelled ends its fills there, so each exit goes at its share of
/// the 1.5 (its size × 1.5 / 3): the stop at 1.5 and each target of 1 at 0.5, the targets covering the position.
#[test]
fn a_ladder_entry_that_ends_after_a_partial_fill_arms_each_exit_at_its_share() {
    let mut c = core_on(Venue::Deribit, "X");
    let l = c.apply_intent(ladder("deribit", "X"), 0);
    let mut events = fill_events(&l[0], "deribit", "X", 1, 1.5, 100.0);
    let Some(Event::OrderFilled(f)) = events.pop() else { unreachable!() };
    let order_client_id = f.order_client_id;
    events.push(Event::OrderPartiallyFilled(OrderPartiallyFilled {
        order_client_id,
        fill: f.fill,
        timestamp: 0,
    }));
    feed(&mut c, events);
    canceled(&mut c, &l[0]);
    let sizes: Vec<(OrderClientId, f64)> = c.hot.engine.client.submissions[1..]
        .iter()
        .map(|r| (vike_order_sessions::test_support::name(r.order_client_id), r.qty))
        .collect();
    let want = [(&l[1], 1.5), (&l[2], 0.5), (&l[3], 0.5), (&l[4], 0.5)];
    assert_eq!(sizes.len(), want.len(), "the stop and the three targets released: {sizes:?}");
    for (exit, share) in want {
        let qty = sizes.iter().find(|(id, _)| id == exit).map(|&(_, q)| q);
        assert!(qty.is_some_and(|q| (q - share).abs() < 1e-12), "{exit} at {share}: {sizes:?}");
    }
    assert!(l[1..].iter().all(|exit| !c.held_named(exit)), "nothing left held");
}

/// An OTO chain of four tiers, each leg 10 on `venue`'s `symbol`: a buy at 100, a sell at 110 under it, a buy at 105
/// under that and a sell at 115 under the third. Its order client ids come back in leg order.
fn oto_chain(venue: &str, symbol: &str) -> OrderIntent {
    let leg = |side, price, parent| vike_model::OrderListLeg {
        side,
        qty: 10.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        trigger_price: None,
        trail: None,
        reduce_only: false,
        time_in_force: vike_model::TimeInForce::default(),
        parent,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    };
    OrderIntent::OrderList(Box::new(vike_model::OrderList {
        venue: Venue::from_word(venue).expect("a roster venue"),
        symbol: symbol.into(),
        legs: vec![
            leg(1, 100.0, None),
            leg(-1, 110.0, Some(0)),
            leg(1, 105.0, Some(1)),
            leg(-1, 115.0, Some(2)),
        ],
        account: None,
    }))
}

/// Fill 4 of the chain's root `root` and cancel its rest: its fills end there.
fn root_fills_4_and_ends(c: &mut Core, root: &OrderClientId) {
    let mut events = fill_events(root, "deribit", "X", 1, 4.0, 100.0);
    let Some(Event::OrderFilled(f)) = events.pop() else { unreachable!() };
    let order_client_id = f.order_client_id;
    events.push(Event::OrderPartiallyFilled(OrderPartiallyFilled {
        order_client_id,
        fill: f.fill,
        timestamp: 0,
    }));
    feed(c, events);
    canceled(c, root);
}

/// The size `c` last sent the order `order_client_id` at.
fn sent_qty(c: &Core, order_client_id: &OrderClientId) -> Option<f64> {
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    c.hot.engine.client.submissions.iter().rev().find(|r| r.order_client_id == key).map(|r| r.qty)
}

/// A chain deeper than one tier: its root fills 4 of 10 and ends, so the second tier goes at 4, and so does every tier
/// below it, each released by its parent's full fill as held: the share the root's end set, never the stated 10.
#[test]
fn an_oto_chain_root_that_ends_after_a_partial_fill_releases_every_tier_at_its_share() {
    let mut c = core_on(Venue::Deribit, "X");
    let l = c.apply_intent(oto_chain("deribit", "X"), 0);
    root_fills_4_and_ends(&mut c, &l[0]);
    assert_eq!(sent_qty(&c, &l[1]), Some(4.0), "the second tier at the root's share");
    for tier in &l[2..] {
        assert_eq!(c.held_leg_named(tier).map(|r| r.qty), Some(4.0), "{tier} held at the share");
    }

    feed(&mut c, fill_events(&l[1], "deribit", "X", -1, 4.0, 110.0));
    assert_eq!(sent_qty(&c, &l[2]), Some(4.0), "the third tier at the share");
    feed(&mut c, fill_events(&l[2], "deribit", "X", 1, 4.0, 105.0));
    assert_eq!(sent_qty(&c, &l[3]), Some(4.0), "the fourth tier at the share");
    assert!(l.iter().all(|leg| !c.held_named(leg)), "nothing left held");
}

/// Across a restart between the second tier's release and its fill: the `Snapshot` is older than the root's end, so the
/// refold of its tail releases the second tier again, and the held tiers it hands the next core are at the share.
#[test]
fn an_oto_chain_restored_after_a_partial_root_releases_its_third_tier_at_the_share() {
    let dir = crate::scratch::Scratch::reserved("order-list-oto-chain-restart");
    let journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let mut c = core_of(
        engine_on(Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig { journal_fence_waits_out_stalls: true, journal, ..Default::default() },
    );
    let l = c.apply_intent(oto_chain("deribit", "X"), 0);
    c.write_snap(1);
    root_fills_4_and_ends(&mut c, &l[0]);
    assert_eq!(sent_qty(&c, &l[1]), Some(4.0), "PREMISE: the second tier went at the share");
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");

    let state =
        crate::replay::restore_from_journal(&dir, &vike_order_sessions::test_support::table())
            .expect("readable")
            .expect("a Snapshot");
    let engine = Engine::from_snapshot(
        &state.engines[0],
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    let config = CoreConfig { contingencies: state.contingencies, ..Default::default() };
    let mut b = core_of(engine, vec![], config);
    assert_eq!(
        b.held_leg_named(&l[2]).map(|r| r.qty),
        Some(4.0),
        "the third tier held at the share"
    );

    feed(&mut b, fill_events(&l[1], "deribit", "X", -1, 4.0, 110.0));
    assert_eq!(sent_qty(&b, &l[2]), Some(4.0), "the third tier at the share");
}

/// Decision 0244 on a venue that cannot move a resting stop (binance's Algo Service): the target's
/// fill places the smaller stop FIRST and cancels nothing yet, so the position is never without one.
#[test]
fn a_binance_ladder_resizes_its_stop_new_first() {
    let mut c = core_on(Venue::Binance, "BTCUSDT.P");
    let l = filled_ladder(&mut c, "binance", "BTCUSDT.P");
    feed(&mut c, fill_events(&l[2], "binance", "BTCUSDT.P", -1, 1.0, 110.0));
    let placed = c.hot.engine.client.submissions.last().expect("the replacement");
    assert_eq!(
        (&placed.order_type, placed.qty, placed.trigger_price, placed.reduce_only),
        (&vike_model::OrderType::Stop, 2.0, Some(90.0), true)
    );
    assert_ne!(
        placed.order_client_id,
        vike_order_sessions::test_support::key(l[1].as_str()),
        "a new order"
    );
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "the old stop stands until the new one is answered"
    );
    assert_eq!(c.cold.modifies.len(), 1);
}

/// A ladder is refused WHOLE where an exit cannot be held as one (ig: its reduce-only stop) and where
/// an exit must cover a whole trade or position (fxcm, dukascopy, ctrader: `OUO_WHOLE_EXIT`): every
/// leg a terminal reject in words, nothing sent, nothing held.
#[test]
fn a_ladder_is_refused_whole_on_ig_fxcm_ctrader_and_dukascopy() {
    use vike_venues::refusals::RefusalVenuesOrderId;
    use vike_venues::venue_caps::PreflightDenyId;
    let id = |word: &str| crate::runtime::test_support::word_id(word);
    let reduce_only =
        [id(PreflightDenyId::ReduceOnly.word()), id(RefusalVenuesOrderId::ListReduceOnly.word())];
    let whole_exit = [id(RefusalVenuesOrderId::ListOuoWholeExit.word())];
    for (venue, ids, words) in [
        (Venue::Ig, &reduce_only[..], "REDUCE_ONLY_UNSUPPORTED"),
        (Venue::Fxcm, &whole_exit[..], "OUO_WHOLE_EXIT"),
        (Venue::Ctrader, &whole_exit[..], "OUO_WHOLE_EXIT"),
        (Venue::Dukascopy, &whole_exit[..], "OUO_WHOLE_EXIT"),
    ] {
        let mut c = core_on(venue, "X");
        let order_client_ids = c.apply_intent(ladder(venue.word(), "X"), 0);
        assert_eq!(order_client_ids.len(), 5, "{venue}: every leg is named");
        assert!(c.hot.engine.client.submissions.is_empty(), "{venue}: nothing was sent");
        for leg in &order_client_ids {
            let status = c
                .hot
                .engine
                .registry
                .get(&vike_order_sessions::test_support::key(leg.as_str()))
                .map(|mo| mo.status);
            assert_eq!(status, Some(OrderStatus::Rejected), "{venue}: {leg}");
        }
        assert!(
            c.cold.held_orders.is_empty() && c.cold.contingency.is_empty(),
            "{venue}: nothing held"
        );
        let whole = refused_whole(&c);
        assert_eq!(whole.len(), 1, "{venue}: {:?}", c.hot.recent);
        let why = carried(&whole[0]).map(|e| e.id);
        assert!(why.is_some_and(|why| ids.contains(&why)), "{venue}: {whole:?}");
        // Its typed twin (`note_group`): the list, refused whole on its venue, naming all five legs.
        let notes = c.cold.group_notes.as_deref().unwrap_or_default();
        let [note] = notes else { panic!("{venue}: one typed note: {notes:?}") };
        assert_eq!((note.group, note.venue), (vike_model::OrderGroupKind::OrderList, venue));
        let vike_model::OrderGroupVerdict::RefusedWhole { refusal } = &note.verdict else {
            panic!("{venue}: {note:?}")
        };
        // ig's culprit is a leg (its reduce-only stop); the others refuse the list whole
        let reason = match refusal {
            vike_model::RefusalOrderGroup::LegRefused { reason, .. }
            | vike_model::RefusalOrderGroup::ListRefused { reason } => reason,
            other => panic!("{venue}: {other:?}"),
        };
        assert!(reason.contains(words), "{venue}: {reason}");
        assert_eq!(note.legs, order_client_ids, "{venue}");
    }
}

/// The venue may fill both legs of an OCO before the cancel lands. The late fill is said on the ring
/// (judged at the drain-loop boundary, never on the fold), and so is a sibling that had already filled
/// some when its twin's fill sent the cancel; a cancel not yet answered says nothing.
#[test]
fn a_double_fill_is_said_on_the_ring() {
    let bracket = || {
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 2.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        }))
    };
    let mut c = test_core();
    let l = c.apply_intent(bracket(), 0);
    feed(&mut c, fill_events(&l[0], "sim", "BTCUSDT", 1, 2.0, 100.0));
    feed(&mut c, fill_events(&l[1], "sim", "BTCUSDT", -1, 2.0, 95.0));
    assert!(
        c.hot.engine.client.cancels.contains(&l[2].to_string()),
        "PREMISE: the take-profit's cancel is sent"
    );
    assert!(
        c.rare & crate::runtime::core_thread::RARE_CONTINGENCY_RACES != 0,
        "the watched cancel sets its bit"
    );
    let double = [NoteCoreContingencyId::DoubleFill.word()];
    c.note_contingency_races();
    assert!(said_notes(&c, &double).is_empty(), "an unanswered cancel says nothing");
    feed(&mut c, fill_events(&l[2], "sim", "BTCUSDT", -1, 2.0, 110.0));
    c.note_contingency_races();
    let late = NoteCoreContingency::DoubleFill { leg: l[2].clone(), qty: 2.0, twin: l[1].clone() };
    assert_eq!(said_notes(&c, &double), [late.error_code()], "{:?}", c.hot.recent);
    assert!(c.cold.contingency_races.is_empty(), "said once, then forgotten");
    assert_eq!(
        c.rare & crate::runtime::core_thread::RARE_CONTINGENCY_RACES,
        0,
        "and its bit cleared"
    );

    let mut c = test_core();
    let l = c.apply_intent(bracket(), 0);
    feed(&mut c, fill_events(&l[0], "sim", "BTCUSDT", 1, 2.0, 100.0));
    accept(&mut c, &l[2]);
    partial_fill(&mut c, &l[2], "sim", "BTCUSDT", 0.5, 110.0);
    assert!(
        said_notes(&c, &double).is_empty(),
        "PREMISE: an OCO leg's partial fill is no resolution"
    );
    feed(&mut c, fill_events(&l[1], "sim", "BTCUSDT", -1, 2.0, 95.0));
    let had = NoteCoreContingency::DoubleFill { leg: l[2].clone(), qty: 0.5, twin: l[1].clone() };
    assert_eq!(said_notes(&c, &double), [had.error_code()], "both legs traded: {:?}", c.hot.recent);
}

/// Across a restart: a ladder whose first target filled comes back with its stop at the RESIZED size
/// and still OUO (`Snapshot.contingencies` carries the type), so the next target's fill shrinks the stop
/// again where a book read as OCO would cancel it.
#[test]
fn a_half_filled_ladder_is_restored_with_its_resized_stop() {
    let dir = crate::scratch::Scratch::reserved("order-list-ladder-restart");
    let journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let mut c = core_of(
        engine_on(Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig { journal_fence_waits_out_stalls: true, journal, ..Default::default() },
    );
    let l = filled_ladder(&mut c, "deribit", "X");
    let (stop, t1, t2) = (&l[1], &l[2], &l[3]);
    feed(&mut c, fill_events(t1, "deribit", "X", -1, 1.0, 110.0));
    c.dispatch(Ingest::Event(Event::OrderModified(OrderModified {
        order_client_id: vike_order_sessions::test_support::key(stop.as_str()),
        venue_order_id: None,
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: None,
        timestamp: 0,
    })));
    assert_eq!(
        c.hot.engine.registry[&vike_order_sessions::test_support::key(stop.as_str())].request.qty,
        2.0,
        "PREMISE: the venue resized the stop"
    );
    c.write_snap(1);
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");

    let state =
        crate::replay::restore_from_journal(&dir, &vike_order_sessions::test_support::table())
            .expect("readable")
            .expect("a Snapshot");
    let engine = Engine::from_snapshot(
        &state.engines[0],
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    let config = CoreConfig { contingencies: state.contingencies, ..Default::default() };
    let mut b = core_of(engine, vec![], config);
    assert_eq!(
        b.hot.engine.registry[&vike_order_sessions::test_support::key(stop.as_str())].request.qty,
        2.0,
        "the stop comes back resized"
    );
    let stop_leg = b.number_named(stop).expect("numbered");
    assert_eq!(
        b.cold.contingency.kind_of(stop_leg),
        Some(ContingencyType::Ouo),
        "and OUO, not OCO"
    );
    assert!(!b.book_named(t1), "the filled target is gone from the book");

    feed(&mut b, fill_events(t2, "deribit", "X", -1, 1.0, 120.0));
    assert_eq!(b.hot.engine.client.modifies, vec![(stop.to_string(), Some(1.0), None)]);
    assert!(b.hot.engine.client.cancels.is_empty(), "the stop is shrunk, never cancelled");
}

/// Ruling 1's format step through the core: a journal that only ever holds brackets keeps today's
/// format; the first order list's frame raises it to `vike_journal`'s order-list format (22), and so
/// does an accepted lone OUO leg. Every one of them is far below the base now: a typed segment (format 39,
/// decision 0316) is stamped the base, 42 since the floor step, from its first byte, and no lazy step raises it.
#[test]
fn only_an_order_list_or_an_ouo_leg_raises_the_journal_format() {
    let journaled = |tag: &str| {
        let dir = crate::scratch::Scratch::reserved(tag);
        let journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
        (
            core_with(CoreConfig {
                journal_fence_waits_out_stalls: true,
                journal,
                ..Default::default()
            }),
            dir,
        )
    };
    let version = |c: &mut Core, dir: &std::path::Path| {
        crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
            .expect("flush");
        vike_journal::Journal::latest_segment_version(dir).expect("readable")
    };
    let (mut c, dir) = journaled("order-list-format");
    let order = |i| Ingest::Command(vike_execution::Command::Order(i));
    c.dispatch(order(OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    }))));
    c.write_snap(1);
    assert_eq!(version(&mut c, dir.path()), Some(50), "a bracket's registration is reported");
    c.dispatch(order(ladder("sim", "BTCUSDT")));
    assert_eq!(version(&mut c, dir.path()), Some(50), "an order list raises no typed segment");

    let (mut c, dir) = journaled("order-list-format-ouo-leg");
    let mut leg = market_request("ouo");
    leg.contingency_type = Some(ContingencyType::Ouo);
    leg.linked_order_ids = vec![key("other")];
    c.apply_intent(OrderIntent::Submit(leg), 0);
    assert_eq!(version(&mut c, dir.path()), Some(50), "an OUO leg raises no typed segment");
}

/// Fast target fills never leave the stop oversized. On binance the stop is replaced NEW first; a second
/// target's fill while that modify is in flight only moves the stop's wanted size (nothing is sent, so
/// nothing is refused), and the modify's end sends the one more resize: the stop ends at the position.
#[test]
fn two_target_fills_inside_one_modify_end_with_the_stop_at_the_position() {
    let (v, s) = ("binance", "BTCUSDT.P");
    let mut c = core_on(vike_model::Venue::from_word(v).expect("a venue word"), s);
    let l = filled_ladder(&mut c, v, s);
    let stop = l[1].clone();
    feed(&mut c, fill_events(&l[2], v, s, -1, 1.0, 110.0));
    let new1 = c.hot.engine.client.submissions.last().expect("placed").order_client_id;
    assert_ne!(
        new1,
        vike_order_sessions::test_support::key(stop.as_str()),
        "the first resize is a new stop, placed first"
    );
    feed(&mut c, fill_events(&l[3], v, s, -1, 1.0, 120.0));
    assert_eq!(
        c.hot.engine.client.submissions.last().unwrap().order_client_id,
        new1,
        "nothing new yet"
    );

    accept(&mut c, &vike_order_sessions::test_support::name(new1));
    c.drive_modifies(20);
    canceled(&mut c, &stop);
    c.drive_modifies(21);
    let placed = c.hot.engine.client.submissions.last().expect("the one more resize");
    assert_eq!((&placed.order_type, placed.qty), (&vike_model::OrderType::Stop, 1.0));
    let new2 = placed.order_client_id;
    accept(&mut c, &vike_order_sessions::test_support::name(new2));
    c.drive_modifies(22);
    canceled(&mut c, &vike_order_sessions::test_support::name(new1));
    c.drive_modifies(23);

    assert!(c.cold.modifies.is_empty(), "every modify ended");
    assert_eq!(
        c.hot.engine.registry[&new2].request.qty, 1.0,
        "the stop is the position: 3 - 1 - 1"
    );
    assert!(
        c.book_named(vike_order_sessions::test_support::name(new2)),
        "and it is the ladder's stop now"
    );
    c.drain_delivered();
    let modify_refusals = twin_errors(&c, vike_model::events::EventKind::OrderModifyRejected);
    assert!(modify_refusals.is_empty(), "no modify was refused: {modify_refusals:?}");
    assert!(said(&c, "refused").is_empty(), "nor any other word line: {:?}", c.hot.recent);
}

/// **An OUO cancel that meets a new-first modify in flight names the OLD stop, and the replacement the modify then
/// withdraws is cancelled for `user`** (decision 0339's known gap, pinned at what the core SENDS). On binance the
/// first target's fill places the stop's replacement first; before it is answered the last target fills, which leaves
/// the stop nothing, so the core cancels the book's leg, still the old stop, for `ouo`. When that stop has gone the
/// modify cancels its replacement, and that cancel carries the modify's cause, not the law's: the modify's stage keeps
/// none. A mount whose id names the replacement by then hears that end plain, as it did before the cause rode the
/// cancel.
#[test]
fn an_ouo_cancel_that_meets_a_new_first_modify_names_the_old_stop() {
    use vike_model::OrderCancelIntent::Unspecified;
    let (v, s) = ("binance", "BTCUSDT.P");
    let mut c = core_on(vike_model::Venue::from_word(v).expect("a venue word"), s);
    let l = filled_ladder(&mut c, v, s);
    let stop = l[1].clone();
    feed(&mut c, fill_events(&l[2], v, s, -1, 1.0, 110.0));
    let new1 = c.hot.engine.client.submissions.last().expect("placed").order_client_id;
    assert_ne!(new1, key(stop.as_str()), "PREMISE: the resize is a new stop, placed first");
    feed(&mut c, fill_events(&l[3], v, s, -1, 1.0, 120.0));
    feed(&mut c, fill_events(&l[4], v, s, -1, 1.0, 130.0));
    assert_eq!(
        c.hot.engine.client.cancel_causes,
        vec![(stop.to_string(), Unspecified, CancelCause::Ouo)],
        "nothing is left of the stop: the book's leg, the old stop, is cancelled for `ouo`"
    );
    canceled(&mut c, &stop);
    c.drive_modifies(21);
    let new1 = vike_order_sessions::test_support::name(new1).to_string();
    assert_eq!(
        c.hot.engine.client.cancel_causes.last(),
        Some(&(new1, Unspecified, CancelCause::User)),
        "the withdrawn replacement's cancel carries the modify's cause, not the law's"
    );
}

/// No fill is spent twice after a re-key. The old stop's fill before the re-key is driven by its own
/// event; its fill AFTER the re-key drives the replacement's leg, and the modify's end drives neither again: the
/// targets give 0.25 + 0.25 for the stop's 0.5, and the stop is resized to what is left (1.5).
#[test]
fn a_stop_fill_on_both_sides_of_a_re_key_is_spent_once() {
    let (v, s) = ("binance", "BTCUSDT.P");
    let mut c = core_on(vike_model::Venue::from_word(v).expect("a venue word"), s);
    let l = filled_ladder(&mut c, v, s);
    let (stop, t3) = (l[1].clone(), l[4].clone());
    accept(&mut c, &l[3]);
    accept(&mut c, &t3);
    feed(&mut c, fill_events(&l[2], v, s, -1, 1.0, 110.0));
    let new1 = c.hot.engine.client.submissions.last().expect("placed").order_client_id;
    sell_fill(&mut c, &stop, (v, s), 0.25, 90.0, "a-", false);
    accept(&mut c, &vike_order_sessions::test_support::name(new1));
    c.drive_modifies(20); // answered: the book keys the stop by `new1` now
    sell_fill(&mut c, &stop, (v, s), 0.25, 90.0, "b-", false);
    canceled(&mut c, &stop);
    c.drive_modifies(21);

    let t3_sizes: Vec<Option<f64>> =
        c.hot.engine.client.modifies.iter().filter(|m| m.0 == t3).map(|m| m.1).collect();
    assert_eq!(
        t3_sizes,
        vec![Some(0.75), Some(0.5)],
        "0.25 before the re-key, 0.25 after, once each"
    );
    let placed = c.hot.engine.client.submissions.last().expect("the one more resize");
    assert_eq!(placed.qty, 1.5, "the stop is resized to the position: 3 - 1 - 0.5");
}

/// **A part fill of the OLD stop after the re-key resizes the targets AT THAT FILL**, on every fold site
/// ([`FoldLane`]). On binance the stop is replaced new first, and once its replacement is answered the book keys the
/// stop by it (`OrderStageModify::Rekeyed`); the old stop still rests until its cancel is answered, and part-fills
/// 0.25 there: the farthest target goes to 0.75 then, driven through the replacement's leg, not when the modify ends,
/// and the modify's end resizes it no more.
#[test]
fn a_part_fill_of_the_old_stop_after_the_re_key_resizes_the_targets_at_that_fill() {
    let (v, s) = ("binance", "BTCUSDT.P");
    let accepted = |id: &OrderClientId| -> Vec<Event> {
        fill_events(id, v, s, 1, 0.0, 0.0).into_iter().take(2).collect()
    };
    for lane in FoldLane::ALL {
        let client = QueuedEventClient::default();
        let mut c = core_of(engine_on(Venue::Binance, s, client), vec![], CoreConfig::default());
        let l = c.apply_intent(ladder(v, s), 0);
        let (stop, t3) = (l[1].clone(), l[4].clone());
        FoldLane::Venue.fold(&mut c, fill_events(&l[0], v, s, 1, 3.0, 100.0), 0);
        for leg in [&stop, &l[3], &t3] {
            FoldLane::Venue.fold(&mut c, accepted(leg), 0);
        }
        FoldLane::Venue.fold(&mut c, fill_events(&l[2], v, s, -1, 1.0, 110.0), 0);
        let placed = c.hot.engine.client.submissions.last().expect("the stop's replacement");
        let new1 = vike_order_sessions::test_support::name(placed.order_client_id);
        FoldLane::Venue.fold(&mut c, accepted(&new1), 0);
        c.drive_modifies(20);
        assert!(c.book_named(&new1) && !c.book_named(&stop), "{lane:?}: PREMISE: re-keyed");

        let fill = fill_events(&stop, v, s, -1, 0.25, 90.0);
        let Some(Event::OrderFilled(f)) = fill.last().cloned() else { unreachable!() };
        let part = OrderPartiallyFilled {
            order_client_id: f.order_client_id,
            fill: f.fill.clone(),
            timestamp: 0,
        };
        lane.fold(&mut c, vec![Event::Fill(f.fill), Event::OrderPartiallyFilled(part)], 21);
        let resized = NoteCoreContingency::OuoResized {
            sibling: t3.clone(),
            left: 0.75,
            filled: new1.clone(),
        };
        let t3_resizes = |c: &CoreThread<QueuedEventClient>| {
            let said = said_notes(c, &[NoteCoreContingencyId::OuoResized.word()]);
            said.into_iter()
                .filter(|n| crate::runtime::test_support::param(n, "sibling") == t3.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            t3_resizes(&c),
            [resized.error_code()],
            "{lane:?}: the farthest target resized at the fill: {:?}",
            c.hot.recent
        );

        // the old stop's cancel answered: the modify ends, and drives none of that fill again
        let canceled = vike_model::events::OrderCanceled {
            order_client_id: key(stop.as_str()),
            timestamp: 0,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        };
        FoldLane::Venue.fold(&mut c, vec![Event::OrderCanceled(canceled)], 22);
        c.drive_modifies(23);
        assert_eq!(t3_resizes(&c), [resized.error_code()], "{lane:?}: resized once");
    }
}

/// ...and a modify that ends because the OLD order filled drives only what of that fill was not driven:
/// each target is cancelled once, and none is resized again.
#[test]
fn a_modify_ended_by_the_old_stop_filling_spends_the_ladder_once() {
    let (v, s) = ("binance", "BTCUSDT.P");
    let mut c = core_on(vike_model::Venue::from_word(v).expect("a venue word"), s);
    let l = filled_ladder(&mut c, v, s);
    let (stop, t2, t3) = (l[1].clone(), l[3].clone(), l[4].clone());
    accept(&mut c, &t2);
    accept(&mut c, &t3);
    feed(&mut c, fill_events(&l[2], v, s, -1, 1.0, 110.0));
    let new1 = c.hot.engine.client.submissions.last().expect("placed").order_client_id;
    sell_fill(&mut c, &stop, (v, s), 0.25, 90.0, "a-", false);
    accept(&mut c, &vike_order_sessions::test_support::name(new1));
    c.drive_modifies(20);
    sell_fill(&mut c, &stop, (v, s), 2.75, 90.0, "b-", true);
    c.drive_modifies(21);

    for leg in [&t2, &t3] {
        let times = c.hot.engine.client.cancels.iter().filter(|x| *x == leg).count();
        assert_eq!(times, 1, "{leg} cancelled once: {:?}", c.hot.engine.client.cancels);
    }
    assert_eq!(
        c.hot.engine.client.modifies.iter().filter(|m| m.0 == t3).count(),
        1,
        "resized once"
    );
    let not_cancelled = [
        NoteCoreContingencyId::SiblingNotCancelledNotLive.word(),
        NoteCoreContingencyId::SiblingNotCancelledNotInRegistry.word(),
    ];
    assert!(said_notes(&c, &not_cancelled).is_empty(), "{:?}", c.hot.recent);
    assert!(c.cold.contingency.is_empty(), "the ladder resolved");
}

/// A dead ladder TARGET never cancels the stop, whatever `oco_cancel_sibling_on_dead_exit` says (OUO
/// resizes; it does not cancel), while the knob keeps its meaning for a bracket: there the dead stop's
/// take-profit IS cancelled.
#[test]
fn a_dead_ladder_target_keeps_its_stop_with_the_knob_on_and_a_bracket_keeps_the_knob() {
    let knob = || CoreConfig { oco_cancel_sibling_on_dead_exit: true, ..Default::default() };
    let expire = |c: &mut Core, order_client_id: &OrderClientId| {
        c.dispatch(Ingest::Event(Event::OrderExpired(vike_model::events::OrderExpired {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 0,
        })));
    };
    let mut c = core_of(
        engine_on(Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        knob(),
    );
    let l = filled_ladder(&mut c, "deribit", "X");
    accept(&mut c, &l[2]);
    expire(&mut c, &l[2]);
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "the stop stands: {:?}",
        c.hot.engine.client.cancels
    );
    assert!(c.book_named(&l[1]) && !c.book_named(&l[2]));

    let mut c = core_of(
        engine_on(Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        knob(),
    );
    let b = c.apply_intent(
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: vike_model::Venue::Deribit,
            symbol: "X".into(),
            side: 1,
            qty: 2.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        })),
        0,
    );
    feed(&mut c, fill_events(&b[0], "deribit", "X", 1, 2.0, 100.0));
    accept(&mut c, &b[1]);
    expire(&mut c, &b[1]);
    assert_eq!(c.hot.engine.client.cancels, vec![b[2].clone()], "the knob cancels the take-profit");
}

/// A spot ladder (a Cash symbol): the stop (the position) and the targets (parts of it) are ONE claim on
/// the holding, so every target is released; a plain sell past the holding is still refused.
#[test]
fn a_spot_ladder_releases_its_targets_and_a_plain_extra_sell_is_still_refused() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    c.hot.engine.account.admit_margin_mode("BTCUSDT", Some(vike_model::MarginMode::Cash));
    let l = filled_ladder(&mut c, "binance", "BTCUSDT");
    let sent: Vec<OrderClientId> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
        .collect();
    assert_eq!(
        sent, l,
        "the entry, the stop and every target reached the venue: {:?}",
        c.hot.recent
    );
    assert!(c.hot.engine.linked_exits.is_none(), "the group is cleared after each release");
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        5,
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 5, "the plain sell never reached the venue");
}

/// A client's retry-safe list names every leg's id: the same list sent again places nothing new and is
/// refused whole in a reused id's words; a list naming only some ids is refused at the model's door,
/// with nothing minted or sent.
#[test]
fn a_retried_order_list_with_its_own_ids_places_nothing_new() {
    let ids = ["e1", "s1", "a1", "b1", "c1"];
    let mut c = core_on(Venue::Deribit, "X");
    let order_client_ids = c.apply_intent(named_ladder("deribit", "X", &ids), 0);
    assert_eq!(order_client_ids, ids.map(String::from).to_vec(), "the legs carry the client's ids");
    assert_eq!(c.hot.engine.client.submissions.len(), 1);
    assert!(c.apply_intent(named_ladder("deribit", "X", &ids), 1).is_empty());
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the retry sent nothing");
    assert_eq!(c.cold.held_orders.len(), 4, "and held nothing more");
    let reused = said_notes(&c, &vike_model::RefusalOrderClientIdId::WORDS);
    assert!(reused.iter().any(|r| texts(r).first().is_some_and(|t| t == "e1")), "{reused:?}");
    assert_eq!(refused_whole(&c).len(), 1);

    let mut c = core_on(Venue::Deribit, "X");
    assert!(c.apply_intent(named_ladder("deribit", "X", &ids[..2]), 0).is_empty());
    assert!(c.hot.engine.client.submissions.is_empty() && c.hot.engine.registry.is_empty());
    let some_named = NoteCoreOrder::ListRefused {
        venue: Venue::Deribit,
        symbol: "X".into(),
        refusal: vike_model::RefusalOrderList::SomeLegIdsNamed { named: 2, legs: 5 },
    };
    let refused = said_notes(&c, &[NoteCoreOrderId::ListRefused.word()]);
    assert_eq!(
        refused,
        [some_named.error_code()],
        "every leg's order id or none: {:?}",
        c.hot.recent
    );
    // Its typed twin (`note_group`): refused whole on its venue before any id was taken, so naming no leg.
    let notes = c.cold.group_notes.as_deref().unwrap_or_default();
    let [note] = notes else { panic!("one typed note: {notes:?}") };
    assert_eq!((note.group, note.venue), (vike_model::OrderGroupKind::OrderList, Venue::Deribit));
    assert!(note.legs.is_empty(), "{note:?}");
    let vike_model::OrderGroupVerdict::RefusedWhole {
        refusal: vike_model::RefusalOrderGroup::BrokenList { rule },
    } = &note.verdict
    else {
        panic!("{note:?}")
    };
    assert!(rule.contains("every leg's order id or none"), "{rule}");
    assert_eq!(refused.len(), 1, "{:?}", c.hot.recent);
}

/// One OUO TIE, the same group on every lane: a long of 3 by a limit entry at 100, then a stop of 1 at 95 that shares
/// its fill over two targets of 1.5 at 110 (legs 2 and 3), linking them in `linked`'s order. The stop's fill of 1 at
/// 95 is 15 from each target.
fn ouo_tie(venue: Venue, symbol: &str, linked: [usize; 2]) -> vike_model::OrderList {
    let target = LadderTarget { price: 110.0, qty: 1.5 };
    let mut list = vike_model::build_ladder(&LadderSpec {
        venue,
        symbol: symbol.into(),
        side: 1,
        qty: 3.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        targets: vec![target, target],
        account: None,
    })
    .expect("a valid ladder");
    (list.legs[1].qty, list.legs[1].linked) = (1.0, linked.to_vec());
    list
}

/// SPEC_B's B2: an OUO spend breaks a TIE by the group's `linked` order, never by an id, so the core (its legs by
/// number), the paper book (by key) and the simulator (by handle) give ONE answer for one group. The targets are
/// `ouo-a9` and `ouo-a10`: text puts `…a10` first and the simulator's handles sort as placed, so in one of the two
/// runs each lane's former text tie-break spent the other target.
#[test]
fn an_ouo_tie_spends_the_first_linked_target_on_the_core_the_paper_book_and_the_simulator() {
    use vike_marketdata::Bar;
    use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

    /// Places the group on the simulator's first bar.
    struct Place(Option<vike_model::OrderList>);
    impl vike_model::Strategy<OrderBrokerSimulator> for Place {
        fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
            if let Some(list) = self.0.take() {
                assert_eq!(ctx.submit_group(&list).len(), 4, "placed whole: {:?}", ctx.dropped);
            }
        }
    }

    let ids = ["ouo-e", "ouo-s", "ouo-a9", "ouo-a10"];
    let flat = Bar::ohlcv(1_000, 100.0, 100.0, 100.0, 100.0, 100.0);
    let entry_bar = Bar::ohlcv(2_000, 100.0, 100.0, 99.0, 100.0, 100.0); // the entry at 100
    let stop_bar = Bar::ohlcv(3_000, 100.0, 101.0, 94.0, 96.0, 100.0); // the stop at 95, no target
    for (linked, want) in [([2, 3], [0.5, 1.5]), ([3, 2], [1.5, 0.5])] {
        // the core, on a venue that resizes in place
        let mut list = ouo_tie(Venue::Deribit, "X", linked);
        for (leg, id) in list.legs.iter_mut().zip(ids) {
            leg.order_client_id = Some(key(id));
        }
        let mut c = core_on(Venue::Deribit, "X");
        let l = c.apply_intent(OrderIntent::OrderList(Box::new(list)), 0);
        feed(&mut c, fill_events(&l[0], "deribit", "X", 1, 3.0, 100.0));
        accept(&mut c, &l[2]);
        accept(&mut c, &l[3]);
        feed(&mut c, fill_events(&l[1], "deribit", "X", -1, 1.0, 95.0));
        assert!(c.hot.engine.client.cancels.is_empty(), "{:?}", c.hot.engine.client.cancels);
        let modifies = &c.hot.engine.client.modifies;
        let on_core = [&l[2], &l[3]].map(|t| {
            let last = modifies.iter().rev().find(|m| m.0 == t.as_str());
            last.map_or(1.5, |m| m.1.expect("a size"))
        });

        // the paper book
        let table = vike_order_sessions::test_support::table();
        let list = ouo_tie(Venue::Sim, "BTCUSDT", linked);
        let keys = vike_order_sessions::test_support::keys(&ids);
        let mut p = vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
        for r in vike_model::build_order_list(&list, &keys, &table).expect("a valid list") {
            p.submit(&r, &table).expect("rests");
        }
        p.on_bar(&entry_bar);
        p.on_bar(&stop_bar);
        let events: Vec<Event> = std::iter::from_fn(|| p.poll_events()).collect();
        assert!(!events.iter().any(|e| matches!(e, Event::OrderCanceled(_))), "{events:?}");
        let on_paper = [keys[2], keys[3]].map(|t| {
            let resized = events.iter().rev().find_map(|e| match e {
                Event::OrderModified(m) if m.order_client_id == t => m.new_qty,
                _ => None,
            });
            resized.unwrap_or(1.5)
        });

        // the simulator
        let bars = vec![flat.clone(), entry_bar.clone(), stop_bar.clone()];
        let place = Place(Some(ouo_tie(Venue::Sim, "BTCUSDT", linked)));
        let config = StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() };
        let mut sim = StrategyEngine::new(vec![("BTCUSDT".to_string(), bars)], place, config);
        sim.run();
        let mut resting: Vec<(u64, f64)> =
            sim.core.pending_of("BTCUSDT").iter().map(|o| (o.qid, o.size)).collect();
        resting.sort_by_key(|r| r.0); // the legs' numbers in placing order: the two targets
        let on_sim: Vec<f64> = resting.iter().map(|r| r.1).collect();

        assert_eq!(
            (on_core, on_paper, on_sim),
            (want, want, want.to_vec()),
            "linked {linked:?}: one answer on every lane, the first linked target spent"
        );
    }
}
