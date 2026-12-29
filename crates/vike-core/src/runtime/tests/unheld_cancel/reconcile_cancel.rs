//! `recon cancel <id>` (decision 0196): one demo-only cancel, sent where the row's order rests.

use super::*;
use crate::runtime::test_support::said_notes;
use vike_order_sessions::OrderSessions;

// ---- `recon cancel <id>` (decision 0196, rule (b)): one explicit, demo-only, operator-only cancel --

/// A core whose one account is a DEMO one, the only tier the verb works on (`engine_on` seeds `paper`).
fn demo_core() -> CoreThread<RecordingClient<OrderSessions>> {
    let mut engine = engine_on(VENUE, SYMBOL, RecordingClient::<OrderSessions>::default());
    engine.set_tier(vike_model::AccountTier::Demo);
    core_of(engine, Vec::new(), CoreConfig::default())
}

fn cancel_row(c: &mut CoreThread<RecordingClient<OrderSessions>>, id: u64) {
    c.dispatch(Ingest::Command(Command::CancelReconcileOrder(id)));
}

/// The refusals the ring says of row `id` (every `NoteCoreReconCancel` but `Sent`, its first param the row), by id
/// and params.
fn refusals_of<C: ExecutionClient>(c: &CoreThread<C>, id: u64) -> Vec<vike_errors::ErrorCode> {
    let sent = NoteCoreReconCancelId::Sent.word();
    let refusals: Vec<&str> =
        NoteCoreReconCancelId::WORDS.iter().copied().filter(|w| *w != sent).collect();
    said_notes(c, &refusals)
        .into_iter()
        .filter(|code| code.params().first() == Some(&vike_errors::ParamValue::Uint(id)))
        .collect()
}

/// The cancels the ring says it SENT ([`NoteCoreReconCancel::Sent`]).
fn sent_said<C: ExecutionClient>(c: &CoreThread<C>) -> Vec<vike_errors::ErrorCode> {
    said_notes(c, &[NoteCoreReconCancelId::Sent.word()])
}

/// The cancel SENT for row `id` to `VENUE` for `order`, as the core says it: the row's account and its words.
fn sent<C: ExecutionClient>(c: &CoreThread<C>, id: u64, order: &str) -> vike_errors::ErrorCode {
    let held = &c.cold.reconcile_alerts[&id];
    NoteCoreReconCancel::Sent {
        row: id,
        venue: VENUE,
        order: oid(order),
        account: held.route_key,
        detail: held.detail.clone(),
    }
    .error_code()
}

/// The refusal of row `id` as the core says it.
fn refused(note: NoteCoreReconCancel) -> vike_errors::ErrorCode {
    note.error_code()
}

/// FOUND: one cancel goes to the account's client for the order client id the row carries, the registry order and
/// the other row are not touched, and nothing is folded or removed (the next pass clears the row).
#[test]
#[traced_test]
fn a_reconcile_cancel_sends_one_cancel_for_the_rows_order_client_id_and_folds_nothing() {
    let mut c = demo_core();
    rest(&mut c, "r1");
    let rows = hold(&mut c, vec![venue_order("v-1", "b6lim"), venue_order("v-2", "b6lim2")]);
    assert_eq!(rows.len(), 2, "premise");
    let id = *rows
        .iter()
        .find(|id| {
            c.cold.reconcile_alerts[*id]
                .reported_order
                .as_ref()
                .is_some_and(|order| order.order_client_id == key("b6lim"))
        })
        .expect("the b6lim row");

    cancel_row(&mut c, id);

    assert_eq!(
        c.hot.engine.client.cancel_intents,
        vec![("b6lim".to_string(), OrderCancelIntent::Unspecified)],
        "ONE cancel, for the named row's order client id; the registry order r1 and the b6lim2 row are untouched"
    );
    let said = sent_said(&c);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    assert_eq!(said[0], sent(&c, id, "b6lim"), "says how to tell it failed (the `Sent` sentence)");
    for row in &rows {
        assert!(c.cold.reconcile_alerts.contains_key(row), "row #{row} is not removed here");
    }
    assert!(
        c.hot.engine.registry.get(&key("r1")).is_some_and(|mo| mo.status.is_live()),
        "the registry order is untouched"
    );
    assert!(logs_contain("reconcile cancel SENT"), "a line on the confirm-verdict target");
}

