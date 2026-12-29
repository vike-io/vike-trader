//! **Every risk note renders back to the words its line said** (`notes/risk_notes.rs`'s `NoteCoreRisk`): each
//! variant, built at the edge values its holes take, gives `checked_error() == Some(error_code())`, and its words, its
//! `Display` and the generated table's for its code (`vike_execution::testing::said`, what a screen runs), equal the
//! `format!` body `watchdog/risk.rs` wrote before, kept here as the reference. The core builds a note's code through
//! `error_code()` and renders no words (the Q2 precedent, `vike_risk::RefusalExecutionRisk::code`), so THIS
//! suite is the proof that a screen says the old line.
//!
//! The two reasons the skip lines carried were `vike_risk::basis::PriceOnlySkip`'s `Display`, deleted with this
//! catalog: they are pinned here, word for word (`NETWORK`, `STALE`).

use std::collections::BTreeSet;

use super::test_support::{FIGURES, figure};
use super::{NoteCoreRisk, NoteCoreRiskId, RefusalCoreUnlatch, RefusalCoreUnlatchId};
use vike_errors::List;
use vike_execution::testing::said;
use vike_marketdata::Symbol;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountRef;

/// `PriceOnlySkip::Network`'s old `Display`, the network skip's reason.
const NETWORK: &str = "its price feed dials another network than the account trades on";

/// `PriceOnlySkip::Stale`'s old `Display`, the stale skip's reason.
const STALE: &str = "a marked position's price is older than the price-only bound (a dead pump?)";

/// The counts a `usize` hole is rendered at.
const COUNTS: [usize; 3] = [0, 1, usize::MAX];

/// The seconds an `i64` hole is rendered at.
const SECONDS: [i64; 4] = [i64::MIN, 0, 600, i64::MAX];

/// The symbols (and group labels) a line names: empty, plain, non-ASCII.
fn symbols() -> [Symbol; 3] {
    [Symbol::EMPTY, Symbol::new("ETHUSDT"), Symbol::new("ЖЁЛТЫЙ-PERP")]
}

/// The route keys a line names: a default account and a labelled one.
fn routes() -> [AccountRef; 2] {
    [AccountRef::sole_account_of(Venue::Okx), AccountRef::from_word("bybit#ALT").expect("a key")]
}

/// `note` renders back: its checked code is its code, and its words, `Display` and the screen's alike, are `old`.
fn renders(note: &NoteCoreRisk, old: &str, built: &mut BTreeSet<&'static str>) {
    assert_eq!(
        note.checked_error(),
        Some(note.error_code()),
        "{note:?} does not render back to {old:?}"
    );
    assert_eq!(note.to_string(), old, "{note:?}: its words are the old line's");
    let screen = said(Some(&note.error_code()), "<not in the table>");
    assert_eq!(screen, old, "{note:?}: a screen's words");
    built.insert(note.id().word());
}

