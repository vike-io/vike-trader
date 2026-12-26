//! **Every order note renders back to the words its line said**: the contingency drive's
//! (`apply/contingency_notes.rs`'s `NoteCoreContingency`), an arm's and a core-held stop's
//! (`apply/conditional_notes.rs`'s `NoteCoreConditional`, `NoteCoreHeldStopArm` and its phrases `NoteCoreHeldStopTerm`)
//! and the strategy drive's (`strategy_drive/drive_notes.rs`'s `NoteCoreStrategyDrive`, `NoteCoreOrderFlow`). Each
//! variant, built at the edge values its holes take, gives `checked_error() == Some(error_code())`, and its words, its
//! `Display` and the generated table's for its code (`vike_execution::testing::said`, what a screen runs), equal the
//! `format!` body the core wrote before, kept here as the reference (and `core_held_terms` as it was, [`old_terms`]).
//! The core builds a note's code and renders no words, so THIS suite is the proof that a screen says the old line.
//!
//! Two lines say other words on purpose (`drive_notes.rs`'s module doc): an unrouted order event names its kind by its
//! word and its order by its id, an unrouted fill its order by its id, where the old lines printed `Debug` forms. Their
//! reference is the new sentence. A list hole lists at most `vike_errors::field_types::MAX_LIST_ITEMS` items, so a
//! list longer than that is the one other place the words differ; the lists here are shorter.

use std::collections::BTreeSet;

use super::apply::conditional_notes::core_held_terms;
use super::test_support::{FIGURES, figure};
use super::{
    NoteCoreConditional, NoteCoreConditionalId, NoteCoreContingency, NoteCoreContingencyId,
    NoteCoreHeldStopArm, NoteCoreHeldStopArmId, NoteCoreHeldStopTerm, NoteCoreHeldStopTermId,
    NoteCoreOrderFlow, NoteCoreOrderFlowId, NoteCoreStrategyDrive, NoteCoreStrategyDriveId,
    RefusalCoreOrder,
};
use vike_errors::List;
use vike_execution::testing::said;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{
    MountId, OrderClientId, OrderRequest, OrderStopAdjust, OrderStopAdjustTo, OrderType,
    RefusalOrderDenial, Venue, side_word,
};
use vike_risk::RefusalExecutionRisk;

/// The counts a `usize` hole is rendered at.
const COUNTS: [usize; 3] = [0, 1, usize::MAX];

/// The sides an `i32` hole is rendered at (no note of this family carries an `i64`).
const SIDES: [i32; 4] = [i32::MIN, -1, 1, i32::MAX];

/// The texts an id hole is rendered at: empty, plain, non-ASCII and a labelled route's word.
const TEXTS: [&str; 4] = ["", "op1-a0", "ЖЁЛТЫЙ-1", "bybit#ALT"];

/// The venues a line names.
const VENUES: [Venue; 3] = [Venue::Okx, Venue::Bybit, Venue::Polymarket];

/// The symbols a line names: empty, plain, non-ASCII.
fn symbols() -> [Symbol; 3] {
    [Symbol::EMPTY, Symbol::new("ETHUSDT"), Symbol::new("ЖЁЛТЫЙ-PERP")]
}

/// The order client ids a line names ([`TEXTS`]).
fn ids() -> [OrderClientId; 4] {
    TEXTS.map(OrderClientId::new)
}

/// The refusals a line carries: a plain lane, one with figures, and a combo leg's nesting one.
fn refusals() -> [RefusalExecutionRisk; 3] {
    let plain = RefusalExecutionRisk::Plain { denial: RefusalOrderDenial::OverMaxNotional };
    [
        plain.clone(),
        RefusalExecutionRisk::MountLeverageOver {
            gross_notional_after: 1e300,
            cap: -0.0,
            sizing_equity: 0.125,
        },
        RefusalExecutionRisk::Leg {
            symbol: Symbol::new("ЖЁЛТЫЙ-PERP"), refusal: Box::new(plain)
        },
    ]
}

/// `note` renders back: its checked code is its code, and its words, `Display` and the screen's alike, are `old`;
/// its id word goes into `built`.
macro_rules! renders {
    ($note:expr, $old:expr, $built:expr) => {{
        let (note, old): (_, String) = ($note, $old);
        assert_eq!(note.checked_error(), Some(note.error_code()), "{note:?} does not render back");
        assert_eq!(note.to_string(), old, "{note:?}: its words are the old line's");
        let screen = said(Some(&note.error_code()), "<not in the table>");
        assert_eq!(screen, old, "{note:?}: a screen's words");
        $built.insert(note.id().word());
    }};
}

