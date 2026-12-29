//! The per-owner closing-only law (`crate::closing_only`), step by step as door spec §1 numbers it, its fold (§2), a
//! fire's part, the stop-the-strategy-first rule (§2b) and the control door's list question.

use crate::OrderShape;
use crate::closing_only::*;
use vike_model::{MountId, OrderType, Venue};

/// A plain limit leg: not flagged, no parents, no modify, no group.
fn leg(side: i32, qty: f64) -> ClosingLeg {
    ClosingLeg {
        side,
        qty,
        reduce_only: false,
        kind: OrderType::Limit,
        ahead: 0.0,
        was: None,
        arm: false,
        oco: None,
    }
}

/// A modify of an order with `left` unfilled and its flag `reduce_only`, to `qty`.
fn modify(side: i32, qty: f64, left: f64, reduce_only: bool, how: ClosingModify) -> ClosingLeg {
    ClosingLeg { was: Some(ClosingWas { left, reduce_only, how }), ..leg(side, qty) }
}

/// An owner holding `share` alone on `venue`: the account's net is its share, nothing rests.
fn book(venue: Venue, share: f64) -> ClosingBook {
    ClosingBook {
        venue,
        cash: false,
        share,
        resting: 0.0,
        unflagged_resting: 0.0,
        net: share,
        venue_flagged: 0.0,
    }
}

fn judged(mut legs: Vec<ClosingLeg>, book: &ClosingBook) -> (ClosingVerdict, Vec<bool>) {
    let verdict = closing_only_admits(&mut legs, book);
    (verdict, legs.iter().map(|l| l.reduce_only).collect())
}

/// Step 1.
#[test]
fn an_empty_verb_is_admitted() {
    assert_eq!(closing_only_admits(&mut [], &book(Venue::Binance, 0.0)), ClosingVerdict::Admit);
}

/// Step 2: an arm is judged by the share alone, never flagged and in no count, so an untrusted clip and a full
/// room do not reach it.
#[test]
fn an_arm_is_judged_by_the_share_alone_and_never_flagged() {
    let arm = |side, qty| ClosingLeg { arm: true, ..leg(side, qty) };
    let mut crowded = book(Venue::Binance, 1.0);
    crowded.resting = 1.0;
    crowded.unflagged_resting = 1.0;
    assert_eq!(judged(vec![arm(-1, 1.0)], &crowded), (ClosingVerdict::Admit, vec![false]));
    assert_eq!(judged(vec![arm(-1, 1.5)], &crowded).0, ClosingVerdict::Refuse, "past the share");
    assert_eq!(
        judged(vec![arm(1, 0.5)], &crowded).0,
        ClosingVerdict::Refuse,
        "it adds to the share"
    );
}

/// Steps 7 and 8: a close the share covers is admitted, and on a clipping venue it leaves flagged.
#[test]
fn a_covered_close_is_admitted_and_flagged_on_clip() {
    let b = book(Venue::Binance, 1.0);
    assert_eq!(judged(vec![leg(-1, 1.0)], &b), (ClosingVerdict::AdmitFlagged, vec![true]));
    let sent_flagged = ClosingLeg { reduce_only: true, ..leg(-1, 1.0) };
    assert_eq!(
        judged(vec![sent_flagged], &b),
        (ClosingVerdict::Admit, vec![true]),
        "already flagged"
    );
    let short = book(Venue::Bybit, -2.0);
    assert_eq!(judged(vec![leg(1, 0.5)], &short), (ClosingVerdict::AdmitFlagged, vec![true]));
}

