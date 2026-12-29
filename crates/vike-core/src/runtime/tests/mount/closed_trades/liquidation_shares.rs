//! A FORCED CLOSE in a mount's SHARE (`crate::runtime::closed_trades`'s "What is booked"), white-box over the REAL
//! `dispatch` path: for one event a share takes what the ACCOUNT booked for it, the quantity and the commission. The
//! venue's own liquidation the account holds nothing of (which marks no order `Liquidated` either, delivered once or
//! again), holds less of or was over-told; its commission on an account
//! that converts (decision 0183); the core's own forced closes (an account Flatten's leg, the margin call's close) on
//! such an account, their commission and their value; the line a forced close says when it leaves the account
//! flat and a mount with lots; and the line said when a trade made outside, or an account's first pass, leaves a
//! share over the account.

use super::*;

/// An operator's own ticket, an order no mount minted: a reduce-only market sell of `qty` (lowered past the door,
/// [`unminted`]). Its fill is not the mount's trade (decision 0116), so the mount's lots and its share stay where the
/// account's position moves.
pub(super) fn operator_sells(rig: &mut Rig, qty: f64) {
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..Default::default()
    };
    unminted(rig, req);
}

/// The rig's account's one-way position in the mounted symbol.
fn account_holds(rig: &Rig) -> f64 {
    let both = vike_model::events::PositionSide::Both;
    rig.core.hot.engine.position_size_of_key("BTCUSDT".into(), both)
}

/// **An event the ACCOUNT booked nothing for books nothing in any share**: the operator's ticket closed the account's
/// long (the mount's lots and its share stay), then the venue's liquidation frame arrives for a position the account
/// no longer holds, and the account books nothing for it, not even its commission
/// (`vike_execution::Account::apply_liquidation`). The mount's share and its closed trades are as they were: a share
/// charged the frame's commission would hold money the account never paid.
#[test]
fn a_liquidation_the_account_booked_nothing_for_books_nothing_in_a_share() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    operator_sells(&mut rig, 2.0);
    fill(&mut rig, 1, 95.0, 2 * H);
    assert_eq!(account_holds(&rig), 0.0, "the ticket left the account flat");
    assert_eq!(lots_of(&rig), vec![(1, 2.0, 100.0)], "the ticket is not the mount's trade");
    let paid = rig.core.hot.engine.account.commissions_paid;
    liquidate(&mut rig, 90.0, 1.0, 3 * H);
    let account = rig.core.hot.engine.account.commissions_paid;
    assert_eq!(account.to_bits(), paid.to_bits(), "the account booked nothing for the frame");
    let share = &rig.core.hot.mount_attribution[0];
    assert_eq!(
        (share.size, share.commissions_paid),
        (2.0, COMMISSION),
        "the share's size and commissions moved where the account booked nothing"
    );
    assert_eq!(lots_of(&rig), vec![(1, 2.0, 100.0)], "its lots stay");
    assert!(rows_of(&rig).is_empty(), "no closed row: {:?}", rows_of(&rig));
}

/// An operator's resting buy, an order no mount minted, accepted by the venue (`OrderSubmitted`, `OrderAccepted`, as a
/// bridge reports it): the newest live order of the rig's symbol. Answers its place among the orders sent.
fn operator_rests_a_buy(rig: &mut Rig) -> usize {
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        price: Some(80.0),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    };
    let _ = rig.core.handle(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(req)))));
    let n = rig.core.hot.engine.client.submissions.len() - 1;
    let sent = &rig.core.hot.engine.client.submissions[n];
    assert_eq!(
        (sent.side, sent.qty),
        (1, 1.0),
        "the buy reached the venue: {:?}",
        rig.core.hot.recent
    );
    let order_client_id = sent.order_client_id;
    let submitted = vike_model::events::OrderSubmitted { order_client_id, timestamp: 1 };
    rig.core.dispatch(Ingest::Event(Event::OrderSubmitted(submitted)));
    let accepted = vike_model::events::OrderAccepted {
        order_client_id,
        venue_order_id: Some(format!("v-{n}").into()),
        timestamp: 1,
    };
    rig.core.dispatch(Ingest::Event(Event::OrderAccepted(accepted)));
    n
}