/// An id no row carries (cleared by a later pass, or from before the restart) sends nothing.
#[test]
fn a_reconcile_cancel_of_an_unknown_id_is_refused() {
    let mut c = demo_core();

    cancel_row(&mut c, 12345);

    let said = refusals_of(&c, 12345);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    assert_eq!(said[0], refused(NoteCoreReconCancel::NoRow { row: 12345 }));
    assert!(c.hot.engine.client.cancels.is_empty());
}

/// `paper` has no venue order and `live` is the owner's call: both refused, with the tier in the words.
#[test]
fn a_reconcile_cancel_is_refused_off_a_demo_account() {
    for tier in [vike_model::AccountTier::Paper, vike_model::AccountTier::Live] {
        let mut c = core();
        c.hot.engine.set_tier(tier);
        let rows = hold(&mut c, vec![venue_order("v-1", "b6lim")]);
        assert_eq!(rows.len(), 1, "{tier:?}: premise");

        cancel_row(&mut c, rows[0]);

        let said = refusals_of(&c, rows[0]);
        assert_eq!(said.len(), 1, "{tier:?}: {:?}", c.hot.recent);
        let account = c.cold.reconcile_alerts[&rows[0]].route_key;
        assert_eq!(
            said[0],
            refused(NoteCoreReconCancel::NotDemo { row: rows[0], account, tier: tier.as_str() }),
            "the tier in the note"
        );
        assert!(c.hot.engine.client.cancels.is_empty(), "{tier:?}: nothing sent");
    }
}

/// A row with no order client id (IG, FXCM and Polymarket report none; a UI order on Hyperliquid has none either)
/// carries no id the venue can cancel by: refused, nothing sent.
#[test]
fn a_reconcile_cancel_of_a_row_without_a_usable_id_is_refused() {
    let mut c = demo_core();
    let mut none = venue_order("v-1", "x");
    none.order_client_id = None;
    let rows = hold(&mut c, vec![none]);
    assert_eq!(rows.len(), 1, "premise");

    cancel_row(&mut c, rows[0]);

    let said = refusals_of(&c, rows[0]);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    assert_eq!(said[0], refused(NoteCoreReconCancel::NoOrderId { row: rows[0] }));
    assert!(c.hot.engine.client.cancels.is_empty(), "nothing sent");
}

/// Hyperliquid's own 128-bit hex `cloid` (`0x` and 32 hex digits, the digest of our order client id) is the id such
/// a row prints, and it is SENT AS PRINTED: this core names no venue and does not second-guess the
/// shape, the bridge reads it back as the venue's `cloid` (and refuses on its own when the account does
/// not list it). The registry order beside it is untouched.
#[test]
fn a_reconcile_cancel_of_a_hex_shaped_id_is_sent_as_printed() {
    const HEX: &str = "0xb395aaaab395aaaab395aaaab395aaaa";
    let mut c = demo_core();
    rest(&mut c, "r1");
    let rows = hold(&mut c, vec![venue_order("v-2", HEX)]);
    assert_eq!(rows.len(), 1, "premise");

    cancel_row(&mut c, rows[0]);

    assert_eq!(
        c.hot.engine.client.cancel_intents,
        vec![(HEX.to_string(), OrderCancelIntent::Unspecified)],
        "ONE cancel, for the id exactly as the row prints it"
    );
    let said = sent_said(&c);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    assert_eq!(said[0], sent(&c, rows[0], HEX), "the id exactly as the row prints it");
    assert!(refusals_of(&c, rows[0]).is_empty(), "{:?}", c.hot.recent);
}

/// The verb is for orders the registry does NOT hold: a row whose id now rests in a registry is
/// refused, so this path can never cancel a registry order behind the engine's back.
#[test]
fn a_reconcile_cancel_never_touches_an_order_the_registry_holds() {
    let mut c = demo_core();
    let rows = hold(&mut c, vec![venue_order("v-1", "b6lim")]);
    assert_eq!(rows.len(), 1, "premise");
    rest(&mut c, "b6lim");

    cancel_row(&mut c, rows[0]);

    let said = refusals_of(&c, rows[0]);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    assert_eq!(
        said[0],
        refused(NoteCoreReconCancel::RegistryHolds { row: rows[0], order: oid("b6lim") })
    );
    assert!(c.hot.engine.client.cancels.is_empty(), "{:?}", c.hot.engine.client.cancels);
}

