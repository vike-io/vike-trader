//! Every note of an operator's order verb renders back to the words its ring line wrote before it was typed, byte for
//! byte, at the edges its holes take (`checked_error()`: the template re-rendered from the params is the `Display`):
//! a figure of 0, −0, NaN, ±inf and 1e300, a count of `usize::MAX`, an empty and a non-ASCII symbol, a labelled id.

use crate::runtime::{
    NoteCoreFigure, NoteCoreFigureId, NoteCoreOrder, NoteCoreOrderId, NoteCoreReconCancel,
    NoteCoreReconCancelId,
};
use std::collections::BTreeSet;
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{OrderClientId, Venue};
use vike_venues::venue_modify_mode::NoteVenuesModifyMode;

const FIGURES: [f64; 7] = [0.0, -0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, 101.5];
const IDS: [&str; 4] = ["b6lim", "", "ордер-1", "bybit#ALT"];

fn symbols() -> [Symbol; 3] {
    [Symbol::new("BTCUSDT"), Symbol::new(""), Symbol::new("ВТС-УСД")]
}

/// `note` writes `words`, and its params render back to them.
fn renders_back<N: std::fmt::Debug + std::fmt::Display>(note: &N, words: &str, checked: bool) {
    assert_eq!(note.to_string(), words, "{note:?}");
    assert!(checked, "{note:?} renders back to {words}");
}