/// **An event the ACCOUNT booked nothing for marks no order liquidated**: the operator's ticket closed the account's
/// long, a buy rests at the venue, then the venue's liquidation frame arrives for a position the account no longer
/// holds. The account closes nothing, so no order was forced closed: the resting buy stays `Accepted`. Marked
/// `Liquidated` it is a trap (`vike_model::OrderStatus::is_live`): the engine sends no cancel and no modify for it and
/// refuses every later step of it, while it still rests at the venue (decision 0190's amendment of 2026-12-25).
#[test]
fn a_liquidation_the_account_booked_nothing_for_marks_no_order_liquidated() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    operator_sells(&mut rig, 2.0);
    fill(&mut rig, 1, 95.0, 2 * H);
    assert_eq!(account_holds(&rig), 0.0, "the ticket left the account flat");
    let resting = operator_rests_a_buy(&mut rig);
    let status = |rig: &Rig| {
        let engine = &rig.core.hot.engine;
        engine.registry.status_of(&engine.client.submissions[resting].order_client_id)
    };
    assert_eq!(status(&rig), Some(vike_model::OrderStatus::Accepted), "the buy rests at the venue");
    liquidate(&mut rig, 90.0, 1.0, 3 * H);
    assert_eq!(
        status(&rig),
        Some(vike_model::OrderStatus::Accepted),
        "the frame closed nothing in the account, and the resting buy was marked liquidated"
    );
}

/// **A liquidation frame delivered AGAIN marks no further order**: the venue's frame names no trade id, so nothing
/// tells its second delivery from a new frame and the engine folds both. Two buys rest at the venue. The first
/// delivery closes the account's long and marks the newest of them, the order the forced close took; the second finds
/// the account flat and closes nothing, so the older buy stays `Accepted` (a mark at every delivery walked down the
/// live orders of the symbol, one a delivery).
#[test]
fn a_liquidation_frame_delivered_again_marks_no_further_order() {
    use vike_model::OrderStatus::{Accepted, Liquidated};
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    let older = operator_rests_a_buy(&mut rig);
    let newer = operator_rests_a_buy(&mut rig);
    assert_ne!(older, newer, "two orders reached the venue");
    let statuses = |rig: &Rig| {
        let engine = &rig.core.hot.engine;
        [older, newer]
            .map(|n| engine.registry.status_of(&engine.client.submissions[n].order_client_id))
    };
    assert_eq!(statuses(&rig), [Some(Accepted), Some(Accepted)], "both buys rest at the venue");
    let frame = vike_model::events::PositionLiquidated {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty: 0.0,
        liquidation_price: 90.0,
        fee: 1.0,
        timestamp: 2 * H,
        trade_id: None,
        route_key: None,
        fee_currency: None,
    };
    rig.core.dispatch(Ingest::Event(Event::PositionLiquidated(frame.clone())));
    assert_eq!(account_holds(&rig), 0.0, "the first delivery closed the long");
    assert_eq!(
        statuses(&rig),
        [Some(Accepted), Some(Liquidated)],
        "the first delivery marks the newest live order of the symbol"
    );
    rig.core.dispatch(Ingest::Event(Event::PositionLiquidated(frame)));
    assert_eq!(
        statuses(&rig),
        [Some(Accepted), Some(Liquidated)],
        "the second delivery closed nothing in the account, and the older buy was marked liquidated"
    );
}