/// Every `NoteCoreRisk` variant, at every edge value of §7 (floats 0, −0, 0.125, 1e300, NaN, ±inf; `usize::MAX`;
/// `i64::MIN`/`MAX`; an empty and a non-ASCII symbol; a labelled route `bybit#ALT`), renders back to its words, which
/// are the old `format!`'s, and every id is built.
#[test]
fn every_risk_note_renders_back_to_its_words() {
    let mut built = BTreeSet::new();
    for route in routes() {
        let venue = route.venue;
        // `price_only_basis`: the network skip, then the stale skip's four shapes (who, what, closed, latch).
        let note = NoteCoreRisk::SkipNetwork { venue, route };
        let reason = NETWORK;
        let old = format!(
            "price-only risk sweeps SKIP the {venue} engine {route}: {reason}; the margin \
             call and the drawdown latch do not act on it until that clears"
        );
        renders(&note, &old, &mut built);
        for symbol in symbols() {
            for age_s in SECONDS {
                let shapes = [(true, false), (true, true), (false, false), (false, true)];
                for (price_only, latch_on) in shapes {
                    let note = match (price_only, latch_on) {
                        (true, false) => NoteCoreRisk::SkipStale { venue, route, symbol, age_s },
                        (true, true) => {
                            NoteCoreRisk::SkipStaleLatch { venue, route, symbol, age_s }
                        }
                        (false, false) => {
                            NoteCoreRisk::SkipStaleMounted { venue, route, symbol, age_s }
                        }
                        (false, true) => {
                            NoteCoreRisk::SkipStaleMountedLatch { venue, route, symbol, age_s }
                        }
                    };
                    let reason = STALE;
                    let (who, what, closed) = if price_only {
                        ("price-only risk sweeps", "the margin call does not act on it", "")
                    } else {
                        (
                            "mounted-engine clock sweeps",
                            "the clock's margin call and mount budget do not act on it",
                            " (its closed bars still judge it)",
                        )
                    };
                    let latch = if latch_on {
                        ", and the drawdown latch values it at its last known price"
                    } else {
                        ""
                    };
                    let old = format!(
                        "{who} SKIP the {venue} engine {route}: {reason}; {what} until that \
                         clears{latch} ({symbol} is {age_s} s old){closed}"
                    );
                    renders(&note, &old, &mut built);
                }
            }
            // `apply_latch_events`' wallet lines, `symbol` as the group's label.
            let label = symbol;
            let who = route;
            for secs in SECONDS {
                for k in 0..FIGURES.len() {
                    let seed = figure(k, 0);
                    let over = NoteCoreRisk::LatchWalletWaitOver {
                        group: label,
                        account: who,
                        secs,
                        seed,
                    };
                    let old = format!(
                        "LATCH WAIT OVER ({label} group): {who} reported no wallet in {secs} s, so the group is \
                         judged on its configured seed {seed:.2}, as before; a wallet that arrives later is still \
                         adopted"
                    );
                    renders(&over, &old, &mut built);
                    let waits =
                        NoteCoreRisk::LatchWalletWaits { group: label, account: who, seed, secs };
                    let old = format!(
                        "LATCH WAITS ({label} group): {who} has not reported its wallet yet, so the group's base \
                         is still the configured seed {seed:.2} and the group is not judged until the wallet is \
                         adopted, for at most {secs} s"
                    );
                    renders(&waits, &old, &mut built);
                }
            }
            // `reoffer_row` and `latch_mount`, the mount at its slot.
            for i in COUNTS {
                for k in 0..FIGURES.len() {
                    let (size, qty) = (figure(k, 0), figure(k, 1));
                    let note = NoteCoreRisk::MountFlattenOfferedAgain {
                        mount: i,
                        venue,
                        symbol,
                        size,
                        qty,
                    };
                    let old = format!(
                        "MOUNT BUDGET LATCH: mount {i} ({venue}/{symbol}) still holds {size:.8} with no close in \
                         flight: its flatten is offered again ({qty:.8}), and again at every sweep until it is flat"
                    );
                    renders(&note, &old, &mut built);
                    let (loss, notional) = (size, qty);
                    let note = NoteCoreRisk::MountBudgetLatched {
                        mount: i,
                        venue,
                        symbol,
                        loss,
                        notional,
                    };
                    let old = format!(
                        "MOUNT BUDGET LATCH: mount {i} ({venue}/{symbol}) liquidate-only \
                         (loss={loss:.2} notional={notional:.2})"
                    );
                    renders(&note, &old, &mut built);
                    let (want, qty) = (size, qty);
                    for what in ["clamped", "skipped"] {
                        let note = if what == "clamped" {
                            NoteCoreRisk::MountFlattenClamped { mount: i, venue, symbol, want, qty }
                        } else {
                            NoteCoreRisk::MountFlattenSkipped { mount: i, venue, symbol, want, qty }
                        };
                        let old = format!(
                            "MOUNT BUDGET LATCH: mount {i} ({venue}/{symbol}) flatten {what}: it wanted {want:.8}, \
                             the book can still take {qty:.8} beside the closes already in flight"
                        );
                        renders(&note, &old, &mut built);
                    }
                }
            }
        }
    }
    // `sweep_margin_call_engine`'s three lines.
    for k in 0..FIGURES.len() {
        let (margin_used, margin_remaining) = (figure(k, 0), figure(k, 1));
        let note =
            NoteCoreRisk::MarginCallWarning { used: margin_used, remaining: margin_remaining };
        let old =
            format!("margin-call WARNING: used={margin_used:.2} remaining={margin_remaining:.2}");
        renders(&note, &old, &mut built);
    }
    for asked in COUNTS {
        let note = NoteCoreRisk::MarginCallCovered { in_flight: asked };
        let old =
            format!("margin-call breach COVERED: {asked} close(s) already in flight, none added");
        renders(&note, &old, &mut built);
        let note = NoteCoreRisk::MarginCallLiquidating { positions: asked };
        let old = format!("MARGIN CALL: liquidating {asked} position(s)");
        renders(&note, &old, &mut built);
    }
    // `apply_latch_events`' disarm and trip, with and without the group (` (EUR group)` on a node of several).
    for label in [None].into_iter().chain(symbols().map(Some)) {
        let group = label.map_or_else(String::new, |c| format!(" ({c} group)"));
        for k in 0..FIGURES.len() {
            let (base, threshold) = (figure(k, 0), figure(k, 1));
            let note = match label {
                None => NoteCoreRisk::LatchDisarmed { base, threshold },
                Some(group) => NoteCoreRisk::LatchDisarmedGroup { group, base, threshold },
            };
            let old = format!(
                "DRAWDOWN LATCH DISARMED{group}: capital base {base:.2} is not positive, so a \
                 {threshold:.4} drawdown fraction cannot be measured — set a positive \
                 `seed_cash` on the mount"
            );
            renders(&note, &old, &mut built);
            let (peak, curve, pnl) = (figure(k, 2), figure(k, 3), figure(k, 4));
            let drawdown_percent = figure(k, 5);
            let note = match label {
                None => NoteCoreRisk::LatchTripped { peak, curve, base, pnl, drawdown_percent },
                Some(group) => NoteCoreRisk::LatchTrippedGroup {
                    group,
                    peak,
                    curve,
                    base,
                    pnl,
                    drawdown_percent,
                },
            };
            let old = format!(
                "DRAWDOWN LATCH{group}: liquidate-only (peak={peak:.2} curve={curve:.2} \
                 capital_base={base:.2} own_pnl={pnl:.2} drawdown={drawdown_percent:.2}%)"
            );
            renders(&note, &old, &mut built);
        }
    }
    // `unlatch_mount`'s accepted line, each arm present or not, and its refusal (proved word for word below).
    for want in ["", "maker_a", "ЖЁЛТЫЙ_mount"] {
        for venue in [Venue::Okx, Venue::Bybit] {
            for symbol in symbols() {
                for k in 0..FIGURES.len() {
                    let (base, was_loss) = (figure(k, 0), figure(k, 1));
                    for (ml, mn) in
                        [(Some(figure(k, 2)), Some(figure(k, 3))), (Some(figure(k, 4)), None)]
                            .into_iter()
                            .chain([(None, Some(figure(k, 5))), (None, None)])
                    {
                        let mount_id = vike_model::MountId::new(want);
                        let note = match (ml, mn) {
                            (Some(max_loss), Some(max_notional)) => NoteCoreRisk::MountUnlatched {
                                mount_id,
                                venue,
                                symbol,
                                base,
                                was_loss,
                                max_loss,
                                max_notional,
                            },
                            (Some(max_loss), None) => NoteCoreRisk::MountUnlatchedNoNotional {
                                mount_id,
                                venue,
                                symbol,
                                base,
                                was_loss,
                                max_loss,
                            },
                            (None, Some(max_notional)) => NoteCoreRisk::MountUnlatchedNoLossArm {
                                mount_id,
                                venue,
                                symbol,
                                base,
                                max_notional,
                            },
                            (None, None) => {
                                NoteCoreRisk::MountUnlatchedNoArms { mount_id, venue, symbol, base }
                            }
                        };
                        let loss_arm = match ml {
                            Some(ml) => format!(
                                "it counted a loss of {was_loss:.2} when it latched and latches again after a further loss of \
                                 {ml:.2}"
                            ),
                            None => "this budget has no loss arm".to_string(),
                        };
                        let notional_arm = match mn {
                            Some(mn) => format!(
                                "; its notional cap {mn:.2} is unchanged (it judges the open exposure, not history)"
                            ),
                            None => String::new(),
                        };
                        let old = format!(
                            "MOUNT BUDGET UNLATCHED by the operator: mount `{want}` ({venue}/{symbol}) trades again. Its loss \
                             budget is re-armed from its CURRENT net realized PnL of {base:.2}, the new base: {loss_arm}{notional_arm}"
                        );
                        renders(&note, &old, &mut built);
                    }
                }
            }
        }
    }
    for (why, words) in unlatch_refusals() {
        renders(
            &NoteCoreRisk::MountUnlatchRefused { why },
            &format!("MOUNT UNLATCH REFUSED: {words}"),
            &mut built,
        );
    }
    let every: BTreeSet<&'static str> = NoteCoreRiskId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
    assert_eq!(every.len(), 23, "the risk family's 23 ids");
}