/// Steps 3 and 9: off clip (a venue that does not clip, or a `Cash` symbol) the count alone guards and no flag is
/// set or cleared.
#[test]
fn off_clip_no_flag_is_set_or_cleared() {
    let oanda = book(Venue::Oanda, 1.0);
    assert_eq!(judged(vec![leg(-1, 1.0)], &oanda), (ClosingVerdict::Admit, vec![false]));
    let flagged = ClosingLeg { reduce_only: true, ..leg(-1, 1.0) };
    assert_eq!(judged(vec![flagged], &oanda), (ClosingVerdict::Admit, vec![true]));
    let cash = ClosingBook { cash: true, ..book(Venue::Binance, 1.0) };
    assert_eq!(judged(vec![leg(-1, 1.0)], &cash), (ClosingVerdict::Admit, vec![false]));
    assert_eq!(
        judged(vec![leg(-1, 1.5)], &oanda).0,
        ClosingVerdict::Refuse,
        "the count still guards"
    );
}

/// Step 7: the owner's own resting closes take room first; a leg past what is left is refused and left as it came.
#[test]
fn a_leg_past_the_room_is_refused_and_left_as_it_came() {
    let b = ClosingBook { resting: 0.4, ..book(Venue::Binance, 1.0) };
    assert_eq!(judged(vec![leg(-1, 0.7)], &b), (ClosingVerdict::Refuse, vec![false]));
    assert_eq!(judged(vec![leg(-1, 0.6)], &b), (ClosingVerdict::AdmitFlagged, vec![true]));
    let full = ClosingBook { resting: 1.0, ..book(Venue::Oanda, 1.0) };
    assert_eq!(judged(vec![leg(-1, 0.1)], &full).0, ClosingVerdict::Refuse, "no room is left");
}

/// Step 7: an opening is never a close, and an owner with no share closes nothing.
#[test]
fn an_opening_leg_is_refused() {
    assert_eq!(judged(vec![leg(1, 0.5)], &book(Venue::Binance, 1.0)).0, ClosingVerdict::Refuse);
    assert_eq!(judged(vec![leg(-1, 0.5)], &book(Venue::Binance, 0.0)).0, ClosingVerdict::Refuse);
    assert_eq!(judged(vec![leg(-1, 0.5)], &book(Venue::Oanda, 0.0)).0, ClosingVerdict::Refuse);
    let mixed = vec![leg(-1, 0.2), leg(1, 0.2)];
    assert_eq!(
        judged(mixed, &book(Venue::Oanda, 1.0)).0,
        ClosingVerdict::Refuse,
        "every leg opposes"
    );
}

/// Steps 5 and 6: an own unflagged close on a clipping venue may be cut there, so the clip is untrusted and every
/// counted leg is refused; step 4's modify and an arm still pass, and off clip the count decides.
#[test]
fn an_untrusted_clip_refuses_every_counted_leg_but_not_step_4_or_an_arm() {
    let untrusted =
        ClosingBook { resting: 0.2, unflagged_resting: 0.2, ..book(Venue::Binance, 1.0) };
    assert_eq!(judged(vec![leg(-1, 0.1)], &untrusted).0, ClosingVerdict::Refuse);
    let kept = modify(-1, 0.3, 0.5, true, ClosingModify::Native);
    assert_eq!(judged(vec![kept], &untrusted), (ClosingVerdict::Admit, vec![true]));
    let arm = ClosingLeg { arm: true, ..leg(-1, 0.5) };
    assert_eq!(judged(vec![arm], &untrusted).0, ClosingVerdict::Admit);
    let off = ClosingBook { venue: Venue::Oanda, ..untrusted };
    assert_eq!(judged(vec![leg(-1, 0.1)], &off).0, ClosingVerdict::Admit, "0.1 + 0.2 fits 1");
}

