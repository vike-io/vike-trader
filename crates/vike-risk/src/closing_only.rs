//! **The per-owner closing-only law** (door spec §1, §2 and §2b): ONE law for whether an order may leave where only a
//! close may, judged on ONE owner's book: its share and its own resting closes. Another owner's order is never counted
//! against an owner and never blocks it; the account's net and every owner's flagged closes decide only whether an
//! admitted leg may leave `reduce_only` (step 8 of [`closing_only_admits`]).
//!
//! Figures in, verdict out, like the rest of the crate: the callers build the rows from their own state (the core from
//! its live books, the preview from the published snapshot) and call [`fold_closing_book`], which is the one place a
//! counting rule lives; no caller spells one. In PR 1 nothing calls the law for a verdict yet: the core's callers (the
//! drain, the fire sites, the dispatch check) and the preview's warning come with the PRs after it.
//!
//! - [`closing_only_admits`]: a verb's legs judged together, `Admit`, `AdmitFlagged` (the law set the flag on a leg) or
//!   `Refuse`; on admission the legs' `reduce_only` are what they leave with.
//! - [`closing_only_part`]: a fire's answer, the part that may leave or "cancel your own unflagged closes first". The
//!   flag of a part is step 8's: a caller asks [`closing_only_admits`] on the sized leg.
//! - [`fold_closing_book`]: the owner's [`ClosingBook`] from every resting row on the symbol and the ask.
//! - [`mount_holds_share`]: the stop-the-strategy-first rule (§2b): the mount (live, or waiting for its slot) whose
//!   share an operator's verb would take, when the operator's own share does not cover it.
//! - [`list_closes`]: whether an order list is a close (every leg flagged and covered by the position), the control
//!   door's question.
//!
//! **clip** is `Venue::clips_reduce_only() && !cash`: the venue puts the flag on the wire and cuts it at the account's
//! NET position. On the other venues, and on a `Cash` symbol, no flag is ever set and the owner's count alone guards.
//! The tolerance is `vike_model::POSITION_TOLERANCE`, the room `vike_model::reduce_only_room`.
//!
//! In the codegen fence (`crates/vike-risk/tests/codegen_fence.rs`'s `FENCED`): every fn out of line and non-generic,
//! every row plain pub fields.

use vike_model::{MountId, OrderType, POSITION_TOLERANCE, Venue};

use crate::OrderShape;

/// One leg a verb asks to send, as the law judges it.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosingLeg {
    /// `+1` buy, `-1` sell.
    pub side: i32,
    /// The size it executes (a modify's: `crate::modify_executes`'s); a cancel-first body at its send: the size left
    /// to place.
    pub qty: f64,
    /// As sent; on admission, what the leg leaves with (the law sets or clears it, step 8).
    pub reduce_only: bool,
    pub kind: OrderType,
    /// The summed size of its OTO parent chain on its side; 0 for a single order or an OCO leg.
    pub ahead: f64,
    /// Set for a modify: the order it moves.
    pub was: Option<ClosingWas>,
    /// An emulated arm: judged by the share alone, never flagged, in no count.
    pub arm: bool,
    /// Its OCO group within the verb: on the clip branch a group counts once, at its largest leg.
    pub oco: Option<u32>,
}

/// The order a modify moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClosingWas {
    /// The order's unfilled size; for a body at its send, the size its modify admitted.
    pub left: f64,
    pub reduce_only: bool,
    pub how: ClosingModify,
}

/// How a modify reaches the venue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosingModify {
    /// Changed in place: a venue modify cannot set a flag, so the order keeps its own.
    Native,
    /// A new order placed first (its flag already set).
    NewFirst,
    /// A cancel-first body, placed after its original ended.
    Body,
}

