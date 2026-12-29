//! A bracket names its account: `OrderBracket::account`, and the release of its exits onto that engine.

use super::*;
use vike_order_sessions::OrderSessions;

// ---------------------------------------------------------------------------------------------
// **A BRACKET NAMES ITS ACCOUNT** — `OrderBracket::account`, and `lower_bracket` reading it the way
// `lower_submit` reads `OrderRequest::account`. Before the field a bracket on a venue that runs two
// engines (a lane twin beside the spot engine, or a labelled account) could only be refused as
// ambiguous, whatever the sender meant.
// ---------------------------------------------------------------------------------------------

/// ⚠ **THE HEADLINE.** A bracket naming `ALT` on the two-account venue reaches `binance#ALT` and only
/// it: the OTO entry is live there, both exits are HELD, and every leg is recorded against ALT's
/// engine so the release and any cancel find it again.
#[test]
fn a_bracket_naming_an_account_reaches_the_named_engine_and_only_it() {
    let mut core = ticket_core();
    let order_client_ids =
        core.apply_intent(OrderIntent::Bracket(Box::new(bracket_for(Some(alt())))), 1);

    assert_eq!(
        order_client_ids.len(),
        3,
        "entry + stop-loss + take-profit minted: {order_client_ids:?}"
    );
    assert_eq!(refusal_note(&core), None, "a named account is not ambiguous");
    assert_eq!(core.engine(1).client.submissions.len(), 1, "only the OTO entry is live, on `ALT`");
    assert_eq!(
        core.engine(1).client.submissions[0].order_client_id,
        vike_order_sessions::test_support::key(order_client_ids[0].as_str())
    );
    assert_eq!(core.engine(1).client.submissions[0].account, Some(alt()), "the leg carries it");
    assert_eq!(submitted_anywhere(&core), 1, "exactly one book, never a fan-out");
    assert_eq!(core.engine(0).client.submissions.len(), 0, "the default account saw nothing");
    assert_eq!(core.cold.held_orders.len(), 2, "both protective exits are held, off the venue");
    for order_client_id in &order_client_ids {
        assert_eq!(
            core.row_of_name(order_client_id),
            Some(1),
            "{order_client_id} is recorded against `ALT`'s engine"
        );
    }
}

/// `DEFAULT` names the unlabelled account: it reaches engine 0 of the two-account venue rather than
/// minting `binance#DEFAULT` and refusing (the payload-side rule, one verb over).
#[test]
fn a_bracket_naming_default_reaches_the_unlabelled_account_of_a_two_account_venue() {
    let mut core = ticket_core();
    let order_client_ids =
        core.apply_intent(OrderIntent::Bracket(Box::new(bracket_for(Some(default_account())))), 1);

    assert_eq!(
        order_client_ids.len(),
        3,
        "`DEFAULT` names a book, so it is never ambiguous: {order_client_ids:?}"
    );
    assert_eq!(refusal_note(&core), None);
    assert_eq!(core.engine(0).client.submissions.len(), 1, "the unlabelled engine got the entry");
    assert_eq!(core.engine(1).client.submissions.len(), 0, "…and `ALT` did not");
}

/// A bracket naming NOTHING keeps today's refusal, on the very core that just routed a named one:
/// the resolution must not disarm the ambiguity gate for the account-less spec.
#[test]
fn a_bracket_naming_nothing_still_refuses_beside_a_routed_one() {
    let mut core = ticket_core();
    let named = core.apply_intent(OrderIntent::Bracket(Box::new(bracket_for(Some(alt())))), 1);
    assert_eq!(named.len(), 3, "the named bracket routed");

    let bare = core.apply_intent(OrderIntent::Bracket(Box::new(bracket_for(None))), 2);
    assert!(bare.is_empty(), "…and the account-LESS one is refused before the mint: {bare:?}");
    let note = refusal_note(&core).expect("the ring must say so");
    assert_eq!(note, ambiguous("bracket"), "the existing refusal: both books, and how many");
    assert_eq!(submitted_anywhere(&core), 1, "only the named bracket's entry ever reached a book");
}