/// Step 4 on clip: a modify that does not grow is admitted unjudged by the count; a `Native` keeps the order's flag,
/// a `NewFirst` stays as sent, a `Body` is flagged when the flag fits, else as its original was.
#[test]
fn a_modify_that_does_not_grow_keeps_its_flag_by_how_it_reaches_the_venue() {
    let b = ClosingBook { resting: 1.0, ..book(Venue::Binance, 1.0) };
    let native = |was_flagged| modify(-1, 0.5, 0.5, was_flagged, ClosingModify::Native);
    assert_eq!(judged(vec![native(true)], &b), (ClosingVerdict::Admit, vec![true]));
    assert_eq!(judged(vec![native(false)], &b), (ClosingVerdict::Admit, vec![false]));

    let new_first = |sent| ClosingLeg {
        reduce_only: sent,
        ..modify(-1, 0.4, 0.5, false, ClosingModify::NewFirst)
    };
    assert_eq!(judged(vec![new_first(false)], &b), (ClosingVerdict::Admit, vec![false]));
    assert_eq!(judged(vec![new_first(true)], &b), (ClosingVerdict::AdmitFlagged, vec![true]));

    let body = |was_flagged| modify(-1, 0.5, 0.5, was_flagged, ClosingModify::Body);
    assert_eq!(
        judged(vec![body(false)], &b),
        (ClosingVerdict::AdmitFlagged, vec![true]),
        "the flag fits"
    );
    let thin = ClosingBook { net: 0.3, ..b };
    assert_eq!(
        judged(vec![body(false)], &thin),
        (ClosingVerdict::Admit, vec![false]),
        "as its original"
    );
    assert_eq!(
        judged(vec![body(true)], &thin),
        (ClosingVerdict::Admit, vec![true]),
        "as its original"
    );
}

/// Step 4: a modify that grows is a new leg, counted; on clip a growing `Native` of an unflagged order is refused
/// (a venue modify cannot set the flag it would need).
#[test]
fn a_modify_that_grows_is_a_new_leg() {
    let b = book(Venue::Binance, 1.0);
    let grows = |was_flagged, how| modify(-1, 0.8, 0.5, was_flagged, how);
    assert_eq!(judged(vec![grows(false, ClosingModify::Native)], &b).0, ClosingVerdict::Refuse);
    assert_eq!(
        judged(vec![grows(true, ClosingModify::Native)], &b),
        (ClosingVerdict::Admit, vec![true])
    );
    assert_eq!(
        judged(vec![grows(false, ClosingModify::NewFirst)], &b),
        (ClosingVerdict::AdmitFlagged, vec![true])
    );
    let past = |how| modify(-1, 1.2, 0.5, true, how);
    assert_eq!(
        judged(vec![past(ClosingModify::Native)], &b).0,
        ClosingVerdict::Refuse,
        "past the share"
    );
    let oanda = book(Venue::Oanda, 1.0);
    assert_eq!(
        judged(vec![grows(false, ClosingModify::Native)], &oanda),
        (ClosingVerdict::Admit, vec![false])
    );
}

/// Step 4 off clip: a `Native` or `NewFirst` that does not grow is admitted, a `Body` is counted.
#[test]
fn off_clip_a_body_is_counted() {
    let b = book(Venue::Oanda, 0.3);
    assert_eq!(
        judged(vec![modify(-1, 0.5, 0.5, false, ClosingModify::Body)], &b).0,
        ClosingVerdict::Refuse
    );
    assert_eq!(
        judged(vec![modify(-1, 0.5, 0.5, false, ClosingModify::Native)], &b).0,
        ClosingVerdict::Admit
    );
    assert_eq!(
        judged(vec![modify(-1, 0.5, 0.5, false, ClosingModify::NewFirst)], &b).0,
        ClosingVerdict::Admit
    );
    assert_eq!(
        judged(vec![modify(-1, 0.3, 0.5, false, ClosingModify::Body)], &b).0,
        ClosingVerdict::Admit
    );
}