/// Whose order a row is (§2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosingOwner {
    /// A LIVE mount minted it, or it is the restored order of a mount WAITING for its slot.
    Mount(MountId),
    /// Our own key no live or waiting mount owns: the operator's (an unmounted strategy's order too).
    Operator,
    /// A foreign key (an `EXT-` adoption): nobody's, never asked for.
    Unaccounted,
}

/// ONE owner's book on a symbol and side: what [`fold_closing_book`] answers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClosingBook {
    pub venue: Venue,
    /// The symbol's margin mode is `Cash`: no flag is ever set there.
    pub cash: bool,
    /// The judged owner's signed share.
    pub share: f64,
    /// The owner's own other resting closes on the symbol and side, flagged or not (no arm).
    pub resting: f64,
    /// Its part that states no `reduce_only`.
    pub unflagged_resting: f64,
    /// The account's position as the core accounted it: the flag's fit only.
    pub net: f64,
    /// Every flagged close the venue counts at placement on the side, any owner's: the flag's fit only.
    pub venue_flagged: f64,
}

/// What [`closing_only_admits`] answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosingVerdict {
    Admit,
    /// Admitted, and the law set `reduce_only` on a leg that did not carry it.
    AdmitFlagged,
    Refuse,
}

/// What [`closing_only_part`] answers a fire.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClosingFire {
    /// The size that may leave (0: none).
    Part(f64),
    /// The owner's own unflagged closes on the side are cancelled first (an untrusted clip).
    CancelOwnFirst,
}

/// One resting order on the symbol, the judged order left out by the caller (§2).
#[derive(Clone, Debug, PartialEq)]
pub struct ClosingRow {
    pub side: i32,
    /// Its unfilled size.
    pub qty: f64,
    /// A cancel-first modify's body while it is in flight: the row counts once, at the larger.
    pub body: Option<f64>,
    /// A working emulated parent's child's unfilled size: the parent counts at `qty - child_left`.
    pub child_left: f64,
    pub kind: OrderType,
    pub flagged: bool,
    pub owner: ClosingOwner,
    /// Its OCO group (the contingency book's).
    pub oco: Option<u32>,
    /// One of §5a's early cancels (the core's only): the venue no longer holds it when the leg leaves.
    pub early_cancel: bool,
}

/// Who asks: the judged owner and side, its share, the account's position and the venue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClosingAsk {
    pub side: i32,
    pub owner: ClosingOwner,
    pub share: f64,
    pub net: f64,
    pub venue: Venue,
    /// The symbol's margin mode is `Cash`.
    pub cash: bool,
}

/// The shares on a book: the operator's and each mount's that holds one, the LIVE mounts in mount order, then the
/// mounts WAITING for their slot (a strategy's share is its own while it waits).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ClosingShares {
    pub operator: f64,
    pub mounts: Vec<(MountId, f64)>,
}

/// Whether the flag is on the wire and cut at the net: `venue` clips and the symbol is not `Cash`.
#[inline(never)]
fn clips(venue: Venue, cash: bool) -> bool {
    venue.clips_reduce_only() && !cash
}

/// Whether `venue`'s placement rule leaves `kind` out of the flagged closes it counts (binance and aster count no
/// trigger kind, m-1).
#[inline(never)]
fn placement_skips(venue: Venue, kind: &OrderType) -> bool {
    matches!(venue, Venue::Binance | Venue::Aster) && kind.is_trigger()
}

/// The sum of `sizes`, each `(group, size)`: with `once`, a group counts once, at its largest size.
#[inline(never)]
fn group_sum(sizes: &[(Option<u32>, f64)], once: bool) -> f64 {
    let mut groups: Vec<(u32, f64)> = Vec::new();
    let mut sum = 0.0;
    for &(group, size) in sizes {
        match group {
            Some(g) if once => match groups.iter_mut().find(|(id, _)| *id == g) {
                Some((_, largest)) => *largest = largest.max(size),
                None => groups.push((g, size)),
            },
            _ => sum += size,
        }
    }
    sum + groups.iter().map(|(_, size)| size).sum::<f64>()
}