/// The un-latch's tails (`Reoffer`'s four, and a cancel-only budget's), each with the words `unlatch_mount` wrote.
fn unlatch_tails() -> Vec<(RefusalCoreUnlatch, String)> {
    let mut tails: Vec<(RefusalCoreUnlatch, String)> = FIGURES
        .iter()
        .map(|&q| {
            (
                RefusalCoreUnlatch::FlattenSent { qty: q },
                format!(
                    "its flatten was offered again just now ({q:.8}) and is offered again at every sweep \
                     until it is flat"
                ),
            )
        })
        .collect();
    tails.push((
        RefusalCoreUnlatch::FlattenInFlight,
        "a reduce-only close is already out for it (the latch's own flatten, \
         the margin call's or an operator's) and none was stacked on it"
            .to_string(),
    ));
    tails.push((
        RefusalCoreUnlatch::FlattenWaits,
        "its flatten waits: the mount's engine is halted or its trade link is \
         down, and it is offered again at a sweep once that is over"
            .to_string(),
    ));
    tails.push((
        RefusalCoreUnlatch::ReadsFlat,
        "it reads flat now: send the command again".to_string(),
    ));
    tails.push((
        RefusalCoreUnlatch::CancelOnly,
        "this budget is cancel-only (`policy.mount_loss_action` is `cancel_only`), so nothing closes the position: \
         close it by hand (`vike-trader trade position flatten`)"
            .to_string(),
    ));
    tails.push((
        RefusalCoreUnlatch::UnmountClosing,
        "the operator's stop-and-close is closing it (`trade strategy unmount --close`): the core offers its close \
         again at every sweep and unmounts the mount once it is flat, its latch with it"
            .to_string(),
    ));
    tails
}