/// Step 7: on clip an OCO group counts once, at its largest leg (the venue fills one); off clip each leg counts.
#[test]
fn an_oco_group_counts_once_on_clip_and_each_leg_off_it() {
    let pair = || {
        vec![
            ClosingLeg { oco: Some(1), ..leg(-1, 0.8) },
            ClosingLeg { oco: Some(1), ..leg(-1, 0.6) },
        ]
    };
    assert_eq!(judged(pair(), &book(Venue::Binance, 1.0)).0, ClosingVerdict::AdmitFlagged);
    assert_eq!(judged(pair(), &book(Venue::Oanda, 1.0)).0, ClosingVerdict::Refuse);
    let apart = vec![leg(-1, 0.8), leg(-1, 0.6)];
    assert_eq!(
        judged(apart, &book(Venue::Binance, 1.0)).0,
        ClosingVerdict::Refuse,
        "no group: summed"
    );
}

/// Step 7: a leg counts with its OTO parents ahead of it on its side.
#[test]
fn an_oto_leg_counts_with_its_parents_ahead() {
    let b = book(Venue::Oanda, 1.0);
    assert_eq!(
        judged(vec![ClosingLeg { ahead: 0.7, ..leg(-1, 0.5) }], &b).0,
        ClosingVerdict::Refuse
    );
    assert_eq!(
        judged(vec![ClosingLeg { ahead: 0.5, ..leg(-1, 0.5) }], &b).0,
        ClosingVerdict::Admit
    );
}

/// Step 8: the flag fits only within the account's net, past the flagged closes the venue counts at placement
/// (binance and aster count no trigger kind) and the verb's legs flagged before; a leg that does not fit is
/// admitted plain.
#[test]
fn the_flag_fits_only_within_the_net_and_the_venues_flagged_closes() {
    let crowded = ClosingBook { venue_flagged: 0.8, ..book(Venue::Binance, 1.0) };
    assert_eq!(judged(vec![leg(-1, 0.5)], &crowded), (ClosingVerdict::Admit, vec![false]));
    let stop = ClosingLeg { kind: OrderType::Stop, ..leg(-1, 0.5) };
    assert_eq!(
        judged(vec![stop.clone()], &crowded),
        (ClosingVerdict::AdmitFlagged, vec![true]),
        "binance"
    );
    let bybit = ClosingBook { venue: Venue::Bybit, ..crowded };
    assert_eq!(
        judged(vec![stop], &bybit),
        (ClosingVerdict::Admit, vec![false]),
        "bybit counts a stop"
    );

    let against_net = ClosingBook { net: -1.0, ..book(Venue::Binance, 1.0) };
    assert_eq!(judged(vec![leg(-1, 0.5)], &against_net), (ClosingVerdict::Admit, vec![false]));
    let thin = ClosingBook { net: 0.4, ..book(Venue::Binance, 1.0) };
    assert_eq!(judged(vec![leg(-1, 0.5)], &thin), (ClosingVerdict::Admit, vec![false]));

    let wide = ClosingBook { share: 2.0, net: 1.0, ..book(Venue::Bybit, 2.0) };
    let two = vec![leg(-1, 0.6), leg(-1, 0.6)];
    assert_eq!(
        judged(two, &wide),
        (ClosingVerdict::AdmitFlagged, vec![true, false]),
        "the second does not fit"
    );
}

/// Step 8: a kind the venue cannot flag leaves plain (binance takes no flag on a trailing order).
#[test]
fn a_kind_the_venue_cannot_flag_leaves_plain() {
    let trailing = ClosingLeg { kind: OrderType::Trailing, ..leg(-1, 0.5) };
    assert_eq!(
        judged(vec![trailing], &book(Venue::Binance, 1.0)),
        (ClosingVerdict::Admit, vec![false])
    );
}