/// Step 2: an arm opposes the share and the share covers it.
#[inline(never)]
fn arm_admits(leg: &ClosingLeg, share: f64) -> bool {
    vike_model::is_reducing_direction(leg.side, share)
        && leg.qty <= share.abs() + POSITION_TOLERANCE
}

/// Step 7, the count on the owner's own book: every leg opposes the share, and what they need (their sum, an OCO
/// group once with `once`; or a leg with its OTO parents ahead) fits the room the owner's resting closes leave.
#[inline(never)]
fn count_admits(legs: &[&ClosingLeg], book: &ClosingBook, once: bool) -> bool {
    let Some(first) = legs.first() else { return true };
    if !legs.iter().all(|l| vike_model::is_reducing_direction(l.side, book.share)) {
        return false;
    }
    let sizes: Vec<(Option<u32>, f64)> = legs.iter().map(|l| (l.oco, l.qty)).collect();
    let chained = legs.iter().map(|l| l.ahead + l.qty).fold(0.0, f64::max);
    let need = group_sum(&sizes, once).max(chained);
    vike_model::reduce_only_room(first.side, book.share, book.resting)
        .is_some_and(|room| need <= room + POSITION_TOLERANCE)
}

/// Step 8, the flag's fit: the leg opposes the net and the net covers it with its parents ahead, and, for a kind the
/// venue's placement rule counts, the flagged closes the venue holds plus the verb's flagged legs so far (`flagged`,
/// this leg included) fit the net.
#[inline(never)]
fn flag_fits(leg: &ClosingLeg, book: &ClosingBook, flagged: &[(Option<u32>, f64)]) -> bool {
    let net = book.net.abs() + POSITION_TOLERANCE;
    vike_model::is_reducing_direction(leg.side, book.net)
        && leg.qty + leg.ahead <= net
        && (placement_skips(book.venue, &leg.kind)
            || book.venue_flagged + group_sum(flagged, true) <= net)
}