/// **Each order-verb note is its ring line's words**, at every edge, and every id is built here.
#[test]
fn every_order_note_renders_back_to_its_ring_words() {
    let mut seen = BTreeSet::new();
    let mut check = |note: NoteCoreOrder, words: String| {
        renders_back(&note, &words, note.checked_error().is_some());
        seen.insert(note.id().word());
    };
    let deny = vike_venues::PreflightDeny::ReduceOnly {
        kind: "Stop".into(),
        venue: vike_model::Venue::Bybit,
    };
    let group = vike_model::RefusalOrderGroup::AccountNotRunning {
        account: "ALT".into(),
        reason: "нет ключей".into(),
    };
    let list = vike_model::RefusalOrderList::TooFewLegs { legs: usize::MAX };
    let cannot = vike_venues::refusals::RefusalVenuesOrder::ListReduceOnly {
        leg: usize::MAX,
        kind: vike_model::OrderType::Stop,
        venue: Venue::Bybit,
    };
    let mode = NoteVenuesModifyMode::CancelThenNewStopFirst;
    let denial = vike_model::RefusalOrderDenial::BrokenRebalance;
    check(
        NoteCoreOrder::PaperLiveWouldRefuse {
            venue: vike_model::Venue::Bybit,
            kind: "Stop".into(),
            live: deny.clone(),
        },
        format!(
            "paper: the live bybit adapter would refuse this (Stop): a demo or live \
             account refuses it ({deny}), so what works here does not work there"
        ),
    );
    check(
        NoteCoreOrder::PaperLiveWouldRefuse {
            venue: vike_model::Venue::Ig,
            kind: "Стоп".into(),
            live: deny.clone(),
        },
        format!(
            "paper: the live ig adapter would refuse this (Стоп): a demo or live \
             account refuses it ({deny}), so what works here does not work there"
        ),
    );
    check(
        NoteCoreOrder::MassCancelSymbolWithoutVenue,
        "MassCancel: symbol without venue is ignored".to_string(),
    );
    check(
        NoteCoreOrder::ComboRevalidationFailed,
        "combo REFUSED: spec failed re-validation".to_string(),
    );
    for refusal in [
        vike_model::ComboError::TooFewLegs { legs: usize::MAX },
        vike_model::ComboError::InvalidSide { side: 0 },
    ] {
        check(
            NoteCoreOrder::ComboRefused { refusal: refusal.clone() },
            format!("combo REFUSED: {refusal}"),
        );
    }
    for legs in [0, 1, usize::MAX] {
        check(
            NoteCoreOrder::MarketExitHalted { legs },
            format!(
                "MarketExit: HALTED — flattening anyway ({legs} leg(s)); halt admits covered reduces"
            ),
        );
    }
    for symbol in symbols() {
        for (count, orders) in [(0, ""), (1, "tp"), (usize::MAX, "tp, ордер-1, bybit#ALT")] {
            let venue = Venue::Oanda;
            check(
                NoteCoreOrder::ClosesTaken { venue, symbol, count, orders: orders.into() },
                format!(
                    "closing oanda {symbol}: {count} resting order(s) that would open the opposite side once the \
                     close fills were taken before it was sent (cancelled, cut down to what stays, or held by the \
                     node until the close ends): {orders}"
                ),
            );
            for open in FIGURES {
                check(
                    NoteCoreOrder::ProtectionLost {
                        venue,
                        symbol,
                        count,
                        orders: orders.into(),
                        open,
                    },
                    format!(
                        "PROTECTION LOST closing oanda {symbol}: the close did not fill all of it and {open} is still \
                         open, but {count} closing order(s) it took are not back whole: {orders}. Place the \
                         protection again"
                    ),
                );
            }
            check(
                NoteCoreOrder::ClosesStillResting { venue, symbol, count, orders: orders.into() },
                format!(
                    "closing oanda {symbol}: the close did not fill all of it, and {count} order(s) it took still \
                     rest at the venue (cancel refused, still resting), so they still protect: {orders}. Do not \
                     place them again"
                ),
            );
            check(
                NoteCoreOrder::ClosesCancelRefused { venue, symbol, count, orders: orders.into() },
                format!(
                    "closing oanda {symbol}: {count} order(s) it took still rest at the venue (cancel refused, still \
                     resting) and would close more than is still open beside what else of it rests, so each would \
                     open the opposite side: {orders}. Their cancel is sent again; cancel them at the venue if they \
                     stay"
                ),
            );
            for again in [0, count] {
                check(
                    NoteCoreOrder::ClosesUnconfirmed {
                        venue,
                        symbol,
                        count,
                        orders: orders.into(),
                        again,
                    },
                    format!(
                        "closing oanda {symbol}: {count} order(s) of the close are UNCONFIRMED (a cancel, a cut or \
                         the close itself is not answered, or the venue's orders are not read back since the \
                         restart): {orders}. Check them at the venue: one still resting may close more than is open, \
                         one gone protects nothing. Cancels sent again, each for one larger than what may stay: \
                         {again}"
                    ),
                );
            }
            check(
                NoteCoreOrder::ClosesAccountStopped { venue, symbol, count, orders: orders.into() },
                format!(
                    "closing oanda {symbol}: the account is stopped, so nothing it took goes back: {count} \
                     order(s): {orders}. The stop cancelled the account's orders; check the venue before the account \
                     runs again"
                ),
            );
            check(
                NoteCoreOrder::ClosesOwnerGone { venue, symbol, count, orders: orders.into() },
                format!(
                    "closing oanda {symbol}: the latched mount whose close this was is not mounted again, so its \
                     share is not known and nothing it took goes back: {count} order(s): {orders}. Each the venue may \
                     still hold had its cancel sent again; place the mount's protection again once it runs"
                ),
            );
            check(
                NoteCoreOrder::ClosesLeftRefused { venue, symbol, count, orders: orders.into() },
                format!(
                    "closing oanda {symbol}: the close is refused here, so NOTHING was cancelled; {count} resting \
                     order(s) would open the opposite side if the position is closed another way: {orders}"
                ),
            );
            check(
                NoteCoreOrder::ClosesLeftMarketClosed {
                    venue,
                    symbol,
                    count,
                    orders: orders.into(),
                },
                format!(
                    "closing oanda {symbol}: the market is closed, so NOTHING was cancelled; the close goes to the \
                     venue, which may refuse it while closed: flatten again once it opens. {count} resting order(s) \
                     would open the opposite side once it fills: {orders}"
                ),
            );
        }
    }
    for route_key in ["bybit#ALT", "", "счёт"] {
        check(
            NoteCoreOrder::OrderOnNoEngine { route_key: route_key.into() },
            format!("OrderOn REFUSED: no engine for route key {route_key}"),
        );
    }
    for rebalance in ["rebalance", "", "ребаланс"] {
        check(
            NoteCoreOrder::RebalanceCommanded { rebalance: rebalance.into(), denial },
            format!(
                "{} REFUSED, nothing was sent: {}: a rebalance is a strategy's verb, worked by its mount's \
                 drain, and no command carries one",
                rebalance, denial
            ),
        );
    }
    for venue in [Venue::Bybit, Venue::Deribit] {
        for leg in ["entry", "stop-loss"] {
            check(
                NoteCoreOrder::BracketLegRefused { venue, leg, refusal: deny.clone() },
                format!(
                    "bracket for {venue} REFUSED WHOLE, nothing was sent: its {leg} leg is refused ({deny})"
                ),
            );
        }
        for symbol in symbols() {
            check(
                NoteCoreOrder::BracketRefusedWhole { venue, symbol, refusal: group.clone() },
                format!("bracket on {venue} {symbol} REFUSED WHOLE, nothing was sent: {group}"),
            );
            check(
                NoteCoreOrder::ListRefused { venue, symbol, refusal: list.clone() },
                format!("order list on {venue} {symbol} REFUSED, nothing was sent: {list}"),
            );
            for legs in [0, 2, usize::MAX] {
                check(
                    NoteCoreOrder::ListLegRefusedWhole {
                        legs,
                        venue,
                        symbol,
                        refusal: deny.clone(),
                    },
                    format!(
                        "order list of {legs} legs on {venue} {symbol} REFUSED WHOLE, nothing was sent: {deny}"
                    ),
                );
                check(
                    NoteCoreOrder::ListVenueCannotHold {
                        legs,
                        venue,
                        symbol,
                        refusal: cannot.clone(),
                    },
                    format!(
                        "order list of {legs} legs on {venue} {symbol} REFUSED WHOLE, nothing was sent: {cannot}"
                    ),
                );
                for text in IDS {
                    let order = OrderClientId::from(text);
                    let reason = format!("its order id {order} is already used");
                    check(
                        NoteCoreOrder::ListOrderIdInUse { legs, venue, symbol, order },
                        format!(
                            "order list of {} legs on {} {} REFUSED WHOLE, nothing was sent: {reason}",
                            legs, venue, symbol
                        ),
                    );
                }
            }
            for qty in FIGURES {
                let exercise = [
                    vike_model::RefusalOrderExercise::NoOption,
                    vike_model::RefusalOrderExercise::BadQuantity { qty, symbol },
                    vike_model::RefusalOrderExercise::NoRosterVenue { venue },
                ];
                for refusal in exercise {
                    check(
                        NoteCoreOrder::ExerciseRefused {
                            qty,
                            symbol,
                            venue,
                            refusal: refusal.clone(),
                        },
                        format!(
                            "exercise of {} {} on {venue} REFUSED, nothing was sent: {refusal}",
                            qty, symbol
                        ),
                    );
                }
                let stopped = crate::RefusalCoreOrder::HeldExitLost;
                check(
                    NoteCoreOrder::ExerciseAccountStopped {
                        qty,
                        symbol,
                        venue,
                        refusal: stopped.clone(),
                    },
                    format!(
                        "exercise of {} {} on {venue} REFUSED, nothing was sent: {stopped}",
                        qty, symbol
                    ),
                );
                let refusal = vike_venues::venue_caps::exercise_refusal(venue)
                    .expect("no roster venue exercises here");
                check(
                    NoteCoreOrder::ExerciseVenueRefused {
                        qty,
                        symbol,
                        venue,
                        refusal: refusal.clone(),
                    },
                    format!(
                        "exercise of {} {} on {venue} REFUSED, nothing was sent: {refusal}",
                        qty, symbol
                    ),
                );
            }
        }
        for text in IDS {
            let order = OrderClientId::from(text);
            check(
                NoteCoreOrder::ComboOrderIdInUse { venue, order: order.clone() },
                format!(
                    "combo on {} REFUSED WHOLE, nothing was sent: its order id {order} is already used",
                    venue
                ),
            );
        }
        for count in [0, 1, usize::MAX] {
            for rows in ["#1", "#1, #2", ""] {
                for verb in ["MassCancel", "MarketExit (its cancel leg)"] {
                    let tail = |on: String, count: String, tail: &str| {
                        format!(
                            "{verb} on {on}: {count} order(s) the venue reports are NOT cancelled, because this \
                             node's order registry does not hold them (held as UnknownOrder {rows}{tail}; see `vike-trader \
                             trade reconcile ls`). Nothing was sent for them: cancel them at the venue",
                        )
                    };
                    check(
                        NoteCoreOrder::UnreachedRows { verb, venue, count, rows: rows.into() },
                        tail(venue.word().to_string(), count.to_string(), ""),
                    );
                    check(
                        NoteCoreOrder::UnreachedRowsNode { verb, count, rows: rows.into() },
                        tail("this node".to_string(), count.to_string(), ""),
                    );
                    check(
                        NoteCoreOrder::UnreachedRowsUpTo { verb, venue, count, rows: rows.into() },
                        tail(
                            format!("{} (a symbol was named)", venue.word()),
                            format!("up to {count}"),
                            "; the held rows are not filed by symbol, so some may rest on another one",
                        ),
                    );
                }
            }
        }
    }
    for text in IDS {
        let order = OrderClientId::from(text);
        check(
            NoteCoreOrder::BracketExitHeld { order: order.clone() },
            format!("bracket exit {order} held pending entry fill"),
        );
        check(
            NoteCoreOrder::ListLegHeld { order: order.clone() },
            format!("order list leg {order} held pending entry fill"),
        );
        for symbol in symbols() {
            check(
                NoteCoreOrder::ReduceOnlyNotSet {
                    order: order.clone(),
                    venue: Venue::Binance,
                    symbol,
                },
                format!(
                    "{order} on binance {symbol} leaves WITHOUT reduce_only: the flag does not fit the account's \
                     position at the venue (it would be cut or refused there), so the order is counted against its \
                     owner's own share"
                ),
            );
        }
        let (root, old, new) =
            (order.clone(), OrderClientId::from("b6lim.1"), OrderClientId::from("ордер-2"));
        check(
            NoteCoreOrder::ModifyCancelUnconfirmedYet { root: root.clone(), old: old.clone() },
            format!(
                "MODIFY {}: the venue has not confirmed the cancel of {} yet; the new terms are placed \
                 the moment it does",
                root, old
            ),
        );
        check(
            NoteCoreOrder::ModifyReplaced {
                root: root.clone(),
                old: old.clone(),
                new: new.clone(),
            },
            format!("MODIFY {}: order {old} was replaced by {new}", root),
        );
        check(
            NoteCoreOrder::CancelWithdrewModify { order: root.clone(), old: old.clone() },
            format!(
                "cancel {root}: the move of {old} was withdrawn before its replacement was placed, so \
                 nothing of this order rests"
            ),
        );
        for qty in FIGURES {
            for (a, b) in
                [(Some(qty), None), (None, Some(qty)), (Some(qty), Some(-qty)), (None, None)]
            {
                let px = |v: Option<f64>| v.map_or_else(|| "-".to_string(), |x| x.to_string());
                let (fa, fb) = (NoteCoreFigure::of(a), NoteCoreFigure::of(b));
                let terms = [
                    format!("price {}, qty {}", px(a), qty),
                    format!("limit {}, trigger {}, qty {}", px(a), px(b), qty),
                    format!("trigger {}, qty {}", px(b), qty),
                ];
                let notes = [
                    NoteCoreOrder::ModifyBegunLimit { root: root.clone(), price: fa, qty, mode },
                    NoteCoreOrder::ModifyBegunStopLimit {
                        root: root.clone(),
                        limit: fa,
                        trigger: fb,
                        qty,
                        mode,
                    },
                    NoteCoreOrder::ModifyBegunTrigger {
                        root: root.clone(),
                        trigger: fb,
                        qty,
                        mode,
                    },
                ];
                for (note, terms) in notes.into_iter().zip(terms) {
                    check(note, format!("MODIFY {} (new {terms}): {}", root, mode));
                }
            }
        }
    }
    assert_eq!(seen.len(), NoteCoreOrderId::ALL.len(), "every id is built here: {seen:?}");
}