/// Every `NoteCoreContingency` variant renders back to the words `apply/contingency.rs`, `apply/submit.rs` and
/// `apply/routed.rs` wrote, and every id is built.
#[test]
fn every_contingency_note_renders_back_to_its_words() {
    use NoteCoreContingency as N;
    let mut built = BTreeSet::new();
    let [a, b, c, d] = ids();
    let pairs = [(a.clone(), b), (c, d.clone()), (d, a)];
    for (x, y) in pairs {
        let (name, parent) = (&x, &y);
        renders!(
            N::OtoHeld { child: x.clone() },
            format!("OTO child {name} held pending parent fill"),
            built
        );
        let note = N::OtoReleased { child: x.clone(), parent: y.clone() };
        renders!(note, format!("OTO child {name} released by {parent} fill"), built);
        let note = N::OtoDropped { child: x.clone(), parent: y.clone() };
        renders!(note, format!("OTO child {name} dropped: parent {parent} terminated"), built);
        for word in ["OCO", "OUO"] {
            let (sib_name, filled_name) = (&x, &y);
            let note = N::SiblingDroppedHeld { law: word, sibling: x.clone(), filled: y.clone() };
            let old = format!("{word} sibling {sib_name} dropped (was held) on {filled_name} fill");
            renders!(note, old, built);
            let note = N::SiblingCanceled { law: word, sibling: x.clone(), filled: y.clone() };
            renders!(
                note,
                format!("{word} sibling {sib_name} canceled on {filled_name} fill"),
                built
            );
            for (live, why) in [(true, "not live in the registry"), (false, "not in the registry")]
            {
                let (law, sibling, filled) = (word, x.clone(), y.clone());
                let note = if live {
                    N::SiblingNotCancelledNotLive { law, sibling, filled }
                } else {
                    N::SiblingNotCancelledNotInRegistry { law, sibling, filled }
                };
                let old = format!(
                    "{word} sibling {sib_name} NOT cancelled: {why} (its twin {filled_name} filled; \
                     check the sibling at the venue)"
                );
                renders!(note, old, built);
            }
        }
        for left in FIGURES {
            let (sib_name, filled_name) = (&x, &y);
            let why = format!("on {filled_name} fill");
            let note = N::OuoResized { sibling: x.clone(), left, filled: y.clone() };
            renders!(note, format!("OUO sibling {sib_name} resized to {left} {why}"), built);
            let note = N::OuoResizedHeld { sibling: x.clone(), left, filled: y.clone() };
            let old =
                format!("OUO sibling {sib_name} resized to {left} (held) on {filled_name} fill");
            renders!(note, old, built);
            let note = N::OuoResizeDeferred { sibling: x.clone(), left, filled: y.clone() };
            let old = format!(
                "OUO sibling {sib_name} to be resized to {left} on {filled_name} fill, once its \
                 modify in flight ends"
            );
            renders!(note, old, built);
            let why = "once its modify ended";
            let note = N::OuoResizedAfterModify { sibling: x.clone(), left };
            renders!(note, format!("OUO sibling {sib_name} resized to {left} {why}"), built);
            let (leg, qty, twin) = (&x, left, &y);
            let note = N::DoubleFill { leg: x.clone(), qty, twin: y.clone() };
            let old = format!(
                "DOUBLE FILL: {leg} filled {qty} though its twin {twin} filled first (the venue filled \
                 both before the cancel landed): check the position at the venue"
            );
            renders!(note, old, built);
        }
        let order_client_id = &x;
        let old = format!("held bracket exit {order_client_id} canceled before its parent filled");
        renders!(N::HeldExitCanceled { exit: x.clone() }, old, built);
        let old = format!("held bracket exit {order_client_id} modified in place");
        renders!(N::HeldExitModified { exit: x.clone() }, old, built);
        let (sib_name, parent) = (&y, &y);
        let note = N::DeadExitSiblingDroppedHeld { sibling: y.clone(), exit: x.clone() };
        let old = format!(
            "OCO sibling {sib_name} dropped (was held): protective exit {order_client_id} died unfilled"
        );
        renders!(note, old, built);
        let note = N::DeadExitSiblingCanceled { sibling: y.clone(), exit: x.clone() };
        let old = format!(
            "OCO sibling {sib_name} canceled: protective exit {order_client_id} died unfilled"
        );
        renders!(note, old, built);
        let note = N::DeadExitSiblingsCanceled { exit: x.clone(), parent: y.clone() };
        let old = format!(
            "protective exit {order_client_id} died unfilled (parent {parent}); surviving OCO sibling CANCELED"
        );
        renders!(note, old, built);
        let note = N::DeadExitStopKept { exit: x.clone(), parent: y.clone() };
        let old = format!(
            "protective exit {order_client_id} died unfilled (parent {parent}); surviving OCO sibling KEPT"
        );
        renders!(note, old, built);
        let note = N::DeadExitNoSibling { exit: x.clone(), parent: y.clone() };
        let old = format!(
            "protective exit {order_client_id} died unfilled (parent {parent}); no OCO sibling left: NO stop \
             from this bracket"
        );
        renders!(note, old, built);
        for names in [vec![y.clone()], vec![y.clone(), x.clone(), y.clone()]] {
            let sibs = names.iter().map(OrderClientId::as_str).collect::<Vec<_>>().join(", ");
            let siblings = List::texts(names.iter());
            let note = N::DeadExitKeptNotStop { exit: x.clone(), parent: y.clone(), siblings };
            let old = format!(
                "protective exit {order_client_id} died unfilled (parent {parent}); surviving OCO sibling {sibs} \
                 KEPT, but it is not a stop: NO stop from this bracket"
            );
            renders!(note, old, built);
        }
    }
    let every: BTreeSet<&'static str> =
        NoteCoreContingencyId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
}