/// **An over-reported frame charges the share what the account booked**: the venue's liquidation states 5 where the
/// account holds 2. The account clamps it to the 2 it holds and books the WHOLE commission; the share closes those 2 and
/// takes that whole commission, never the 2/5 of it the frame's own quantity would leave it.
#[test]
fn an_over_reported_liquidation_charges_the_share_what_the_account_booked() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    liquidate_of(&mut rig, 5.0, 90.0, 1.0, 2 * H);
    assert_eq!(account_holds(&rig), 0.0, "the account closed the 2 it held");
    let account = rig.core.hot.engine.account.commissions_paid;
    assert_eq!(account, COMMISSION + 1.0, "the account booked the whole commission");
    let share = &rig.core.hot.mount_attribution[0];
    assert_eq!(share.size, 0.0, "the share is flat, as the account is");
    assert_eq!(
        share.commissions_paid.to_bits(),
        account.to_bits(),
        "the share booked {}, the account {account}",
        share.commissions_paid
    );
    let rows = rows_of(&rig);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        (rows[0].qty, rows[0].commission.to_bits()),
        (2.0, account.to_bits()),
        "the closed row booked {}, the account {account}",
        rows[0].commission
    );
}

/// **A share closes what the ACCOUNT closed for the event**: the operator's ticket sold 1 of the account's 2 (the
/// mount's lots and its share stay at 2), then the venue liquidates the position whole. The account closes the 1 it
/// holds and books the commission; the share closes that 1 at that commission and keeps its other lot, so the
/// liquidation moves the share by what it moved the account and the gap the ticket made is neither widened nor hidden:
/// it is said ([`LOTS_LEFT_SAID`]).
#[test]
#[tracing_test::traced_test]
fn a_liquidation_closes_in_a_share_what_the_account_closed() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    operator_sells(&mut rig, 1.0);
    fill(&mut rig, 1, 95.0, 2 * H);
    assert_eq!(account_holds(&rig), 1.0, "the ticket sold 1 of the 2");
    assert_eq!(rig.core.hot.mount_attribution[0].size, 2.0, "the ticket is not the mount's trade");
    let paid = rig.core.hot.engine.account.commissions_paid;
    liquidate(&mut rig, 90.0, 1.0, 3 * H);
    assert_eq!(account_holds(&rig), 0.0, "the account closed the 1 it held");
    let charged = rig.core.hot.engine.account.commissions_paid - paid;
    assert_eq!(charged, 1.0, "and booked the commission");
    let share = &rig.core.hot.mount_attribution[0];
    assert_eq!(
        (share.size, share.commissions_paid),
        (1.0, COMMISSION + charged),
        "the share closes what the account closed, at the account's commission"
    );
    assert_eq!(lots_of(&rig), vec![(1, 1.0, 100.0)], "its other lot stays");
    let closed: Vec<_> = rows_of(&rig).iter().map(|r| (r.exit_price, r.qty)).collect();
    assert_eq!(closed, vec![(90.0, 1.0)], "one closed row, of what the account closed");
    assert!(logs_contain(LOTS_LEFT_SAID), "the lot the share holds over the account is said");
}

/// The words of the one line a forced close says when it left its account flat and a mount's closed trades still hold
/// lots of the position (`crate::runtime::closed_trades`'s `liquidation_say_lots_left`).
pub(super) const LOTS_LEFT_SAID: &str = "closed trades still hold lots of the position";