/// A fire's part: on an untrusted clip the owner's unflagged closes go first; else the room left by its resting
/// closes, none for an opening.
#[test]
fn a_fire_takes_the_part_the_room_allows() {
    let b = ClosingBook { resting: 0.4, ..book(Venue::Binance, 1.0) };
    let ClosingFire::Part(part) = closing_only_part(&leg(-1, 0.9), &b) else { panic!("a part") };
    assert!((part - 0.6).abs() < 1e-9, "{part}");
    assert_eq!(closing_only_part(&leg(-1, 0.3), &b), ClosingFire::Part(0.3));
    assert_eq!(closing_only_part(&leg(1, 0.3), &b), ClosingFire::Part(0.0), "an opening");
    assert_eq!(closing_only_part(&leg(-1, 0.0), &b), ClosingFire::Part(0.0));
    let full = ClosingBook { resting: 1.0, ..b };
    assert_eq!(closing_only_part(&leg(-1, 0.3), &full), ClosingFire::Part(0.0), "no room");

    let untrusted = ClosingBook { unflagged_resting: 0.4, ..b };
    assert_eq!(closing_only_part(&leg(-1, 0.3), &untrusted), ClosingFire::CancelOwnFirst);
    let off = ClosingBook { venue: Venue::Oanda, ..untrusted };
    assert_eq!(closing_only_part(&leg(-1, 0.3), &off), ClosingFire::Part(0.3));
}

fn row(side: i32, qty: f64, flagged: bool, owner: ClosingOwner) -> ClosingRow {
    ClosingRow {
        side,
        qty,
        body: None,
        child_left: 0.0,
        kind: OrderType::Limit,
        flagged,
        owner,
        oco: None,
        early_cancel: false,
    }
}

fn ask(venue: Venue, owner: ClosingOwner) -> ClosingAsk {
    ClosingAsk { side: -1, owner, share: 1.0, net: 2.0, venue, cash: false }
}

/// §2: the owner's book counts its own rows on its side only; another owner's row never counts against it, but
/// every owner's flagged close counts where the venue clips.
#[test]
fn the_fold_counts_the_owners_own_rows_and_every_flagged_close() {
    let maker = ClosingOwner::Mount(MountId::new("maker_a"));
    let other = ClosingOwner::Mount(MountId::new("taker_b"));
    let rows = [
        row(-1, 0.3, true, maker),
        row(-1, 0.2, false, maker),
        row(-1, 0.5, true, other),
        row(-1, 0.7, false, ClosingOwner::Operator),
        row(-1, 0.1, true, ClosingOwner::Unaccounted),
        row(1, 0.4, true, maker),
    ];
    let b = fold_closing_book(&rows, ask(Venue::Binance, maker));
    assert!((b.resting - 0.5).abs() < 1e-9, "{b:?}");
    assert!((b.unflagged_resting - 0.2).abs() < 1e-9, "{b:?}");
    assert!((b.venue_flagged - 0.9).abs() < 1e-9, "{b:?}");
    assert_eq!((b.share, b.net, b.venue, b.cash), (1.0, 2.0, Venue::Binance, false));

    let operator = fold_closing_book(&rows, ask(Venue::Binance, ClosingOwner::Operator));
    assert!(
        (operator.resting - 0.7).abs() < 1e-9 && (operator.unflagged_resting - 0.7).abs() < 1e-9
    );
}