/// The verb cancels the venue order of an `UnknownOrder` row and nothing else: a `MissingFill` row's
/// id is refused (`recon confirm` resolves that kind).
#[test]
fn a_reconcile_cancel_of_a_row_of_another_kind_is_refused() {
    let mut c = demo_core();
    let mut p = pass(Vec::new());
    p.fills = vec![vike_model::FillReport {
        venue: VENUE,
        symbol: SYMBOL.into(),
        trade_id: "t1".into(),
        venue_order_id: "v9".into(),
        order_client_id: None,
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Taker,
        timestamp: 5,
    }];
    c.reconcile_reports(p.clone());
    c.reconcile_reports(p);
    let id = c
        .cold
        .reconcile_alerts
        .iter()
        .find(|(_, h)| h.kind == ReconcileDivergenceKind::MissingFill)
        .map(|(&id, _)| id)
        .expect("premise: a held MissingFill row");

    cancel_row(&mut c, id);

    let said = refusals_of(&c, id);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    assert_eq!(
        said[0],
        refused(NoteCoreReconCancel::NotUnknownOrder { row: id, kind: "MissingFill" })
    );
    assert!(c.hot.engine.client.cancels.is_empty());
}

// ---- `recon cancel` tells the client WHERE the row's order rests, before it cancels it -----------
//
// The defect: a per-symbol router bridge (binance, bybit, okx: `VenueRestPerSymbol` over `OrderClientIdSymbols`) learns a
// foreign order's symbol only from its own submit or from `adopt_restored`. `recon cancel` named an order client id the
// registry does not hold, so the router never heard it: on an admitted symbol that is NOT the mounted one the
// cancel went to the MOUNTED symbol, the venue answered "unknown order", the bridge swallowed that as "already
// gone", and the verb said SENT while the order kept resting. The fix teaches the client the row's symbol first
// (`row_symbol_is_taught` says for which venues), so the cancel lands where the order rests.

use std::collections::{HashMap, HashSet, VecDeque};
use vike_execution::ExecutionClient;
use vike_model::events::{CancelCause, Event, OrderCanceled};

use super::refusals::row_symbol_is_taught;

const ETH: &str = "ETHUSDT";

/// What a per-symbol router bridge does with a cancel, over a fake venue book. The router knows an order client id's
/// symbol only from `adopt_restored` here (a submit would fill it too, and this core submitted nothing);
/// every other order client id goes to the MOUNTED symbol, where the venue's "unknown order" is swallowed as "already
/// gone" and still reported as `OrderCanceled` (`crates/bridges/binance/src/execution/rest/per_symbol.rs` and its bybit and
/// okx twins; measured by the bridges' own repro tests).
struct RouterClient {
    mounted: String,
    taught: HashMap<OrderClientId, String>,
    /// The fake venue's resting orders, `(symbol, order client id)`.
    book: Vec<(String, String)>,
    /// Every cancel as the venue received it, `(symbol, order client id, found)`.
    wire: Vec<(String, String, bool)>,
    events: VecDeque<Event>,
}

impl RouterClient {
    fn new(mounted: &str, book: &[(&str, &str)]) -> Self {
        Self {
            mounted: mounted.into(),
            taught: HashMap::new(),
            book: book.iter().map(|(s, c)| (s.to_string(), c.to_string())).collect(),
            wire: Vec::new(),
            events: VecDeque::new(),
        }
    }
}