/// **A forced close BY THE CORE says the same line**: the operator's ticket sold 1 of the account's 2 (the mount's lots
/// and its share stay at 2), then an account Flatten closes the 1 the account holds. Its leg's fill leaves the account
/// flat and the mount one lot the account does not hold: said once, where the close is booked, by the one function the
/// venue's liquidation says it through, and the lot is left as it is. Nothing is said before the leg fills.
#[test]
#[tracing_test::traced_test]
fn a_flatten_that_leaves_the_account_flat_says_the_lots_a_mount_still_holds() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    operator_sells(&mut rig, 1.0);
    fill(&mut rig, 1, 95.0, 2 * H);
    let flatten = OrderIntent::Flatten {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        account: None,
    };
    let _ = rig.core.handle(Ingest::Command(Command::Order(flatten)));
    let sent: Vec<_> =
        rig.core.hot.engine.client.submissions.iter().map(|s| (s.side, s.qty)).collect();
    assert_eq!(sent, vec![(1, 2.0), (-1, 1.0), (-1, 1.0)], "one leg, of the 1 the account holds");
    assert!(!logs_contain(LOTS_LEFT_SAID), "nothing is said before the leg fills");
    fill(&mut rig, 2, 90.0, 3 * H);
    assert_eq!(account_holds(&rig), 0.0, "the leg left the account flat");
    assert_eq!(
        lots_of(&rig),
        vec![(1, 1.0, 100.0)],
        "the mount keeps the lot the account does not hold"
    );
    assert!(logs_contain(LOTS_LEFT_SAID), "the lot the share holds over the account is said");
}

/// The words of the one line said when the strategies' shares hold more of a position than the account
/// (`crates/vike-core/src/runtime/cold/mount_policy.rs`'s `share_say_over_account`).
const OVER_SAID: &str = "shares hold more of the position than the account";

/// The check that `n` lines carry [`OVER_SAID`], for a traced test's `logs_assert`.
fn over_said(n: usize) -> impl Fn(&[&str]) -> Result<(), String> {
    move |lines: &[&str]| {
        let said = lines.iter().filter(|l| l.contains(OVER_SAID)).count();
        if said == n { Ok(()) } else { Err(format!("said {said} times, not {n}: {lines:?}")) }
    }
}

/// **A trade made outside the strategy that leaves its share over the account is said, once** (PR-share-2b, row 6; the
/// FORCED-CLOSE WARN's limit (b)): the mount holds the account's long of 2, and an order no mount minted sells 1 (a
/// hand trade; the share is left as it is, decision 0116). The account holds 1 under a share of 2: said where the fill
/// lands. An outside buy back then narrows the gap and says nothing more.
#[test]
#[tracing_test::traced_test]
fn a_trade_made_outside_that_leaves_a_share_over_the_account_says_so_once() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    logs_assert(over_said(0));
    operator_sells(&mut rig, 1.0);
    fill(&mut rig, 1, 95.0, 2 * H);
    assert_eq!(account_holds(&rig), 1.0, "PREMISE: the ticket sold 1 of the 2");
    assert_eq!(rig.core.hot.mount_attribution[0].size, 2.0, "PREMISE: the share is left as it is");
    logs_assert(over_said(1));
    let buy = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    unminted(&mut rig, buy);
    fill(&mut rig, 2, 96.0, 3 * H);
    assert_eq!(account_holds(&rig), 2.0, "PREMISE: the buy back closed the gap");
    logs_assert(over_said(1));
}

/// **An account's first reconcile pass that finds a share over the account says so, once** (PR-share-2b, row 6): the
/// books as a restart left them, the strategy's share a long of 3 while the account holds 1 of it. The account's first
/// pass lands: said. Its next pass says nothing more.
#[test]
#[tracing_test::traced_test]
fn an_accounts_first_pass_that_finds_a_share_over_it_says_so_once() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 3.0)));
    fill(&mut rig, 0, 100.0, H);
    let key = (
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        vike_model::events::PositionSide::Both,
    );
    let entry =
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() };
    rig.core.hot.engine.account.positions.insert(key, entry);
    assert_eq!(rig.core.hot.mount_attribution[0].size, 3.0, "PREMISE: the share holds 3");
    logs_assert(over_said(0));
    rig.core.status_pass_landed(0, Some(0), false);
    logs_assert(over_said(1));
    rig.core.status_pass_landed(0, Some(1), false);
    logs_assert(over_said(1));
}

/// Account-currency units per ONE unit of [`fx_liquidated`]'s quote currency (decision 0183's factor): 150 yen a dollar.
const FX_RATE: f64 = 1.0 / 150.0;