/// ⚠ **An unheld account is refused BY NAME and mints nothing**, on both cores: the two-account one
/// (where the ambiguity gate would have said something else) and the SINGLE-account one, where the
/// gate is silent and `route_of`'s `sole_account_of` fallback would answer engine 0 — the one book
/// the node has, traded on a typo.
#[test]
fn a_bracket_naming_an_unheld_account_is_refused_in_words_and_mints_nothing() {
    let nosuch = AccountLabel::parse("NOSUCH").expect("a legal label");
    for (what, mut core) in
        [("two-account", ticket_core()), ("single-account", single_account_core())]
    {
        let spec = bracket_for(Some(nosuch));
        let order_client_ids = core.apply_intent(OrderIntent::Bracket(Box::new(spec)), 1);

        assert!(
            order_client_ids.is_empty(),
            "{what}: refused before the mint: {order_client_ids:?}"
        );
        assert_eq!(submitted_anywhere(&core), 0, "{what}: nothing reached any venue client");
        assert!(core.cold.held_orders.is_empty(), "{what}: no exit was held either");
        let note = refusal_note(&core).unwrap_or_else(|| panic!("{what}: the refusal is SAID"));
        assert_eq!(note, unheld("bracket", CANON, nosuch), "{what}: names the verb and the book");
        // Its typed twin (`note_group_unminted`): the bracket, refused whole on its venue for the account it names,
        // naming no leg.
        let [typed] = core.cold.group_notes.as_deref().unwrap_or_default() else {
            panic!("{what}: one typed note: {:?}", core.cold.group_notes)
        };
        assert_eq!(
            (typed.group, typed.venue),
            (vike_model::OrderGroupKind::Bracket, CANON),
            "{what}"
        );
        assert!(typed.legs.is_empty(), "{what}: {typed:?}");
        let refused = vike_model::OrderGroupVerdict::RefusedWhole {
            refusal: vike_model::RefusalOrderGroup::AccountNotHeld { account: "NOSUCH".into() },
        };
        assert_eq!(typed.verdict, refused, "{what}");
    }
}

/// Feed `core` the venue's full fill of the bracket entry `order_client_id` (`OrderSubmitted`, `OrderAccepted`, `Fill`,
/// `OrderFilled`, as a real adapter delivers it). The events find their engine by the `order_client_id_venue` row
/// `lower_bracket` recorded, and the `OrderFilled` releases the held exits.
fn fill_entry(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &OrderClientId,
) {
    use vike_model::events::{
        Event, FillEvent, OrderAccepted, OrderFilled, OrderSubmitted, PositionSide, TradeId,
    };
    let fill = FillEvent {
        trade_id: TradeId::prefixed("t-", order_client_id),
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: CANON,
        symbol: SYMBOL.into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(100.0),
        position_side: PositionSide::Both,
    };
    for event in [
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 0,
        }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            venue_order_id: Some(format!("v-{order_client_id}").into()),
            timestamp: 0,
        }),
        Event::Fill(fill.clone()),
        Event::OrderFilled(OrderFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            fill,
            timestamp: 0,
        }),
    ] {
        core.dispatch(Ingest::Event(event));
    }
}

/// The order-client-ids engine `index`'s client was handed.
fn sent_to(core: &CoreThread<RecordingClient<OrderSessions>>, index: usize) -> Vec<OrderClientId> {
    core.engine(index)
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
        .collect()
}