/// Every `NoteCoreConditional` variant renders back to the words `apply/conditional.rs` wrote, and every id is built.
#[test]
fn every_conditional_note_renders_back_to_its_words() {
    use NoteCoreConditional as N;
    let mut built = BTreeSet::new();
    for account in [
        AccountRef::sole_account_of(Venue::Okx),
        AccountRef::from_word("bybit#ALT").expect("a key"),
    ] {
        let refusal = RefusalCoreOrder::AccountStopped { account };
        let old = format!("ArmConditional REFUSED, nothing armed: {refusal}");
        renders!(N::AccountStopped { refusal }, old, built);
    }
    let fixed = [
        (
            N::IndexTrigger,
            "ArmConditional REFUSED: trigger_by Index — the core has no index lane".to_string(),
        ),
        (N::NoLevel, "ArmConditional: neither price nor trail set — ignored".to_string()),
        (N::TrailingNoMark, "trailing-stop REFUSED: no mark to seed the extreme".to_string()),
        (
            N::NoKindTerms,
            "ArmConditional REFUSED: an arm without a term its kind reads (a stop-limit's limit, \
             a trailing-limit's offset), or of a kind the core does not hold"
                .to_string(),
        ),
        (
            N::Unstatable,
            "ArmConditional REFUSED: the journal cannot state this arm whole (its kind or one of \
             its terms), so a restart would re-arm another order"
                .to_string(),
        ),
    ];
    for (note, old) in fixed {
        renders!(note, old, built);
    }
    for arm_id in ids() {
        let old = format!("ArmConditional: duplicate arm id {arm_id} — REFUSED");
        renders!(N::DuplicateArm { arm: arm_id.clone() }, old, built);
        renders!(
            N::Disarmed { arm: arm_id.clone() },
            format!("conditional {arm_id} DISARMED"),
            built
        );
        let old = format!("DisarmConditional: unknown arm id {arm_id} — ignored");
        renders!(N::UnknownArm { arm: arm_id.clone() }, old, built);
    }
    let every: BTreeSet<&'static str> =
        NoteCoreConditionalId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
}