/// **A figure is Rust's `{}` of it, `-` for none**, at every edge.
#[test]
fn every_figure_renders_back_to_its_words() {
    let mut seen = BTreeSet::new();
    for value in FIGURES.map(Some).into_iter().chain([None]) {
        let figure = NoteCoreFigure::of(value);
        let words = value.map_or_else(|| "-".to_string(), |x| x.to_string());
        renders_back(&figure, &words, figure.checked_error().is_some());
        seen.insert(figure.id().word());
    }
    assert_eq!(seen.len(), NoteCoreFigureId::ALL.len());
}

/// **Each `recon cancel` note is its ring line's words** (`CoreThread::cancel_reconcile_order`), at every edge.
#[test]
fn every_recon_cancel_note_renders_back_to_its_ring_words() {
    let mut seen = BTreeSet::new();
    let mut check = |note: NoteCoreReconCancel, words: String| {
        renders_back(&note, &words, note.checked_error().is_some());
        seen.insert(note.id().word());
    };
    let accounts = [
        AccountRef::from_word("bybit").expect("a roster venue"),
        AccountRef::from_word("bybit#ALT").expect("a labelled account"),
    ];
    for id in [0, 7, u64::MAX] {
        let refused = |why: String| format!("RECON cancel #{id}: REFUSED, nothing sent: {why}");
        check(
            NoteCoreReconCancel::NoRow { row: id },
            refused(
                "no held row has that id (cleared by a later pass, or not raised since the restart): \
                 run `vike-trader trade reconcile ls`"
                    .to_string(),
            ),
        );
        for kind in [
            vike_model::ReconcileDivergenceKind::MissingFill,
            vike_model::ReconcileDivergenceKind::PositionDrift,
        ] {
            check(
                NoteCoreReconCancel::NotUnknownOrder { row: id, kind: kind.word() },
                refused(format!(
                    "this is a {kind:?} row; the verb cancels the venue order of an UnknownOrder row and \
                     nothing else (`vike-trader trade reconcile confirm` resolves the other kinds)"
                )),
            );
        }
        check(
            NoteCoreReconCancel::NoOrderId { row: id },
            refused(
                "this row carries no id the venue can cancel by: cancel the order at the venue"
                    .to_string(),
            ),
        );
        for why in ["the account's link is down", ""] {
            check(
                NoteCoreReconCancel::NotSent { row: id, why },
                refused(format!("the cancel was not sent: {why}")),
            );
        }
        for text in IDS {
            let order_client_id = OrderClientId::from(text);
            check(
                NoteCoreReconCancel::RegistryHolds { row: id, order: order_client_id.clone() },
                refused(format!(
                    "this node's order registry holds {order_client_id}: use `vike-trader trade order cancel {order_client_id}`; \
                     this verb is for orders the registry does not hold"
                )),
            );
        }
        for route_key in accounts {
            check(
                NoteCoreReconCancel::Stale { row: id, account: route_key },
                refused(format!(
                    "the latest pass of {route_key} no longer raises it; nothing was sent"
                )),
            );
            check(
                NoteCoreReconCancel::NoEngine { row: id, account: route_key },
                refused(format!("this node runs no engine for {route_key}")),
            );
            for tier in ["live", "paper"] {
                check(
                    NoteCoreReconCancel::NotDemo { row: id, account: route_key, tier },
                    refused(format!(
                        "{route_key} runs at the {} tier and this verb works on a demo account only: \
                         cancel the order at the venue",
                        tier
                    )),
                );
            }
            for text in IDS {
                let order_client_id = OrderClientId::from(text);
                for detail in ["Buy 1 BTCUSDT @ 100", "", "покупка"] {
                    let venue = route_key.venue;
                    check(
                        NoteCoreReconCancel::Sent {
                            row: id,
                            venue,
                            order: order_client_id.clone(),
                            account: route_key,
                            detail: detail.into(),
                        },
                        format!(
                            "RECON cancel #{id}: cancel SENT to {venue} for order client id {order_client_id} [account {route_key}] ({detail}). \
                             Nothing was folded and the row stays until a reconcile pass no longer raises it; if it is \
                             still listed after the next pass the venue did not cancel the order"
                        ),
                    );
                }
            }
        }
    }
    assert_eq!(seen.len(), NoteCoreReconCancelId::ALL.len(), "every id is built here: {seen:?}");
}