/// **The law** (door spec §1): `legs` (one verb) judged on `book` (the owner's), each step as the spec numbers it:
/// 1. an empty verb is `Admit`;
/// 2. an arm is `Admit` when it opposes the share and the share covers it, never flagged, in no count;
/// 3. clip = the venue clips the flag at the net and the symbol is not `Cash`;
/// 4. a modify that does not grow (`qty <= was.left + tol`): on clip `Admit` (a `Native` keeps the order's flag, a
///    `NewFirst` stays as sent, a `Body` is flagged when the flag fits, else as its original was); off clip a `Native`
///    or `NewFirst` is `Admit` and a `Body` is counted (step 7). A modify that grows is a new leg; on clip a growing
///    `Native` of an unflagged order is `Refuse`;
/// 5. the clip is trusted while the owner's own `unflagged_resting` is within the tolerance;
/// 6. on an untrusted clip every leg that is neither step 4's nor an arm is `Refuse`;
/// 7. every other leg is counted on the owner's book: each opposes the share and their need fits the room
///    (`vike_model::reduce_only_room` of the share past the owner's resting closes), an OCO group once on clip, summed
///    off clip;
/// 8. on clip a counted leg leaves flagged exactly when its kind is flaggable
///    (`vike_venues::capabilities_for(venue).reduce_only_kinds`) and the flag fits ([`flag_fits`]); else plain;
/// 9. off clip no flag is set or cleared.
///
/// On `Refuse` the legs are left as they came. `AdmitFlagged` when some leg leaves flagged that was not (a modify's
/// "was" is its order's flag).
#[inline(never)]
pub fn closing_only_admits(legs: &mut [ClosingLeg], book: &ClosingBook) -> ClosingVerdict {
    let tol = POSITION_TOLERANCE;
    if legs.is_empty() {
        return ClosingVerdict::Admit;
    }
    let clip = clips(book.venue, book.cash);
    let trusted = book.unflagged_resting <= tol;
    let flaggable = vike_venues::capabilities_for(book.venue).reduce_only_kinds;
    // what each leg leaves with, written back only on admission
    let mut leaves: Vec<bool> = legs.iter().map(|l| l.reduce_only).collect();
    let mut counted: Vec<&ClosingLeg> = Vec::new();
    // the legs step 8 flags, in order: step 4's bodies on clip and step 7's counted legs on clip
    let mut flag_asked: Vec<usize> = Vec::new();
    for (at, leg) in legs.iter().enumerate() {
        if leg.arm {
            if !arm_admits(leg, book.share) {
                return ClosingVerdict::Refuse;
            }
            continue;
        }
        let keeps = leg.was.filter(|was| leg.qty <= was.left + tol);
        match (keeps, clip) {
            (Some(was), true) => match was.how {
                ClosingModify::Native => leaves[at] = was.reduce_only,
                ClosingModify::NewFirst => {}
                ClosingModify::Body => flag_asked.push(at),
            },
            (Some(was), false) if was.how != ClosingModify::Body => {}
            _ => {
                let grows_unflagged_native =
                    leg.was.is_some_and(|was| was.how == ClosingModify::Native && !was.reduce_only);
                if clip && (!trusted || grows_unflagged_native) {
                    return ClosingVerdict::Refuse;
                }
                counted.push(leg);
                if clip {
                    flag_asked.push(at);
                }
            }
        }
    }
    if !count_admits(&counted, book, clip) {
        return ClosingVerdict::Refuse;
    }
    let mut flagged: Vec<(Option<u32>, f64)> = Vec::new();
    for at in flag_asked {
        let leg = &legs[at];
        let body_original =
            leg.was.filter(|was| was.how == ClosingModify::Body && leg.qty <= was.left + tol);
        flagged.push((leg.oco, leg.qty));
        let fits = flaggable.contains(&leg.kind) && flag_fits(leg, book, &flagged);
        if !fits {
            flagged.pop();
        }
        leaves[at] = match body_original {
            // a body that does not fit leaves as its original was
            Some(was) if !fits => was.reduce_only,
            _ => fits,
        };
    }
    let mut verdict = ClosingVerdict::Admit;
    for (leg, leaves) in legs.iter_mut().zip(leaves) {
        let before = leg.was.map_or(leg.reduce_only, |was| was.reduce_only);
        if leaves && !before {
            verdict = ClosingVerdict::AdmitFlagged;
        }
        leg.reduce_only = leaves;
    }
    verdict
}

/// **A fire's answer** (door spec §1, m-2): on an untrusted clip `CancelOwnFirst`; else, for a leg that opposes the
/// share, `Part` of its size the room left by the owner's resting closes allows (0 with none); for an opening,
/// `Part(0)`. The part's flag is step 8's: the caller asks [`closing_only_admits`] on the sized leg.
#[inline(never)]
pub fn closing_only_part(leg: &ClosingLeg, book: &ClosingBook) -> ClosingFire {
    if clips(book.venue, book.cash) && book.unflagged_resting > POSITION_TOLERANCE {
        return ClosingFire::CancelOwnFirst;
    }
    if leg.qty > 0.0 && vike_model::is_reducing_direction(leg.side, book.share) {
        let room = vike_model::reduce_only_room(leg.side, book.share, book.resting).unwrap_or(0.0);
        return ClosingFire::Part(leg.qty.min(room));
    }
    ClosingFire::Part(0.0)
}

/// The size a row counts at: once at the larger of its size and its body's, less a working parent's child.
#[inline(never)]
fn row_size(row: &ClosingRow) -> f64 {
    (row.body.map_or(row.qty, |body| row.qty.max(body)) - row.child_left).max(0.0)
}