/// [`rig`] with its account in USD and its mounted symbol quoted in JPY at [`FX_RATE`]
/// (`crates/vike-execution/src/account/fx.rs`'s module doc), the rate's window widened to the test's two hours (the
/// entry is born at its bar's close, an hour after the rate, and the usual window would deny it `quote-rate-stale`):
/// long 2 from 100 (the entry's commission names no currency, so the account and the share both booked it as stated).
fn fx_long() -> Rig {
    let mut rig = rig(Vec::new());
    let engine = &mut rig.core.hot.engine;
    engine.set_account_currency("USD").expect("a currency code");
    engine.declare_mount_quote_currency("JPY").expect("a quote currency");
    let jpy = vike_model::Asset::from_word("JPY").expect("an asset");
    engine
        .account
        .admit_quoted("BTCUSDT".into(), jpy, None, Some((FX_RATE, 0)), vike_model::Asset::USD, 0)
        .expect("a rate");
    engine.account.set_quote_rate_ttl_ms(2 * H).expect("a foreign-quoted symbol");
    engine.sync_valuation_slots();
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    let sent = rig.core.hot.engine.client.submissions.len();
    assert_eq!(sent, 1, "the entry reached the venue: {:?}", rig.core.hot.recent);
    fill(&mut rig, 0, 100.0, H);
    rig
}

/// [`fx_long`], then the venue's own liquidation of it at 90, charging 1,500 stated in `currency`.
fn fx_liquidated(currency: Option<&str>) -> Rig {
    let mut rig = fx_long();
    let event = vike_model::events::PositionLiquidated {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty: 0.0,
        liquidation_price: 90.0,
        fee: 1_500.0,
        timestamp: 2 * H,
        trade_id: Some("liq-1".into()),
        route_key: None,
        fee_currency: currency.and_then(vike_model::Asset::from_word),
    };
    rig.core.dispatch(Ingest::Event(Event::PositionLiquidated(event)));
    rig
}

/// The share and its closed row hold the commissions the ACCOUNT booked, to the bit: the entry's [`COMMISSION`] and
/// `charge`, the liquidation's in the account's currency.
pub(super) fn assert_share_took_the_accounts_commission(rig: &Rig, charge: f64) {
    let account = rig.core.hot.engine.account.commissions_paid;
    assert_eq!(account.to_bits(), (COMMISSION + charge).to_bits(), "the account booked {account}");
    let share = &rig.core.hot.mount_attribution[0];
    assert_eq!(share.size, 0.0, "the liquidated share is flat");
    assert_eq!(
        share.commissions_paid.to_bits(),
        account.to_bits(),
        "the share booked {}, the account {account}",
        share.commissions_paid
    );
    let rows = rows_of(rig);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0].commission.to_bits(),
        account.to_bits(),
        "the closed row booked {}, the account {account}",
        rows[0].commission
    );
}

/// **On an account that converts, a venue liquidation's commission in a share is the one the ACCOUNT booked**
/// (`vike_execution::Account::apply_liquidation`), so the shares still sum to the account. Stated in the account's own
/// currency it books as stated, in the share as in the account.
#[test]
fn an_fx_liquidation_commission_stated_in_the_accounts_currency_is_the_shares_as_stated() {
    let rig = fx_liquidated(Some("USD"));
    assert_share_took_the_accounts_commission(&rig, 1_500.0);
}

/// Stated in the symbol's quote currency, the account books it times the rate (1,500 yen is 10 dollars), and so does the
/// share: never the 1,500 as if they were dollars.
#[test]
fn an_fx_liquidation_commission_stated_in_the_quote_currency_is_the_shares_converted() {
    let rig = fx_liquidated(Some("JPY"));
    assert_share_took_the_accounts_commission(&rig, 1_500.0 * FX_RATE);
}