/// ⚠ **The release is the moment the caller that knew the account is long gone.** A bracket on `ALT`
/// whose entry fills releases BOTH exits onto `ALT`'s client and not the default account's — the
/// `order_client_id_venue` row `lower_bracket` recorded is what `submit_resolved` reads — and the released
/// legs still carry the account they were built with.
#[test]
fn a_labelled_brackets_entry_fill_releases_both_exits_onto_the_labelled_engine() {
    let mut core = ticket_core();
    let order_client_ids =
        core.apply_intent(OrderIntent::Bracket(Box::new(bracket_for(Some(alt())))), 1);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    assert_eq!(core.engine(1).client.submissions.len(), 1, "only the entry is live pre-fill");

    fill_entry(&mut core, &entry);

    let alt_sent = sent_to(&core, 1);
    assert!(
        alt_sent.contains(&stop_loss) && alt_sent.contains(&take_profit),
        "both exits on `ALT`: {alt_sent:?}"
    );
    assert_eq!(core.engine(0).client.submissions.len(), 0, "NOT one on the default account's book");
    assert!(core.cold.held_orders.is_empty(), "nothing left held once the parent filled");
    assert!(
        core.engine(1).client.submissions.iter().all(|r| r.account == Some(alt())),
        "every leg that reached `ALT`'s client carries the account"
    );
}

/// ⚠ **A named bracket on ENGINE ZERO is recorded too, because engine 0 is not always the default account.**
/// `lower_bracket` used to record its order client ids in `order_client_id_venue` only for a non-primary engine, and the release's
/// fallback (`held_release_engine`) re-derives the engine from the VENUE when nothing is recorded: the venue's
/// DEFAULT engine. On a node booted with `binance#ALT` as engine 0 (the default account inactive) that later
/// starts the default account at index 1, a bracket naming `ALT` filled its entry on ALT and sent BOTH
/// reduce-only exits to the default engine, which holds no position, leaving ALT naked. Here ALT is engine 0,
/// the default account is engine 1, and everything stays on ALT.
#[test]
fn a_named_bracket_on_engine_zero_releases_its_exits_onto_engine_zero_not_the_default_account() {
    let mut core = core_of(
        engine("binance#ALT", 1_000.0),
        vec![(2_000.0, engine(CANON.word(), 2_000.0))],
        CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() },
    );
    assert!(core.rare & RARE_MULTI_ACCOUNT != 0, "two engines of one exchange");
    let order_client_ids =
        core.apply_intent(OrderIntent::Bracket(Box::new(bracket_for(Some(alt())))), 1);
    assert_eq!(
        order_client_ids.len(),
        3,
        "the named bracket routed to engine 0: {order_client_ids:?}"
    );
    assert_eq!(core.engine(0).client.submissions.len(), 1, "the entry is live on `ALT`, engine 0");
    for order_client_id in &order_client_ids {
        assert_eq!(
            core.row_of_name(order_client_id),
            Some(0),
            "{order_client_id} is recorded against engine 0"
        );
    }
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());

    fill_entry(&mut core, &entry);

    let alt_sent = sent_to(&core, 0);
    assert!(
        alt_sent.contains(&stop_loss) && alt_sent.contains(&take_profit),
        "both exits on ALT: {alt_sent:?}"
    );
    assert_eq!(core.engine(1).client.submissions.len(), 0, "NOT one on the default account's book");
    assert!(core.cold.held_orders.is_empty(), "nothing left held once the parent filled");
}

/// …and the same for the UNLABELLED account named `DEFAULT` while it is engine 0 (the shape every box has
/// today): the exits are released onto it and the labelled engine beside it sees nothing.
#[test]
fn a_bracket_naming_default_on_engine_zero_releases_its_exits_onto_engine_zero() {
    let mut core = ticket_core();
    let order_client_ids =
        core.apply_intent(OrderIntent::Bracket(Box::new(bracket_for(Some(default_account())))), 1);
    assert_eq!(order_client_ids.len(), 3, "{order_client_ids:?}");
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());

    fill_entry(&mut core, &entry);

    let sent = sent_to(&core, 0);
    assert!(
        sent.contains(&stop_loss) && sent.contains(&take_profit),
        "both exits on the default account: {sent:?}"
    );
    assert_eq!(core.engine(1).client.submissions.len(), 0, "`ALT` saw nothing");
}