/// §2: a row in a cancel-first modify counts once at the larger of it and its body; a working parent counts less
/// its child; an OCO group counts once on clip; an early cancel and (on binance and aster) a trigger kind leave the
/// venue's flagged closes, while the early cancel still counts in its owner's book.
#[test]
fn the_fold_counts_each_row_once_at_its_size() {
    let me = ClosingOwner::Operator;
    let body = ClosingRow { body: Some(0.5), ..row(-1, 0.2, false, me) };
    let parent = ClosingRow { child_left: 0.1, ..row(-1, 0.4, false, me) };
    let b = fold_closing_book(&[body, parent], ask(Venue::Oanda, me));
    assert!((b.resting - 0.8).abs() < 1e-9, "{b:?}");

    let oco = |qty| ClosingRow { oco: Some(7), ..row(-1, qty, true, me) };
    let clip = fold_closing_book(&[oco(0.4), oco(0.6)], ask(Venue::Bybit, me));
    assert!(
        (clip.resting - 0.6).abs() < 1e-9 && (clip.venue_flagged - 0.6).abs() < 1e-9,
        "{clip:?}"
    );
    let off = fold_closing_book(&[oco(0.4), oco(0.6)], ask(Venue::Oanda, me));
    assert!((off.resting - 1.0).abs() < 1e-9, "{off:?}");

    let early = ClosingRow { early_cancel: true, ..row(-1, 0.3, true, me) };
    let b = fold_closing_book(&[early], ask(Venue::Bybit, me));
    assert!((b.resting - 0.3).abs() < 1e-9 && b.venue_flagged == 0.0, "{b:?}");

    let stop = ClosingRow { kind: OrderType::Stop, ..row(-1, 0.3, true, me) };
    assert_eq!(
        fold_closing_book(std::slice::from_ref(&stop), ask(Venue::Binance, me)).venue_flagged,
        0.0
    );
    assert!((fold_closing_book(&[stop], ask(Venue::Bybit, me)).venue_flagged - 0.3).abs() < 1e-9);
}

/// §2b: the operator's verb that his own share does not cover names the first live mount whose share it takes;
/// covered, or taking no mount's share, it names none.
#[test]
fn the_operator_is_told_which_mount_holds_the_share() {
    let (a, b) = (MountId::new("maker_a"), MountId::new("taker_b"));
    let shares = ClosingShares { operator: 0.0, mounts: vec![(a, 1.0), (b, -0.5)] };
    let flat = book(Venue::Binance, 0.0);
    assert_eq!(mount_holds_share(&[leg(-1, 0.5)], &shares, &flat), Some(a));
    assert_eq!(mount_holds_share(&[leg(1, 0.3)], &shares, &flat), Some(b));

    let his = book(Venue::Binance, 1.0);
    assert_eq!(mount_holds_share(&[leg(-1, 0.5)], &shares, &his), None, "his own share covers it");
    assert_eq!(mount_holds_share(&[leg(-1, 1.5)], &shares, &his), Some(a), "past his share");
    let resting = ClosingBook { resting: 0.8, ..his };
    assert_eq!(
        mount_holds_share(&[leg(-1, 0.5)], &shares, &resting),
        Some(a),
        "his closes took his room"
    );

    let longs = ClosingShares { operator: 0.0, mounts: vec![(a, 1.0), (b, 2.0)] };
    assert_eq!(mount_holds_share(&[leg(-1, 0.5)], &longs, &flat), Some(a), "mount order");
    let shorts = ClosingShares { operator: 0.0, mounts: vec![(a, -1.0)] };
    assert_eq!(
        mount_holds_share(&[leg(-1, 0.5)], &shorts, &flat),
        None,
        "it takes no mount's share"
    );

    let arm = |qty| ClosingLeg { arm: true, ..leg(-1, qty) };
    assert_eq!(mount_holds_share(&[arm(0.5)], &shares, &his), None);
    assert_eq!(mount_holds_share(&[arm(2.0)], &shares, &his), Some(a));
}

/// The control door's question: a list is a close when every leg is flagged and its position covers it.
#[test]
fn a_list_closes_only_when_every_leg_is_a_covered_reduce() {
    let order = |side, qty, reduce_only| OrderShape::Order { side, qty, reduce_only };
    assert!(!list_closes(&[]), "an empty list closes nothing");
    assert!(list_closes(&[(order(-1, 0.5, true), 1.0), (order(1, 0.2, true), -0.3)]));
    assert!(
        !list_closes(&[(order(-1, 0.5, true), 1.0), (order(-1, 0.5, false), 1.0)]),
        "one not flagged"
    );
    assert!(!list_closes(&[(order(-1, 1.5, true), 1.0)]), "past the position");
    assert!(!list_closes(&[(order(1, 0.5, true), 1.0)]), "it adds");
    assert!(!list_closes(&[(OrderShape::Modify, 1.0)]));
}