/// `core_held_terms` as `apply/conditional.rs` had it, words and all: the arm note's two phrases, the reference
/// [`core_held_terms`]'s typed phrases must render back to.
fn old_terms(req: &OrderRequest, trigger: f64, limit: Option<f64>) -> (String, String) {
    let distance =
        req.trail_percent.map_or_else(|| req.trail.unwrap_or(0.0).to_string(), |p| format!("{p}%"));
    let mut when = if req.order_type == OrderType::TrailingTakeProfit {
        let (moves, from) = if req.side < 0 { ("rises", "low") } else { ("falls", "high") };
        format!("when the price {moves} {distance} off its {from}")
    } else if req.order_type.is_trailing() {
        let since =
            req.trigger_price.map_or(String::new(), |a| format!(" once it has reached {a}"));
        format!("when the price comes back {distance} from its best{since}")
    } else if req.order_type == OrderType::TakeProfit {
        format!("when the price touches {trigger}")
    } else {
        format!("when the price crosses {trigger}")
    };
    if let Some(a) = req.adjust {
        let target = match a.to {
            OrderStopAdjustTo::Stop { stop } => format!("a stop at {stop}"),
            OrderStopAdjustTo::StopLimit { stop, limit } => {
                format!("a stop-limit at {stop}, limit {limit}")
            }
            OrderStopAdjustTo::Trailing { stop, trail, trail_percent } => {
                let d = trail_percent
                    .map_or_else(|| trail.unwrap_or(0.0).to_string(), |p| format!("{p}%"));
                format!("a trailing stop from {stop} by {d}")
            }
        };
        when.push_str(&format!(", and once the price reaches {} it becomes {target}", a.at));
    }
    let sends = match (limit, req.limit_offset) {
        (Some(l), _) => format!("a limit at {l}"),
        (None, Some(o)) => format!("a limit {o} past the stop level it fires at"),
        (None, None) => "a market".to_string(),
    };
    (when, sends)
}

/// `phrase`'s id and the ids of the phrases it nests (a trail, an adjustment's `when` and target), into `out`.
fn phrase_ids(phrase: &NoteCoreHeldStopTerm, out: &mut BTreeSet<&'static str>) {
    use NoteCoreHeldStopTerm as T;
    out.insert(phrase.id().word());
    match phrase {
        T::ComesBack { distance }
        | T::ComesBackOnce { distance, .. }
        | T::RisesOffLow { distance }
        | T::FallsOffHigh { distance }
        | T::BecomesTrailing { distance, .. } => phrase_ids(distance, out),
        T::Adjusted { when, target, .. } => {
            phrase_ids(when, out);
            phrase_ids(target, out);
        }
        _ => {}
    }
}

/// Every shape of order a core holds, its figures the `k`-th rotation, with the limit its fire sends (a stop-limit's
/// and a take-profit's price, as `arm_reduce_only_stop` reads it): each kind, each trail form, each adjustment.
fn held_shapes(k: usize, side: i32) -> Vec<(OrderRequest, Option<f64>)> {
    let (x, y, z) = (figure(k, 0), figure(k, 1), figure(k, 2));
    let base = OrderRequest { side, qty: y, reduce_only: true, ..Default::default() };
    let of = |order_type: OrderType| OrderRequest { order_type, ..base.clone() };
    let adjusted = |to: OrderStopAdjustTo| OrderRequest {
        trigger_price: Some(x),
        adjust: Some(OrderStopAdjust { at: z, to }),
        ..of(OrderType::Stop)
    };
    vec![
        (OrderRequest { trigger_price: Some(x), ..of(OrderType::Stop) }, None),
        (
            OrderRequest { trigger_price: Some(x), price: Some(z), ..of(OrderType::TakeProfit) },
            Some(z),
        ),
        (
            OrderRequest { trigger_price: Some(x), price: Some(y), ..of(OrderType::StopLimit) },
            Some(y),
        ),
        (OrderRequest { trail: Some(y), ..of(OrderType::Trailing) }, None),
        (
            OrderRequest {
                trail_percent: Some(z),
                trigger_price: Some(x),
                ..of(OrderType::Trailing)
            },
            None,
        ),
        (OrderRequest { trail: None, ..of(OrderType::Trailing) }, None),
        (OrderRequest { trail: Some(z), ..of(OrderType::TrailingTakeProfit) }, None),
        (
            OrderRequest { trail: Some(x), limit_offset: Some(y), ..of(OrderType::TrailingLimit) },
            None,
        ),
        (adjusted(OrderStopAdjustTo::Stop { stop: y }), None),
        (adjusted(OrderStopAdjustTo::StopLimit { stop: y, limit: z }), None),
        (
            adjusted(OrderStopAdjustTo::Trailing { stop: y, trail: Some(z), trail_percent: None }),
            None,
        ),
        (
            adjusted(OrderStopAdjustTo::Trailing { stop: y, trail: None, trail_percent: Some(x) }),
            None,
        ),
        (adjusted(OrderStopAdjustTo::Trailing { stop: y, trail: None, trail_percent: None }), None),
    ]
}