impl ExecutionClient for RouterClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        _request: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn cancel(
        &mut self,
        key: vike_model::orders::client_id::OrderIdKey,
        sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        let order_client_id = &sessions.render(key);
        let symbol = self.taught.get(order_client_id).unwrap_or(&self.mounted).clone();
        let at = self.book.iter().position(|(s, c)| *s == symbol && c == order_client_id);
        self.wire.push((symbol, order_client_id.to_string(), at.is_some()));
        if let Some(i) = at {
            self.book.remove(i);
        }
        // Found or swallowed as gone: the lane reports the same `OrderCanceled`.
        self.events.push_back(Event::OrderCanceled(OrderCanceled {
            order_client_id: key,
            timestamp: 0,
            error: None,
            cause: CancelCause::Acked,
            filled_qty: None,
        }));
        Ok(())
    }
    fn adopt_restored(
        &mut self,
        orders: &[vike_execution::RestoredOrder],
        _sessions: &std::sync::Arc<OrderSessions>,
    ) {
        for o in orders {
            self.taught.insert(
                vike_order_sessions::test_support::name(o.order_client_id),
                o.symbol.clone(),
            );
        }
    }
    fn poll_events(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
}

/// A DEMO core over one engine of `venue` mounted on `symbol`.
fn demo_core_of<C: ExecutionClient<Sessions = vike_order_sessions::OrderSessions>>(
    venue: Venue,
    symbol: &str,
    client: C,
) -> CoreThread<C> {
    let mut engine = engine_on(venue, symbol, client);
    engine.set_tier(vike_model::AccountTier::Demo);
    core_of(engine, Vec::new(), CoreConfig::default())
}

/// A resting order of `venue` on `symbol`, as that venue's open-order read reports it.
fn resting(venue: &str, symbol: &str, venue_id: &str, order_client_id: &str) -> OrderStatusReport {
    OrderStatusReport {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        symbol: symbol.into(),
        ..venue_order(venue_id, order_client_id)
    }
}

/// Two quarantine passes in a row of `venue` over `orders`; the id of the one held `UnknownOrder` row they raise.
fn hold_row<C: ExecutionClient>(
    c: &mut CoreThread<C>,
    venue: &str,
    orders: Vec<OrderStatusReport>,
) -> u64 {
    let mut p = pass(orders);
    p.venue = vike_model::Venue::from_word(venue).expect("a roster venue");
    c.reconcile_reports(p.clone());
    c.reconcile_reports(p);
    let rows: Vec<u64> = c
        .cold
        .reconcile_alerts
        .iter()
        .filter(|(_, h)| h.kind == ReconcileDivergenceKind::UnknownOrder)
        .map(|(&id, _)| id)
        .collect();
    assert_eq!(rows.len(), 1, "premise: ONE held UnknownOrder row, got {rows:?}");
    rows[0]
}

fn reconcile_cancel<C: ExecutionClient>(c: &mut CoreThread<C>, id: u64) {
    c.dispatch(Ingest::Command(Command::CancelReconcileOrder(id)));
}

/// THE DEFECT, end to end: a row on an admitted symbol that is not the mounted one. The cancel must reach
/// the row's own symbol and the venue must lose the order. RED before the fix: the router sent it to the
/// mounted symbol, the venue found nothing there, and the order kept resting under a SENT note.
#[test]
fn a_reconcile_cancel_of_a_row_on_another_symbol_reaches_that_symbol() {
    let mut c = demo_core_of(VENUE, SYMBOL, RouterClient::new(SYMBOL, &[(ETH, "b6eth")]));
    let id = hold_row(&mut c, VENUE.word(), vec![resting(VENUE.word(), ETH, "v-1", "b6eth")]);

    reconcile_cancel(&mut c, id);

    assert_eq!(
        c.hot.engine.client.wire,
        vec![(ETH.to_string(), "b6eth".to_string(), true)],
        "the venue got the cancel on the row's own symbol and found the order there"
    );
    assert!(c.hot.engine.client.book.is_empty(), "the order is gone at the venue");
    assert_eq!(sent_said(&c), vec![sent(&c, id, "b6eth")]);
    assert!(
        c.cold.reconcile_alerts.contains_key(&id),
        "the row stays until a later pass no longer raises it"
    );
}