/// **What the law counts, the ONE fold** (door spec §2): the asking owner's book from every resting row on the
/// symbol (the judged order left out by the caller).
/// - `resting` and `unflagged_resting` count only the asking owner's rows on its side; another owner's and an
///   `Unaccounted` row never count;
/// - a row counts at [`row_size`]; on the clip branch an OCO group counts once, at its largest row, off it each row;
/// - `venue_flagged` sums the flagged rows of every owner on the side the venue still holds when the leg leaves:
///   an early cancel out, and on binance and aster every trigger kind out; an OCO group once on clip.
///
/// An early cancel leaves only `venue_flagged`: it still counts in its owner's `resting` until it ended.
#[inline(never)]
pub fn fold_closing_book(rows: &[ClosingRow], ask: ClosingAsk) -> ClosingBook {
    let clip = clips(ask.venue, ask.cash);
    let (mut own, mut own_unflagged, mut venue_held) = (Vec::new(), Vec::new(), Vec::new());
    for row in rows.iter().filter(|r| r.side == ask.side) {
        let sized = (row.oco, row_size(row));
        if row.owner == ask.owner {
            own.push(sized);
            if !row.flagged {
                own_unflagged.push(sized);
            }
        }
        if row.flagged && !row.early_cancel && !placement_skips(ask.venue, &row.kind) {
            venue_held.push(sized);
        }
    }
    let resting = group_sum(&own, clip);
    let unflagged_resting = group_sum(&own_unflagged, clip);
    let venue_flagged = group_sum(&venue_held, clip);
    ClosingBook {
        venue: ask.venue,
        cash: ask.cash,
        share: ask.share,
        resting,
        unflagged_resting,
        net: ask.net,
        venue_flagged,
    }
}

/// **The stop-the-strategy-first rule** (door spec §2b, the owner's of 2026-12-22): the mount whose share an
/// operator's verb `legs` would take, `None` when it takes none. The operator's own share covers the verb when his
/// count admits it on `operator_book` (his share and his own resting closes): an arm by the share alone (step 2),
/// every other leg by step 7, a modify as one leg at its executed size. Covered, the verb is his own (`None`).
/// Otherwise the first mount of `shares.mounts` (its order: the live mounts, then the waiting ones) whose share some
/// leg opposes is named; a verb that opposes no mount's share is not this rule's (`None`). A cancel is never asked.
#[inline(never)]
pub fn mount_holds_share(
    legs: &[ClosingLeg],
    shares: &ClosingShares,
    operator_book: &ClosingBook,
) -> Option<MountId> {
    let clip = clips(operator_book.venue, operator_book.cash);
    let counted: Vec<&ClosingLeg> = legs.iter().filter(|l| !l.arm).collect();
    let covered = legs.iter().filter(|l| l.arm).all(|l| arm_admits(l, operator_book.share))
        && count_admits(&counted, operator_book, clip);
    if covered {
        return None;
    }
    shares
        .mounts
        .iter()
        .find(|(_, share)| legs.iter().any(|l| vike_model::is_reducing_direction(l.side, *share)))
        .map(|(mount, _)| *mount)
}

/// **Whether an order list is a CLOSE** (D4 of 2026-11-24): not empty, and every leg, `(shape, the position it
/// trades)`, an order that asserts `reduce_only` and that position covers (`vike_model::is_covered_reduce`). Such a
/// list is never sized, so no ceiling blocks the exit; a leg past the position or one not reduce-only makes it an open.
/// The control door's `order_list_closes` gathers the legs and asks it.
#[inline(never)]
pub fn list_closes(legs: &[(OrderShape, f64)]) -> bool {
    !legs.is_empty()
        && legs.iter().all(|&(shape, position)| match shape {
            OrderShape::Order { side, qty, reduce_only } => {
                reduce_only && vike_model::is_covered_reduce(side, position, qty)
            }
            OrderShape::Modify | OrderShape::Combo | OrderShape::Cancel => false,
        })
}