/// Every `NoteCoreHeldStopArm` variant renders back to the words `apply/conditional.rs`'s arm and
/// `strategy_drive/conditionals.rs`'s fire wrote, its arm sentence's phrases (`NoteCoreHeldStopTerm`) to the words
/// `core_held_terms` wrote, and every id of both is built.
#[test]
fn every_core_held_stop_note_renders_back_to_its_words() {
    use NoteCoreHeldStopArm as N;
    use NoteCoreHeldStopTerm as T;
    let (mut built, mut terms) = (BTreeSet::new(), BTreeSet::new());
    let mounts: [Option<&'static str>; 3] = [None, Some("maker_a"), Some("bybit#ALT")];
    for k in 0..FIGURES.len() {
        for side in [-1, 1] {
            for (req, limit) in held_shapes(k, side) {
                let trigger = figure(k, 3);
                let (when, sends) = core_held_terms(&req, trigger, limit);
                let (old_when, old_sends) = old_terms(&req, trigger, limit);
                assert_eq!(when.to_string(), old_when, "{req:?}: when it fires");
                assert_eq!(sends.to_string(), old_sends, "{req:?}: what it sends");
                for phrase in [&when, &sends] {
                    assert_eq!(phrase.checked_error(), Some(phrase.error_code()), "{phrase:?}");
                    phrase_ids(phrase, &mut terms);
                }
                let kind = req.order_type.clone();
                let (what, old_what) = match (req.adjust.is_some(), req.trail_percent.is_some()) {
                    (true, _) => {
                        (T::LacksAdjustable { kind }, format!("adjustable {}", req.order_type))
                    }
                    (_, true) => (T::LacksPercent { kind }, format!("percent {}", req.order_type)),
                    _ => (T::LacksKind { kind }, req.order_type.to_string()),
                };
                assert_eq!(what.to_string(), old_what, "{req:?}: what the row lacks");
                terms.insert(what.id().word());
                // each cancel shape on each venue: armed under the operator's id or none, by a mount or none
                let named_ids = [None, Some(ids()[1].clone()), Some(ids()[3].clone())];
                let shapes = named_ids.iter().flat_map(|n| mounts.map(|m| (n.clone(), m)));
                for (i, (named, mount)) in shapes.enumerate() {
                    let (venue, symbol) = (VENUES[i % VENUES.len()], symbols()[i % 3]);
                    let req = OrderRequest { venue, symbol, ..req.clone() };
                    let arm_id = &ids()[i % 4];
                    let position = figure(k, 4 + i);
                    let cancel = match (named.clone(), mount) {
                        (None, None) => T::CancelById,
                        (Some(named), None) => T::CancelByIdOrNamed { named },
                        (None, Some(mount)) => T::CancelByIdMount { mount },
                        (Some(named), Some(mount)) => T::CancelByIdOrNamedMount { named, mount },
                    };
                    terms.insert(cancel.id().word());
                    let (side, qty) = (side_word(req.side), req.qty);
                    let order = T::Order { side, qty, venue, symbol };
                    terms.insert(order.id().word());
                    let note = N::Armed {
                        arm: arm_id.clone(),
                        order: Box::new(order),
                        when: Box::new(when.clone()),
                        position,
                        venue,
                        what: Box::new(what.clone()),
                        sends: Box::new(sends.clone()),
                        cancel: Box::new(cancel),
                    };
                    let (when, sends, what) = (&old_when, &old_sends, &old_what);
                    let by = match mount {
                        Some(m) => format!(
                            " Armed by the strategy mount `{m}`, which cancels it with its own mass-cancel."
                        ),
                        None => String::new(),
                    };
                    let or_named = named.map_or(String::new(), |id| format!(" or by {id}"));
                    let old = format!(
                        "CORE-HELD STOP {arm_id} armed: {} {} {} {} {when} \
                         (reduce-only; the position now is {position}). {} has NO native reduce-only {what}, so THIS \
                         NODE holds it: it protects only while the node runs, NOT through an outage or a restart gap. At the \
                         trigger it sends {sends} for at most the open position, or drops itself if there is \
                         none. Cancel it by this id{or_named}.{by}",
                        side_word(req.side),
                        req.qty,
                        req.venue,
                        req.symbol,
                        req.venue,
                    );
                    renders!(note, old, built);
                }
            }
        }
    }
    // the fire: its part past the position refused, dropped with nothing to send, fired
    for (i, (venue, symbol)) in VENUES.into_iter().zip(symbols()).enumerate() {
        let arm_id = ids()[i].clone();
        for (k, why) in refusals().into_iter().enumerate() {
            let qty = figure(k, 0);
            let (arm, venue_word, symbol_word) = (arm_id.clone(), venue.word(), symbol.as_str());
            for closing in [true, false] {
                let lead = if closing {
                    "fired with its position already closing (the closes in flight cover it)"
                } else {
                    "fired larger than the position: the close went out"
                };
                let (arm, refusal) = (arm.clone(), why.clone());
                let note = if closing {
                    N::FirePastPositionClosing { arm, venue, symbol, qty, refusal }
                } else {
                    N::FirePastPositionLarger { arm, venue, symbol, qty, refusal }
                };
                let (venue, symbol) = (venue_word, symbol_word);
                let old = format!(
                    "STOP {arm_id} on {venue} {symbol} {lead}, and the {qty} past it would open the other way, so it was NOT \
                     sent ({why})"
                );
                renders!(note, old, built);
            }
        }
        for trigger in FIGURES {
            let (venue_word, symbol_word) = (venue.word(), symbol.as_str());
            let whys = [
                (true, "there is no position on its side to reduce"),
                (
                    false,
                    "the closes already in flight (market closes, crossing limits and the limits a fire \
                     released) cover the whole position (if they fail the position is UNPROTECTED: re-arm \
                     the stop)",
                ),
            ];
            for (none, why) in whys {
                let arm = arm_id.clone();
                let note = if none {
                    N::FireDroppedNoPosition { arm, venue, symbol, trigger }
                } else {
                    N::FireDroppedClosesCover { arm, venue, symbol, trigger }
                };
                let (venue, symbol) = (venue_word, symbol_word);
                let old = format!(
                    "REDUCE-ONLY STOP DROPPED: core-held stop {arm_id} on {venue} {symbol} fired at {trigger} but \
                     {why}, so NOTHING was sent"
                );
                renders!(note, old, built);
            }
            for f_side in SIDES {
                let (qty, side) = (figure(i, 1), side_word(f_side));
                let lists = [vec![], ids()[..1].to_vec(), ids().to_vec()];
                for limit in [None, Some(figure(i, 2))] {
                    for order_client_ids in &lists {
                        for refused in [true, false] {
                            if order_client_ids.is_empty() && !refused {
                                continue; // an empty fire is refused at once, always
                            }
                            let arm = arm_id.clone();
                            let sent = (!order_client_ids.is_empty())
                                .then(|| List::texts(order_client_ids));
                            let note = match (limit, sent) {
                                (None, None) => {
                                    N::FiredNoOrder { arm, trigger, side, qty, venue, symbol }
                                }
                                (None, Some(sent)) if refused => {
                                    N::FiredRefused { arm, trigger, side, qty, venue, symbol, sent }
                                }
                                (None, Some(sent)) => {
                                    N::FiredSpent { arm, trigger, side, qty, venue, symbol, sent }
                                }
                                (Some(limit), None) => N::FiredLimitNoOrder {
                                    arm,
                                    trigger,
                                    side,
                                    qty,
                                    venue,
                                    symbol,
                                    limit,
                                },
                                (Some(limit), Some(sent)) if refused => N::FiredLimitRefused {
                                    arm,
                                    trigger,
                                    side,
                                    qty,
                                    venue,
                                    symbol,
                                    limit,
                                    sent,
                                },
                                (Some(limit), Some(sent)) => N::FiredLimitSpent {
                                    arm,
                                    trigger,
                                    side,
                                    qty,
                                    venue,
                                    symbol,
                                    limit,
                                    sent,
                                },
                            };
                            let sent = if order_client_ids.is_empty() {
                                "no order".to_string()
                            } else {
                                order_client_ids
                                    .iter()
                                    .map(OrderClientId::as_str)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            };
                            let verdict = if refused {
                                "that order was REFUSED at once, so the position is UNPROTECTED: re-arm the stop"
                            } else {
                                "the stop is spent: if that order is refused or fills only in part, the rest of the \
                                 position is UNPROTECTED (re-arm the stop)"
                            };
                            let order = limit
                                .map_or_else(|| "market".to_string(), |l| format!("limit at {l}"));
                            let (venue, symbol) = (venue_word, symbol_word);
                            let old = format!(
                                "CORE-HELD STOP {arm_id} FIRED at {trigger}: {} {qty} {venue} {symbol} reduce-only {order} sent \
                                 as {sent}; {verdict}",
                                side_word(f_side),
                            );
                            renders!(note, old, built);
                        }
                    }
                }
            }
        }
    }
    let every: BTreeSet<&'static str> =
        NoteCoreHeldStopArmId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every arm and fire id is built");
    let every: BTreeSet<&'static str> =
        NoteCoreHeldStopTermId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(terms, every, "every phrase id is built");
}

/// Every `NoteCoreStrategyDrive` variant renders back to the words `strategy_drive.rs`, `strategy_drive/hooks.rs`
/// and `strategy_drive/broker_drain.rs` wrote, and every id is built.
#[test]
fn every_strategy_drive_note_renders_back_to_its_words() {
    use NoteCoreStrategyDrive as N;
    let mut built = BTreeSet::new();
    for (slot, rows) in COUNTS.into_iter().zip(COUNTS.into_iter().rev()) {
        for id in ["", "maker_a", "bybit#ALT"] {
            let old = format!(
                "BUFFERED ORDER DROPPED: mount {slot} (`{id}`)'s step broker was dropped holding {rows} buffered verb(s) \
                 no drain reached; none was sent"
            );
            let mount = vike_model::MountId::new(id);
            renders!(N::BufferedDropped { slot, mount, rows }, old, built);
        }
    }
    let intervals = [BarInterval::from_word("1m"), BarInterval::from_word("15m")]
        .map(|i| i.expect("an interval"));
    for (word, interval) in
        ["maker_a", "ЖЁЛТЫЙ", "bybit#ALT"].into_iter().zip(intervals.into_iter().cycle())
    {
        let mount = MountId::from(word);
        let id = word;
        let old = format!(
            "PARAMS REFUSED: mount `{id}` is stopped by its not-active policy; `vike-trader trade strategy resume \
             {id}` runs it again"
        );
        renders!(N::ParamsStopped { mount }, old, built);
        let want = word.to_string();
        let old = format!("PARAMS REFUSED: no live strategy mount with id `{want}`");
        renders!(N::ParamsNoSuchMount { mount: want.clone() }, old, built);
        renders!(
            N::ReplyNoMount { mount },
            format!("REPLY DROPPED: no live strategy mount with id `{mount}`"),
            built
        );
        let old = format!("REPLY DROPPED: mount `{mount}` was sent a parcel of another type");
        renders!(N::ReplyWrongParcel { mount }, old, built);
        for (venue, symbol) in VENUES.into_iter().zip(symbols()) {
            let symbol = symbol.as_str().to_string();
            let old =
                format!("PARAMS REFUSED: no live strategy mount on {venue}/{symbol} @ {interval}");
            renders!(N::ParamsNoMountOn { venue, symbol: symbol.clone(), interval }, old, built);
            for hearers in [vec!["maker_a", "maker_b"], vec![word, "", word]] {
                let ids: Vec<String> = hearers.iter().map(|h| format!("`{h}`")).collect();
                let (count, mounts) = (hearers.len(), List::texts(&ids));
                let note =
                    N::ParamsAmbiguous { count, venue, symbol: symbol.clone(), interval, mounts };
                let old = format!(
                    "PARAMS REFUSED: {} mounts share {venue}/{symbol} @ {interval} ({}) — \
                     address one by mount id",
                    hearers.len(),
                    ids.join(", ")
                );
                renders!(note, old, built);
            }
            let (mv, ms, mi) = (Venue::Okx, "ЖЁЛТЫЙ".to_string(), "5m".to_string());
            let note = N::ParamsOtherSeries {
                mount,
                runs_venue: mv,
                runs_symbol: ms.clone(),
                runs_interval: mi.clone(),
                venue,
                symbol: symbol.clone(),
                interval,
            };
            let old = format!(
                "PARAMS REFUSED: mount `{want}` runs {mv}/{ms} @ {mi}, not {venue}/{symbol} @ \
                 {interval} (the sender's view of it is stale)"
            );
            renders!(note, old, built);
        }
    }
    renders!(N::ParamsEmptyId, "PARAMS REFUSED: empty mount id".to_string(), built);
    for order_client_id in ids() {
        for why in refusals() {
            let note = N::ModifyRefused { order: order_client_id.clone(), refusal: why.clone() };
            let old = format!(
                "strategy modify of order {order_client_id} REFUSED, its terms kept: {why}"
            );
            renders!(note, old, built);
        }
        // the budget latch's and the leverage cap's pre-gate refusal: its denial's word, as its plain lane
        let denial = RefusalOrderDenial::MountBudgetLatch;
        let note = N::ModifyRefused {
            order: order_client_id.clone(),
            refusal: RefusalExecutionRisk::Plain { denial },
        };
        let old =
            format!("strategy modify of order {order_client_id} REFUSED, its terms kept: {denial}");
        renders!(note, old, built);
    }
    // an account rule's cut (`broker_drain.rs`'s `tell_orders_resized`): a note born with this template
    for (id, (asked, sent)) in ["maker_a", "ЖЁЛТЫЙ"].into_iter().zip([(10.0, 6.0), (0.3, 0.125)])
    {
        let mount = MountId::from(id);
        let old = format!(
            "ORDER REDUCED by an account rule of [risk]: mount `{id}`'s order from {asked} to {sent}, before it left"
        );
        renders!(N::OrderReduced { mount, asked, sent }, old, built);
    }
    let every: BTreeSet<&'static str> =
        NoteCoreStrategyDriveId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
}

/// Every `NoteCoreOrderFlow` variant renders back: the rebalance's end and the pre-trade line to the words
/// `rebalance.rs` and `cold/data_delay.rs` wrote, the two unrouted lines to their new words (the module doc), and every
/// id is built.
#[test]
fn every_order_flow_note_renders_back_to_its_words() {
    use NoteCoreOrderFlow as N;
    let mut built = BTreeSet::new();
    for ((order, venue), symbol) in
        ids().into_iter().zip(VENUES.into_iter().cycle()).zip(symbols().into_iter().cycle())
    {
        for kind in ["Accepted", "Rejected", "Denied", "Canceled", "Expired", "Filled"] {
            let note = N::UnroutedEvent { kind, order: order.clone(), venue, symbol };
            let old = format!(
                "order event {kind} for {order} ({venue} {symbol}) reached no strategy: no mount minted it"
            );
            renders!(note, old, built);
        }
        for (k, side) in SIDES.into_iter().enumerate() {
            let (qty, price) = (figure(k, 0), figure(k, 1));
            let note = N::UnroutedFill { side, qty, symbol, price, order: order.clone() };
            let old = format!(
                "fill {side} {qty} {symbol} @ {price} for {order} reached no strategy: no mount minted its order"
            );
            renders!(note, old, built);
        }
        for delay in ["delayed", "frozen"] {
            let note = N::PricedOffDelayed { order: order.clone(), symbol, delay };
            let old = format!(
                "PRE-TRADE {order} {symbol}: priced off {delay} data (recorded with the order; not a gate)"
            );
            renders!(note, old, built);
        }
    }
    for (rebalance, mount_id) in
        [("rebalance r1", "maker_a"), ("", "ЖЁЛТЫЙ"), ("rebalance `x`", "bybit#ALT")]
    {
        let mount = MountId::from(mount_id);
        let line = "FILLED: every child went as planned".to_string();
        let note = N::RebalanceFilled { rebalance: rebalance.to_string(), mount };
        renders!(note, format!("{rebalance} of mount {mount_id} {line}"), built);
        for cause in ["operator", "venue"] {
            let note = N::RebalanceEnded { rebalance: rebalance.to_string(), mount, cause };
            let line = format!("ENDED: {cause}");
            renders!(note, format!("{rebalance} of mount {mount_id} {line}"), built);
        }
    }
    let every: BTreeSet<&'static str> =
        NoteCoreOrderFlowId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
}