/// PRESERVE: a venue "not found" on the RIGHT symbol (the order filled or went away between the pass and
/// the cancel) still reads as gone, exactly as the bridges read it: the cancel was SENT, the lane's
/// `OrderCanceled` reaches the core, and the core folds nothing for an order client id no registry holds.
#[test]
fn a_venue_not_found_on_the_rows_symbol_still_reads_as_gone_and_folds_nothing() {
    let mut c = demo_core_of(VENUE, SYMBOL, RouterClient::new(SYMBOL, &[(ETH, "b6eth")]));
    let id = hold_row(&mut c, VENUE.word(), vec![resting(VENUE.word(), ETH, "v-1", "b6eth")]);
    c.hot.engine.client.book.clear(); // it filled after the pass

    reconcile_cancel(&mut c, id);

    assert_eq!(
        c.hot.engine.client.wire,
        vec![(ETH.to_string(), "b6eth".to_string(), false)],
        "the cancel reached the row's symbol and the venue answered not-found there"
    );
    assert!(
        c.hot.engine.client.events.is_empty(),
        "the lane's OrderCanceled was pumped through the core"
    );
    assert_eq!(
        c.hot.engine.events_dropped_order_unknown, 1,
        "dropped as an event of an unknown order client id, as before"
    );
    assert!(c.hot.engine.registry.is_empty(), "nothing was registered or folded");
    assert_eq!(sent_said(&c), vec![sent(&c, id, "b6eth")], "{:?}", c.hot.recent);
    assert!(c.cold.reconcile_alerts.contains_key(&id));
}

/// PRESERVE: a row on the MOUNTED symbol cancels exactly as before (the teaching names the symbol the
/// router would have picked anyway).
#[test]
fn a_reconcile_cancel_of_a_row_on_the_mounted_symbol_is_unchanged() {
    let mut c = demo_core_of(VENUE, SYMBOL, RouterClient::new(SYMBOL, &[(SYMBOL, "b6btc")]));
    let id = hold_row(&mut c, VENUE.word(), vec![resting(VENUE.word(), SYMBOL, "v-1", "b6btc")]);

    reconcile_cancel(&mut c, id);

    assert_eq!(
        c.hot.engine.client.wire,
        vec![(SYMBOL.to_string(), "b6btc".to_string(), true)],
        "one cancel, on the mounted symbol, found"
    );
    assert!(c.hot.engine.client.book.is_empty());
    assert_eq!(sent_said(&c), vec![sent(&c, id, "b6btc")]);
    assert!(refusals_of(&c, id).is_empty(), "{:?}", c.hot.recent);
}

/// PRESERVE (the guard that found the regression): Hyperliquid's row prints the venue's own hashed `cloid`,
/// which `adopt_restored` would seed as if it were an order client id and make the bridge hash a second time instead of
/// sending the wire path `recon cancel` was proven on. The pair is NEVER taught there; the cancel is sent as
/// printed, exactly as before. The same for the venues whose restore is off: aster here (ctrader until its row
/// opened), and every other one by `the_teaching_reaches_...` below (the two tables).
#[test]
fn a_venue_that_hashes_the_id_or_does_not_restore_is_never_taught_the_row() {
    const HEX: &str = "0xb395aaaab395aaaab395aaaab395aaaa";
    for (venue, symbol, order_client_id) in
        [(Venue::Hyperliquid, "BTC", HEX), (Venue::Aster, "BTCUSDT.P", "b6asterlim")]
    {
        let mut c = demo_core_of(venue, symbol, RecordingClient::<OrderSessions>::default());
        let id = hold_row(
            &mut c,
            venue.word(),
            vec![resting(venue.word(), symbol, "v-1", order_client_id)],
        );

        reconcile_cancel(&mut c, id);

        assert!(c.hot.engine.client.adopted.is_empty(), "{venue}: nothing is taught");
        assert_eq!(
            c.hot.engine.client.cancel_intents,
            vec![(order_client_id.to_string(), OrderCancelIntent::Unspecified)],
            "{venue}: the cancel is sent as printed, as before"
        );
    }
}