/// Stated in NO currency (every producer today), the account leaves it out, counted and said, and charges nothing: the
/// share charges nothing either, and the share's read of the account's rule counts nothing a second time.
#[test]
fn an_fx_liquidation_commission_the_account_left_out_is_not_charged_to_the_share() {
    let rig = fx_liquidated(None);
    assert_share_took_the_accounts_commission(&rig, 0.0);
    assert_eq!(rig.core.hot.engine.account.commissions_unconverted(), 1, "left out once");
}

/// The close the core sent as the rig's second order, checked whole and reduce-only, filled at `px` with a commission
/// of 75 stated in yen: the account books it times the rate, half a dollar.
fn fx_forced_close_fills(rig: &mut Rig, px: f64) {
    let sent: Vec<_> = (rig.core.hot.engine.client.submissions.iter())
        .map(|s| (s.side, s.qty, s.reduce_only))
        .collect();
    assert_eq!(
        sent,
        vec![(1, 2.0, false), (-1, 2.0, true)],
        "the entry, then the forced close of the whole long: {:?}",
        rig.core.hot.recent
    );
    fill_charged(rig, 1, px, 2 * H, (75.0, Some("JPY")));
}

/// **The closed trade of a forced close took the VALUE the account folded the close with** (`AppliedFill::fx`, the
/// rate inside it): its price P&L is the account's realized P&L and the share's, in the account's currency, to the bit.
/// Each is the one product, exit less entry by the quantity by the value (`vike_model::compute_fill`,
/// `vike_model::ContractValue::unrealized_pnl`), so with ONE value the three are one number. A guard: the booking
/// reads the account's value again where it books, and no event moves a rate between a fill's fold and its delivery
/// (a fill is delivered in the message that folded it; a rate moves only at an admission, a step of its own).
fn assert_closed_trade_took_the_accounts_value(rig: &Rig) {
    let account = rig.core.hot.engine.account.realized_pnl;
    let share = rig.core.hot.mount_attribution[0].realized_pnl;
    let rows = rows_of(rig);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        (rows[0].pnl.to_bits(), share.to_bits()),
        (account.to_bits(), account.to_bits()),
        "the closed row booked {}, the share {share}, the account {account}",
        rows[0].pnl
    );
}

/// **A FORCED CLOSE BY THE CORE on an account that converts charges the share what the account booked** (a guard: the
/// fill lane already hands the booking the account's own pair, `AppliedFill::fx`). An account Flatten's leg, an order
/// no mount minted, fills with its commission stated in the symbol's quote currency: the share and its closed row hold
/// that commission converted, to the bit, never the 75 as if they were dollars.
#[test]
fn an_fx_flatten_legs_commission_in_a_share_is_the_one_the_account_booked() {
    let mut rig = fx_long();
    let flatten = OrderIntent::Flatten {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        account: None,
    };
    let _ = rig.core.handle(Ingest::Command(Command::Order(flatten)));
    fx_forced_close_fills(&mut rig, 95.0);
    assert_share_took_the_accounts_commission(&rig, 75.0 * FX_RATE);
    assert_closed_trade_took_the_accounts_value(&rig);
}

/// The same for the account-wide MARGIN CALL's own close, released by the real sweep
/// (`crates/vike-core/src/runtime/cold/risk.rs`'s `sweep_margin_call`): on a seed of a quarter dollar the long,
/// quoted at 40, is down 0.8 dollars after half a dollar of commission, so the equity is under zero and the whole long
/// is liquidated.
#[test]
fn an_fx_margin_call_closes_commission_in_a_share_is_the_one_the_account_booked() {
    let mut rig = fx_long();
    rig.core.hot.config.seed_cash = 0.25;
    let instrument = vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT");
    rig.core.hot.engine.price_board.set_quote(instrument, 40.0, 40.5, H);
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    rig.core.sweep_margin_call(&config, H + 1);
    fx_forced_close_fills(&mut rig, 40.0);
    assert_share_took_the_accounts_commission(&rig, 75.0 * FX_RATE);
    assert_closed_trade_took_the_accounts_value(&rig);
}