/// Every `RefusalCoreUnlatch` the un-latch refuses with, at the edge values, each with the words `unlatch_mount`
/// wrote (`watchdog/mount_unlatch.rs`, before its refusal was typed).
fn unlatch_refusals() -> Vec<(RefusalCoreUnlatch, String)> {
    let mut out =
        vec![(RefusalCoreUnlatch::EmptyId, "an empty mount id names no mount".to_string())];
    for want in ["", "maker_a", "ЖЁЛТЫЙ_mount"] {
        let mount_id = || want.to_string();
        out.push((
            RefusalCoreUnlatch::NoMountNone { mount_id: mount_id() },
            format!("no live strategy mount with id `{want}` ({})", "it runs none"),
        ));
        for live in [vec!["a"], vec!["maker_a", "ЖЁЛТЫЙ", "bybit#ALT"]] {
            let ids = live.join(", ");
            out.push((
                RefusalCoreUnlatch::NoMount { mount_id: mount_id(), live: List::texts(&live) },
                format!("no live strategy mount with id `{want}` ({ids})"),
            ));
        }
        for venue in [Venue::Okx, Venue::Bybit] {
            for symbol in symbols() {
                let mount_id = || vike_model::MountId::new(want);
                out.push((
                    RefusalCoreUnlatch::NotLatched { mount_id: mount_id(), venue, symbol },
                    format!("mount `{want}` ({venue}/{symbol}) is not latched: there is nothing to clear"),
                ));
                out.push((
                    RefusalCoreUnlatch::AccountStopped { mount_id: mount_id(), venue, symbol },
                    format!(
                        "mount `{want}` ({venue}/{symbol}) trades an account that is stopped: nothing runs it, and its \
                         flatten could not be sent; unlatch it once the account runs again"
                    ),
                ));
                for (tail, tail_words) in unlatch_tails() {
                    let rows = [
                        format!("{:.8}", 0.5),
                        format!("{:.8} of {}/{} {}", -0.0, venue, "okx", symbol),
                    ];
                    let held = rows.join(", ");
                    out.push((
                        RefusalCoreUnlatch::HoldsPosition {
                            mount_id: mount_id(),
                            venue,
                            symbol,
                            held: List::texts(&rows),
                            tail: Box::new(tail),
                        },
                        format!(
                            "mount `{want}` ({venue}/{symbol}) still holds {held}: unlatch it once it is flat; {tail_words}"
                        ),
                    ));
                }
                for (live, arms) in COUNTS.into_iter().zip([usize::MAX, 0, 1]) {
                    for first in [None, Some("vk-1"), Some("ЖЁЛТЫЙ-7")] {
                        let named = first.map(|c| format!(" (for one: `{c}`)")).unwrap_or_default();
                        let why = match first {
                            Some(first) => RefusalCoreUnlatch::LiveOrdersNamed {
                                mount_id: mount_id(),
                                venue,
                                symbol,
                                live,
                                first: vike_model::OrderClientId::new(first),
                                arms,
                            },
                            None => RefusalCoreUnlatch::LiveOrders {
                                mount_id: mount_id(),
                                venue,
                                symbol,
                                live,
                                arms,
                            },
                        };
                        out.push((
                            why,
                            format!(
                                "mount `{want}` ({venue}/{symbol}) still has {live} live order(s){named} and {arms} armed \
                                 conditional(s): the latch cancels the mount's resting orders once, and a cancel the venue held \
                                 back is not offered again; cancel them (`vike-trader trade order cancel`, or `mass-cancel`) and \
                                 unlatch once the published account shows none"
                            ),
                        ));
                    }
                }
            }
        }
    }
    out
}

/// Every `RefusalCoreUnlatch` variant renders back to the words `unlatch_mount` wrote, and every id is built.
#[test]
fn every_unlatch_refusal_renders_back_to_its_words() {
    let mut built = BTreeSet::new();
    for (why, old) in unlatch_refusals() {
        assert_eq!(
            why.checked_error(),
            Some(why.error_code()),
            "{why:?} does not render back to {old:?}"
        );
        assert_eq!(why.to_string(), old, "{why:?}: its words are the old refusal's");
        assert_eq!(
            said(Some(&why.error_code()), "<not in the table>"),
            old,
            "{why:?}: a screen's words"
        );
        built.insert(why.id().word());
    }
    for (tail, old) in unlatch_tails() {
        assert_eq!(tail.to_string(), old);
        built.insert(tail.id().word());
    }
    let every: BTreeSet<&'static str> =
        RefusalCoreUnlatchId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
    assert_eq!(every.len(), 14, "the un-latch refusal's 14 ids");
}