/// The venues the teaching DOES reach, by the two tables it reads (so a table flip moves this test, not a
/// hidden list): the restore is open and the report echoes our order client id.
#[test]
fn the_teaching_reaches_the_venues_whose_restore_is_open_and_whose_reports_echo_the_order_client_id()
 {
    let mut taught: Vec<&str> = vike_model::VENUES
        .iter()
        .copied()
        .filter(|v| row_symbol_is_taught(vike_model::Venue::from_word(v).unwrap()))
        .collect();
    taught.sort_unstable();
    // alpaca since its restore row opened (RISK-3): the verb teaches `submitted_symbols` first, as wanted;
    // ctrader since its own opened: the taught id is one its bridge then reads as ours on a label, as wanted
    assert_eq!(
        taught,
        vec!["alpaca", "binance", "bybit", "ctrader", "deribit", "ibkr", "oanda", "okx"],
        "{taught:?}"
    );
}

/// The REAL raise path hands the held row the reported order as a TYPE (decision 0301): the order client id and the
/// symbol it rests on, whatever the symbol's shape, never read back out of the row's words. A report that carries no
/// order client id gives the row none (the verb then refuses).
#[test]
fn the_held_row_carries_the_reported_order_whatever_the_symbol() {
    for symbol in [ETH, "EUR/USD", "AAPL.SMART.USD", "HYPE/USDC", "BTCUSDT.P"] {
        let mut c = core();
        let id = hold_row(&mut c, VENUE.word(), vec![resting(VENUE.word(), symbol, "v-1", "b6x")]);
        let order =
            c.cold.reconcile_alerts[&id].reported_order.as_ref().expect("the report's order");
        assert_eq!(
            (
                vike_order_sessions::test_support::name(order.order_client_id).as_str(),
                order.symbol.as_str()
            ),
            ("b6x", symbol)
        );
    }
    let mut none = resting(VENUE.word(), ETH, "v-1", "x");
    none.order_client_id = None;
    let mut c = core();
    let id = hold_row(&mut c, VENUE.word(), vec![none]);
    assert_eq!(c.cold.reconcile_alerts[&id].reported_order, None, "order_client_id=None");
}

/// The journal-recovery twin: an operator's confirm of a `JournalDivergence` re-registers the lost order
/// into the registry (`reregister_orders`) and now tells the client where it rests, as the restore does.
#[test]
fn a_confirmed_journal_divergence_tells_the_client_where_each_order_rests() {
    for (venue, symbol, taught) in [(VENUE, ETH, true), (Venue::Hyperliquid, "BTC", false)] {
        let config = CoreConfig {
            journal_view_provider: Some(Box::new(
                |_venue: &str, _: &Arc<dyn vike_model::orders::client_id::OrderSessionsRender>| {
                    // the journal says c-lost is still LIVE; this core has never heard of it
                    let mut orders = vike_execution::OrderKeyMap::default();
                    orders.insert(
                        vike_order_sessions::test_support::key("c-lost"),
                        OrderStatus::Accepted,
                    );
                    vike_execution::recon::ReconcileJournalView {
                        seen_trade_ids: HashSet::new(),
                        orders,
                    }
                },
            )),
            ..CoreConfig::default()
        };
        let mut engine = engine_on(venue, SYMBOL, RecordingClient::<OrderSessions>::default());
        engine.set_tier(vike_model::AccountTier::Demo);
        let mut c = core_of(engine, Vec::new(), config);
        let mut p = pass(vec![resting(venue.word(), symbol, "v-lost", "c-lost")]);
        p.venue = venue;
        c.reconcile_reports(p.clone());
        c.reconcile_reports(p);
        let id = c
            .cold
            .reconcile_alerts
            .iter()
            .find(|(_, h)| h.kind == ReconcileDivergenceKind::JournalDivergence)
            .map(|(&id, _)| id)
            .unwrap_or_else(|| panic!("{venue}: premise: a held JournalDivergence row"));

        c.confirm_reconcile(id);

        assert!(c.hot.engine.registry.contains_key(&key("c-lost")), "{venue}: re-registered");
        let expected: Vec<vike_execution::RestoredOrder> = if taught {
            vec![vike_execution::RestoredOrder {
                venue_order_id: Some("v-lost".into()),
                ..vike_execution::RestoredOrder::new(key("c-lost"), symbol)
            }]
        } else {
            Vec::new()
        };
        assert_eq!(c.hot.engine.client.adopted, expected, "{venue}");
    }
}
