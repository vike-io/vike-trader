//! **Every reconcile and held runtime note renders back to the sentence its line carried before**
//! (`crates/vike-core/src/runtime/notes/reconcile_notes.rs`, `crates/vike-core/src/runtime/notes/held_notes.rs`): each variant, at
//! edge values (zero, signed zero, NaN, the infinities, 1e300, `usize::MAX`, an empty and a non-ASCII symbol), passes
//! the catalog's gate (`checked_error` is its own `error_code`) and its words equal the old `format!`, kept here as the
//! reference.

use vike_errors::{List, TrimmedFloat};
use vike_execution::FillDrop;
use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::PositionSide;
use vike_model::{Asset, OrderClientId, OrderReleasePriceSide, ReconcileDivergenceKind, Venue};

use super::refusals::RefusalCoreOrphanDrop;
use super::*;

/// `note` passes the gate and reads `old`, the line's words before.
macro_rules! back {
    ($note:expr, $old:expr) => {{
        let note = $note;
        let old: String = $old;
        assert_eq!(note.checked_error(), Some(note.error_code()), "the gate refuses {note:?}");
        assert_eq!(note.to_string(), old, "{:?}", note.id());
    }};
}

const FLOATS: [f64; 8] =
    [0.0, -0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, 0.30000000000000004, -2.5];
const COUNTS: [usize; 4] = [0, 1, 3, usize::MAX];
const KINDS: [ReconcileDivergenceKind; 3] = [
    ReconcileDivergenceKind::MissingFill,
    ReconcileDivergenceKind::PositionDrift,
    ReconcileDivergenceKind::OrderTermsDrift,
];

fn symbols() -> [Symbol; 3] {
    [Symbol::new("BTCUSDT"), Symbol::new(""), Symbol::new("ÄÖ€-ПЕРП")]
}

fn accounts() -> [AccountRef; 2] {
    [AccountRef::sole_account_of(Venue::Bybit), AccountRef::from_word("bybit#ALT").expect("a key")]
}

fn ids() -> [OrderClientId; 3] {
    [OrderClientId::from("c1"), OrderClientId::from(""), OrderClientId::from("ордер-1")]
}

/// `reconcile_stops.rs`'s old `qty`: a size as a person writes it.
fn qty(x: f64) -> String {
    let s = format!("{x:.10}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The fill-drop reasons in the words `FillDrop::words` wrote.
fn fill_drops() -> Vec<(FillDrop, &'static str)> {
    vec![
        (
            FillDrop::UntradedSymbol,
            "it is not a symbol this account's engine trades (neither its mounted symbol nor an admitted one)",
        ),
        (
            FillDrop::HandTrade,
            "it names no order of ours on a spot pair: a trade placed by hand in the venue's app is the user's, not the \
             strategy's",
        ),
        (
            FillDrop::UnknownContractKind,
            "this inverse engine does not know the symbol's contract kind, and folding it as linear would book its PnL \
             wrong by the price",
        ),
        (
            FillDrop::UnknownQuoteCurrency,
            "this engine holds symbols quoted in another currency and does not know this symbol's, so folding it at par \
             would be wrong by the whole rate",
        ),
        (
            FillDrop::UnratedQuote,
            "the symbol is declared quoted in another currency and the engine holds no conversion rate for it yet",
        ),
        (FillDrop::NonFinite, "a number of the fill is not finite"),
        (FillDrop::ForeignVenue, "the fill names another venue than this account's"),
        (
            FillDrop::AlreadyFolded,
            "its trade id is already folded into this account (booked once already, or reused by another fill)",
        ),
        (
            FillDrop::BeforeDedupWindow,
            "it carries no timestamp, or one before the days of fills this account's ledger remembers, so it cannot be \
             told from a fill booked before them",
        ),
    ]
}

#[test]
fn the_pass_balance_and_alert_notes_render_back() {
    let venue = Venue::Bybit;
    let usdt = Asset::from_word("USDT").expect("an asset");
    for account in accounts() {
        for n in COUNTS {
            back!(
                NoteCoreRecon::PassRefusedNoAccount { venue, accounts: n },
                format!(
                    "RECON refused: pass for venue {venue} names no account, and this process runs {n} accounts of it \
                     (nothing folded)"
                )
            );
        }
        back!(
            NoteCoreRecon::PassSkippedNoEngine { venue, account },
            format!("RECON skipped: no engine for venue {venue} (account {account})")
        );
        for x in FLOATS {
            back!(
                NoteCoreRecon::BalanceAdopted { venue, balance: x, account },
                format!("RECON balance {venue}: adopted authoritative {x} [account {account}]")
            );
            back!(
                NoteCoreRecon::BalanceSeeded { venue, balance: x, account },
                format!("RECON balance {venue}: seeded authoritative {x} [account {account}]")
            );
            let (venue_balance, expected) = (x, -x);
            let old = |note: &str| {
                format!(
                    "RECON balance {venue} {usdt}: absorbed {x:+} unexplained (venue {venue_balance} vs expected \
                     {expected}){note} [account {account}]"
                )
            };
            let (asset, unexplained) = (usdt, x);
            back!(
                NoteCoreRecon::BalanceAbsorbed {
                    venue,
                    asset,
                    unexplained,
                    venue_balance,
                    expected,
                    account
                },
                old("")
            );
            back!(
                NoteCoreRecon::BalanceAbsorbedDeposit {
                    venue,
                    asset,
                    unexplained,
                    venue_balance,
                    expected,
                    account
                },
                old(
                    " — adopted as a deposit: same figure on two passes, flat book, nothing else held for this account"
                )
            );
            back!(
                NoteCoreRecon::BalanceAbsorbedLeftOut {
                    venue,
                    asset,
                    unexplained,
                    venue_balance,
                    expected,
                    account
                },
                old(
                    " — taken: holds a fill or a liquidation this book did not fold, nothing else held for this account"
                )
            );
        }
        for kind in KINDS {
            for id in [0, u64::MAX] {
                for detail in ["", "venue 2 vs local 1.5 (ÄÖ)"] {
                    let d = detail.to_string();
                    back!(
                        NoteCoreRecon::AlertHeld { id, kind, detail: d.clone(), account },
                        format!(
                            "RECON alert #{id} {kind:?}: {detail} (awaiting confirm) [account {account}]"
                        )
                    );
                    back!(
                        NoteCoreRecon::ConfirmRefusedUnpriced {
                            id,
                            kind,
                            detail: d.clone(),
                            account
                        },
                        format!(
                            "RECON confirm #{id} {kind:?} REFUSED, nothing booked (the detail says what to fix at \
                             the venue): {detail} [account {account}]"
                        )
                    );
                    back!(
                        NoteCoreRecon::ConfirmApplied { id, kind, detail: d.clone(), account },
                        format!("RECON confirmed #{id} {kind:?}: {detail} [account {account}]")
                    );
                    for reregistered in COUNTS {
                        back!(
                            NoteCoreRecon::ConfirmAppliedReregistered {
                                id,
                                kind,
                                detail: d.clone(),
                                reregistered,
                                account
                            },
                            format!(
                                "RECON confirmed #{id} {kind:?}: {detail} (re-registered {reregistered} lost \
                                 order(s)) [account {account}]"
                            )
                        );
                    }
                }
                back!(
                    NoteCoreRecon::AlertRefreshed { id, kind, account },
                    format!(
                        "RECON alert #{id} {kind:?} refreshed (awaiting confirm) [account {account}]"
                    )
                );
                back!(
                    NoteCoreRecon::ClearedNotRaised { id, kind, account },
                    format!(
                        "RECON cleared #{id} {kind:?}: the latest pass no longer raises it [account {account}]"
                    )
                );
                back!(
                    NoteCoreRecon::ConfirmRefusedStale { id, kind, account },
                    format!(
                        "RECON confirm #{id}: REFUSED, the latest pass no longer raises {kind:?} (nothing folded) \
                         [account {account}]"
                    )
                );
            }
        }
        for id in [0, u64::MAX] {
            back!(
                NoteCoreRecon::ClearedFillFolded { id, account },
                format!(
                    "RECON cleared #{id} MissingFill: the book has folded this very fill (same venue, symbol, order \
                     and trade) [account {account}]"
                )
            );
            back!(
                NoteCoreRecon::ConfirmUnknownId { id },
                format!("RECON confirm: unknown alert id {id}")
            );
            back!(
                NoteCoreRecon::ConfirmNoEngine { id, venue, account },
                format!(
                    "RECON confirm #{id}: no engine for venue {venue} (account {account}) (approved events dropped)"
                )
            );
        }
        for symbol in symbols() {
            for order in ids() {
                back!(
                    NoteCoreRecon::NothingToReduce { venue, symbol, order: order.clone(), account },
                    format!(
                        "RECON nothing-to-reduce on {venue} {symbol} (order client id {order}): the book holds no \
                         position that close could reduce, so nothing is held [account {account}]"
                    )
                );
            }
        }
    }
}

#[test]
fn the_booked_own_fills_note_renders_back_with_its_sample() {
    let account = accounts()[1];
    let eight: Vec<String> = (0..8).map(|i| format!("ö{i}")).collect();
    let twelve = vec!["x"; 12];
    for names in [vec![], vec!["o1"], eight.iter().map(String::as_str).collect(), twelve] {
        let count = names.len();
        let (while_up, seam) = (usize::from(count > 1), usize::from(count > 2));
        let while_down = count - while_up - seam;
        let shown = names
            .iter()
            .take(super::cold::boot_restore::NOTE_SAMPLE)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        let more = count.saturating_sub(super::cold::boot_restore::NOTE_SAMPLE);
        let sample = if more > 0 { format!("{shown} ({more} more)") } else { shown };
        let old = format!(
            "RECON booked {count} fill(s) of our own order(s): {while_down} filled while the node was down, stamped \
             between the restored journal's last record and the start of the account's venue link (else the boot), \
             {while_up} missed while it was up and {seam} of an order the restored state held resting whose trade id \
             its ledger lacked (the shutdown seam, any stamp), these two kinds seen on two passes in a row [account \
             {account}]: {sample}"
        );
        let orders = List::texts(names.iter().take(super::cold::boot_restore::NOTE_SAMPLE));
        let fills = count;
        if more == 0 {
            back!(
                NoteCoreRecon::BookedOwnFills {
                    fills,
                    while_down,
                    while_up,
                    seam,
                    account,
                    orders
                },
                old
            );
        } else {
            back!(
                NoteCoreRecon::BookedOwnFillsMore {
                    fills,
                    while_down,
                    while_up,
                    seam,
                    account,
                    orders,
                    more
                },
                old
            );
        }
    }
    let (fills, while_down, while_up, seam, more) = (usize::MAX, usize::MAX, 0, 0, usize::MAX);
    back!(
        NoteCoreRecon::BookedOwnFillsMore {
            fills,
            while_down,
            while_up,
            seam,
            account,
            orders: List::texts([""]),
            more
        },
        format!(
            "RECON booked {fills} fill(s) of our own order(s): {while_down} filled while the node was down, stamped \
             between the restored journal's last record and the start of the account's venue link (else the boot), 0 \
             missed while it was up and 0 of an order the restored state held resting whose trade id its ledger lacked \
             (the shutdown seam, any stamp), these two kinds seen on two passes in a row [account {account}]:  \
             ({more} more)"
        )
    );
}

#[test]
fn the_confirm_verdicts_render_back_with_their_reasons_and_outcomes() {
    let side = PositionSide::Long;
    for account in accounts() {
        for kind in KINDS {
            let id = 7;
            for symbol in symbols() {
                for x in FLOATS {
                    let why = NoteCoreReconWhy::ResizeMoved { symbol, side, now: x, saw: -x };
                    let old_why = format!(
                        "the local {symbol} {side} is now {x} where the pass saw {}: nothing booked; the next pass \
                         raises the row again against the book as it is",
                        -x
                    );
                    back!(why.clone(), old_why.clone());
                    back!(
                        NoteCoreRecon::ConfirmRefused { id, kind, why, account },
                        format!(
                            "RECON confirm #{id} {kind:?} REFUSED: {old_why} [account {account}]"
                        )
                    );
                }
                for (reason, words) in fill_drops() {
                    back!(reason, words.to_string());
                    let why = NoteCoreReconWhy::FillWouldDrop { symbol, reason };
                    back!(
                        NoteCoreRecon::ConfirmRefused { id, kind, why, account },
                        format!(
                            "RECON confirm #{id} {kind:?} REFUSED: the engine would drop the fill on {symbol}: \
                             {words}. Nothing booked; the next pass raises the row again [account {account}]"
                        )
                    );
                }
            }
            for by in [0, u64::MAX] {
                let why = NoteCoreReconWhy::Superseded { by };
                back!(
                    NoteCoreRecon::ConfirmRefused { id, kind, why, account },
                    format!(
                        "RECON confirm #{id} {kind:?} REFUSED: superseded by the confirm of #{by}: the venue's \
                         figure it booked already holds this fill, so nothing is booked [account {account}]"
                    )
                );
            }
            for (outcome, words) in outcomes() {
                let detail = "d".to_string();
                back!(outcome.clone(), words.clone());
                back!(
                    NoteCoreRecon::ConfirmAppliedWith {
                        id,
                        kind,
                        detail: detail.clone(),
                        outcome: outcome.clone(),
                        account
                    },
                    format!("RECON confirmed #{id} {kind:?}: d ({words}) [account {account}]")
                );
                back!(
                    NoteCoreRecon::ConfirmAppliedReregisteredWith {
                        id,
                        kind,
                        detail,
                        reregistered: 2,
                        outcome,
                        account
                    },
                    format!(
                        "RECON confirmed #{id} {kind:?}: d (re-registered 2 lost order(s)) ({words}) [account {account}]"
                    )
                );
            }
        }
        for symbol in symbols() {
            for rows in [vec![], vec![1_u64], vec![1, u64::MAX, 3]] {
                let listed = rows.iter().map(|r| format!("#{r}")).collect::<Vec<_>>().join(", ");
                let n = rows.len();
                back!(
                    NoteCoreRecon::ConfirmSupersededMissedFills {
                        id: 9,
                        rows: n,
                        symbol,
                        side: PositionSide::Short,
                        row_ids: List::texts(rows.iter().map(|r| format!("#{r}"))),
                        account
                    },
                    format!(
                        "RECON confirm #9 superseded {n} held MissingFill row(s) of {symbol} {} ({listed}): the venue's \
                         figure it booked already holds their fills, so none books again [account {account}]",
                        PositionSide::Short
                    )
                );
            }
        }
    }
}

/// Each confirm outcome, with the words `drop_orphan_position` and the partial-fold clause wrote.
fn outcomes() -> Vec<(NoteCoreReconOutcome, String)> {
    let mut all = vec![(
        NoteCoreReconOutcome::AlreadyFlat,
        "the local position is already flat: nothing booked".to_string(),
    )];
    for (dropped, fills) in [(0, 0), (1, usize::MAX)] {
        all.push((
            NoteCoreReconOutcome::PartlyBooked { dropped, fills },
            format!("NOT booked whole: the engine dropped {dropped} of {fills} proposed fill(s)"),
        ));
    }
    for symbol in symbols() {
        for x in FLOATS {
            let side = PositionSide::Both;
            all.push((
                NoteCoreReconOutcome::Dropped { symbol, side, qty: x, average_price: -x },
                format!("dropped the local {symbol} {side} {x} at its own average price {}: zero PnL, no commission", -x),
            ));
            all.push((
                NoteCoreReconOutcome::Shrank { symbol, side, from: x, to: 1e300, average_price: x },
                format!(
                    "shrank the local {symbol} {side} from {x} to the wallet's {} at its own average price {x}: zero \
                     PnL, no commission",
                    1e300
                ),
            ));
            let refusal = RefusalCoreOrphanDrop::QuantityMoved { symbol, now: x, saw: -x };
            let words = refusal.to_string();
            all.push((NoteCoreReconOutcome::DropRefused { refusal }, words));
        }
    }
    all
}

/// A gap and its old words: `reconcile_stops.rs`'s old `bare_text` listing of one position.
fn gap(symbol: Symbol, dir: i32, size: f64, covered: f64) -> (NoteCoreReconGap, String) {
    let held = NoteCoreReconHeld::of_direction(dir);
    let head = format!("{symbol} {} {}", if dir > 0 { "long" } else { "short" }, qty(size));
    if covered > LOCAL_VIEW_QUANTITY_TOLERANCE {
        let (covered, left) = (TrimmedFloat(covered), TrimmedFloat(size - covered));
        let words = format!("{head} (a stop covers {}, {} has none)", qty(covered.0), qty(left.0));
        (NoteCoreReconGap::Partly { symbol, held, size: TrimmedFloat(size), covered, left }, words)
    } else {
        (NoteCoreReconGap::Bare { symbol, held, size: TrimmedFloat(size) }, head)
    }
}

#[test]
fn the_position_without_stop_lines_render_back() {
    let report = "The order report of this venue may not list resting stops (known: bybit); check the venue before \
                  placing another stop.";
    let venue = Venue::Bybit;
    let sizes = [0.0, -0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, 0.1 + 0.2, 1.0];
    let [a, b, c] = symbols();
    let gaps: Vec<(NoteCoreReconGap, String)> = sizes
        .iter()
        .zip([a, b, c].into_iter().cycle())
        .enumerate()
        .flat_map(|(i, (&size, symbol))| {
            let dir = if i % 2 == 0 { 1 } else { -1 };
            [
                gap(symbol, dir, size, 0.0),
                gap(symbol, dir, size, 0.25),
                gap(symbol, 0, size, 2.0 * LOCAL_VIEW_QUANTITY_TOLERANCE),
            ]
        })
        .collect();
    for (note, words) in &gaps {
        back!(note.clone(), words.clone());
    }
    let g = |i: usize| gaps[i].0.clone();
    let w = |i: usize| gaps[i].1.clone();
    let bares = [
        (NoteCoreReconBare::One { a: g(0) }, format!("1 position with no full stop: {}", w(0))),
        (
            NoteCoreReconBare::Two { a: g(1), b: g(2) },
            format!("2 positions with no full stop: {}; {}", w(1), w(2)),
        ),
        (
            NoteCoreReconBare::Three { a: g(3), b: g(4), c: g(5) },
            format!("3 positions with no full stop: {}; {}; {}", w(3), w(4), w(5)),
        ),
        (
            NoteCoreReconBare::More {
                count: usize::MAX,
                a: g(6),
                b: g(7),
                c: g(8),
                more: usize::MAX - 3,
            },
            format!(
                "{} positions with no full stop: {}; {}; {} and {} more",
                usize::MAX,
                w(6),
                w(7),
                w(8),
                usize::MAX - 3
            ),
        ),
    ];
    for account in accounts() {
        for (bare, listed) in &bares {
            back!(bare.clone(), listed.clone());
            for symbol in symbols() {
                for book in ["bybit", "bybit/ALT"] {
                    let flatten = format!(
                        "`vike-trader trade position flatten {book} {symbol} --node <host:port>`"
                    );
                    let rest = format!(
                        "If it has none, place a reduce-only stop there, or close the position with {flatten}."
                    );
                    let no_rest = format!(
                        "This venue's capability row declares no reduce-only stop (no reduce-only flag or no stop kind), \
                         so this node does not count on one resting at the venue for this position: a stop the venue \
                         itself lists in its order report would count (none was listed), and a stop held by this node \
                         (a strategy's, or your `submit --type stop --reduce-only` where the venue has no native stop) \
                         counts while the node is up and protects nothing while it is down. A venue that rests its \
                         stops per trade may hold one the report did not list, so check the venue. Close the position \
                         with {flatten} if it needs protection."
                    );
                    let line = |lead: &str, advice: &str| {
                        format!("{lead} {account} {venue}: {listed}. {report} {advice}")
                    };
                    let (bare, book) = (bare.clone(), book.to_string());
                    back!(
                        NoteCoreRecon::StopCoverMissing {
                            account,
                            venue,
                            bare: bare.clone(),
                            book: book.clone(),
                            symbol
                        },
                        line("POSITION WITHOUT STOP:", &rest)
                    );
                    back!(
                        NoteCoreRecon::StopCoverMissingNoRest {
                            account,
                            venue,
                            bare: bare.clone(),
                            book: book.clone(),
                            symbol
                        },
                        line("POSITION WITHOUT STOP:", &no_rest)
                    );
                    back!(
                        NoteCoreRecon::StopCoverStill {
                            account,
                            venue,
                            bare: bare.clone(),
                            book: book.clone(),
                            symbol
                        },
                        line("POSITION WITHOUT STOP still:", &rest)
                    );
                    back!(
                        NoteCoreRecon::StopCoverStillNoRest { account, venue, bare, book, symbol },
                        line("POSITION WITHOUT STOP still:", &no_rest)
                    );
                }
            }
        }
        let cleared = |count: String, names: String| {
            format!(
                "POSITION WITHOUT STOP cleared: {account} {venue}: {count} now covered by a stop or no longer open: {names}"
            )
        };
        for symbol in symbols() {
            back!(
                NoteCoreRecon::StopCoverClearedOne { account, venue, symbol },
                cleared("1 position".to_string(), symbol.to_string())
            );
        }
        let names = symbols().map(|s| s.to_string());
        back!(
            NoteCoreRecon::StopCoverCleared {
                account,
                venue,
                count: 3,
                symbols: List::texts(symbols())
            },
            cleared("3 positions".to_string(), names.join(", "))
        );
        back!(
            NoteCoreRecon::StopCoverClearedMore {
                account,
                venue,
                count: usize::MAX,
                symbols: List::texts(symbols()),
                more: usize::MAX - 3
            },
            cleared(
                format!("{} positions", usize::MAX),
                format!("{} and {} more", names.join(", "), usize::MAX - 3)
            )
        );
        for (exit, entry) in ids().into_iter().zip(ids().into_iter().rev()) {
            for symbol in symbols() {
                for (size, covered) in [
                    (1.0, 0.0),
                    (0.30000000000000004, 0.1),
                    (f64::NAN, f64::INFINITY),
                    (-0.0, 1e300),
                ] {
                    let held = NoteCoreReconHeld::of_direction(-1);
                    let partial = if covered > LOCAL_VIEW_QUANTITY_TOLERANCE {
                        format!(" ({} of it is covered by another stop)", qty(covered))
                    } else {
                        String::new()
                    };
                    let gap = if covered > LOCAL_VIEW_QUANTITY_TOLERANCE {
                        NoteCoreReconGap::BracketPartly {
                            symbol,
                            held,
                            size: TrimmedFloat(size),
                            covered: TrimmedFloat(covered),
                        }
                    } else {
                        NoteCoreReconGap::Bare { symbol, held, size: TrimmedFloat(size) }
                    };
                    let book = "bybit/ALT".to_string();
                    back!(
                        NoteCoreRecon::StopCoverBracketStopDied {
                            exit: exit.clone(),
                            entry: entry.clone(),
                            account,
                            venue,
                            gap,
                            book,
                            symbol
                        },
                        format!(
                            "POSITION WITHOUT STOP: the stop {exit} of bracket entry {entry} ended unfilled after the \
                             entry filled: {account} {venue}: {symbol} short {}{partial} has no full stop. Place a \
                             reduce-only stop there, or close the position with `vike-trader trade position flatten \
                             bybit/ALT {symbol} --node <host:port>`. This node does not flatten it.",
                            qty(size)
                        )
                    );
                }
            }
        }
    }
}

#[test]
fn the_held_release_notes_render_back() {
    let venue = Venue::Bybit;
    for order in ids() {
        for at in [0, i64::MIN, i64::MAX] {
            back!(
                NoteCoreHeldRelease::Held { order: order.clone(), at },
                format!("order {order} HELD: releases at {at} (epoch ms)")
            );
            for symbol in symbols() {
                for (side, words) in [
                    (OrderReleasePriceSide::Above, "at or above"),
                    (OrderReleasePriceSide::Below, "at or below"),
                ] {
                    for level in FLOATS {
                        back!(
                            NoteCoreHeldRelease::HeldOnPrice {
                                order: order.clone(),
                                at,
                                symbol,
                                side,
                                level
                            },
                            format!(
                                "order {order} HELD: releases at {at} (epoch ms) once {symbol} is {words} {level}"
                            )
                        );
                        back!(
                            NoteCoreHeldRelease::HeldOnVenuePrice {
                                order: order.clone(),
                                at,
                                symbol,
                                venue,
                                side,
                                level
                            },
                            format!(
                                "order {order} HELD: releases at {at} (epoch ms) once {symbol} on {venue} is {words} {level}"
                            )
                        );
                    }
                }
            }
        }
        for (wait, words) in waits() {
            back!(wait.clone(), words.clone());
            back!(
                NoteCoreHeldRelease::StillHeld { order: order.clone(), wait },
                format!("order {order} still HELD: {words}")
            );
        }
        for refusal in [
            vike_risk::RefusalExecutionRisk::MountLeverageUnpriced,
            vike_risk::RefusalExecutionRisk::CashOversell { free: -0.0, qty: f64::NAN },
        ] {
            let why = refusal.to_string();
            back!(
                NoteCoreHeldRelease::NotReleasedLeverage { order: order.clone(), refusal },
                format!("order {order} NOT RELEASED: {why}")
            );
        }
        let canceled = vike_model::RELEASE_CANCELED_REASON;
        back!(
            NoteCoreHeldRelease::Ended { order: order.clone() },
            format!("held order {order} {canceled}")
        );
        back!(
            NoteCoreHeldRelease::EndedMassCancel { order: order.clone() },
            format!("held order {order} canceled before its release (mass-cancel)")
        );
        for account in accounts() {
            back!(
                NoteCoreHeldRelease::NotReleasedNoEngine { order: order.clone(), account },
                format!(
                    "order {order} NOT RELEASED: its account {account} runs no engine; it stays held until that account \
                     runs or it is cancelled"
                )
            );
            back!(
                NoteCoreHeldRelease::EndedNoEngine { order: order.clone(), account },
                format!("held order {order} {canceled} (its account {account} runs no engine)")
            );
            back!(
                NoteCoreHeldRelease::EndedMassCancelNoEngine { order: order.clone(), account },
                format!(
                    "held order {order} canceled before its release (mass-cancel) (its account {account} runs no engine)"
                )
            );
        }
        let why = vike_execution::execution_engine::ADJUSTABLE_MODIFY_REASON;
        back!(
            NoteCoreHeldRelease::ModifyRefusedAdjustable { order: order.clone() },
            format!("held order {order} NOT modified: {why}")
        );
        back!(
            NoteCoreHeldRelease::Modified { order: order.clone() },
            format!("held order {order} modified in place")
        );
    }
    for listed in [vec![], vec!["c1"], vec!["c1", "", "ордер"]] {
        let n = listed.len();
        back!(
            NoteCoreHeldRelease::Restored { count: n, orders: List::texts(&listed) },
            format!(
                "RESTORE HELD: {n} order(s) held for their release are held again ({})",
                listed.join(", ")
            )
        );
    }
}

/// Each reason a held order waits, with the words `release_price` and `release_due` wrote.
fn waits() -> Vec<(NoteCoreHeldWait, String)> {
    let venue = Venue::Bybit;
    let mut all = Vec::new();
    for symbol in symbols() {
        for (age_s, max_s) in [(0, 0), (i64::MIN, u64::MAX), (-1, 5)] {
            all.push((
                NoteCoreHeldWait::PriceStale { venue, symbol, age_s, max_s },
                format!("{venue}'s last {symbol} price is {age_s} s old, and a price older than {max_s} s never releases"),
            ));
        }
        all.push((
            NoteCoreHeldWait::PriceMissing { symbol, venue },
            format!("no price of {symbol} on {venue} on this node yet"),
        ));
        for account in accounts() {
            all.push((
                NoteCoreHeldWait::NoEngine { account, symbol },
                format!("its account {account} runs no engine on this node now, so its {symbol} price is not read"),
            ));
        }
        all.push((
            NoteCoreHeldWait::NoVenueAccount { venue, symbol },
            format!("no {venue} account runs on this node now, so its {symbol} price is not read"),
        ));
    }
    all
}

#[test]
fn the_core_held_stop_notes_render_back() {
    let venue = Venue::Bybit;
    for arm in ids() {
        for secs in [0, i64::MIN, 120] {
            back!(
                NoteCoreHeldStop::HoldLapsed { arm: arm.clone(), secs },
                format!(
                    "CORE-HELD STOP {arm} hold LAPSED: no reconcile pass reached its account in {secs} s (reconcile \
                     off, or its fetch keeps failing), so it is released and fires NOW against the book as it stands"
                )
            );
            for (count, crossed) in [(0, 0), (usize::MAX, 1)] {
                back!(
                    NoteCoreHeldStop::HoldsLapsed { count, secs, crossed },
                    format!(
                        "CORE-HELD STOP(S) hold LAPSED: {count} restored stop(s) waited {secs} s for a reconcile pass \
                         of their account and none came (reconcile off, or its fetch keeps failing); they are released \
                         against the book as it stands: the {crossed} a price crossed while held, or the restore walk \
                         found crossed while the node was down, fire NOW, the rest on the next tick that crosses them"
                    )
                );
                for account in accounts() {
                    back!(
                        NoteCoreHeldStop::Released { count, account, crossed },
                        format!(
                            "CORE-HELD STOP(S) RELEASED: {count} restored stop(s) of {account} were waiting for its \
                             first reconcile pass, which has landed; the {crossed} a price crossed while held, or the \
                             restore walk found crossed while the node was down, fire NOW, at the price as it stands, \
                             and the rest fire on the next tick that crosses them."
                        )
                    );
                    back!(
                        NoteCoreHeldStop::ReleasedLinkUp { count, account },
                        format!(
                            "CORE-HELD STOP(S) RELEASED: the trade link of account {account} is back up; the {count} \
                             stop(s) that crossed while it was down fire NOW, at the price as it stands."
                        )
                    );
                }
            }
        }
        for symbol in symbols() {
            for x in FLOATS {
                for account in accounts() {
                    back!(
                        NoteCoreHeldStop::CrossedWhileHeld {
                            arm: arm.clone(),
                            venue,
                            symbol,
                            trigger: x,
                            account,
                            secs: 120
                        },
                        format!(
                            "CORE-HELD STOP {arm} on {venue} {symbol} crossed its trigger {x} while HELD: it was \
                             restored from the journal and account {account} has not had its first reconcile pass yet, \
                             so the book it would be capped against is the last snapshot's and not the venue's. It \
                             fires the moment that pass lands, at the price then, or after 120 s if none comes."
                        )
                    );
                    back!(
                        NoteCoreHeldStop::CrossedWhileLinkDown {
                            arm: arm.clone(),
                            venue,
                            symbol,
                            trigger: x,
                            account
                        },
                        format!(
                            "CORE-HELD STOP {arm} on {venue} {symbol} crossed its trigger {x} while the trade link of \
                             account {account} is DOWN: a close sent now would not reach the venue, so it is HELD with \
                             its crossing and fires the moment that link is back, at the price then, whether or not \
                             the price is still through it."
                        )
                    );
                }
                back!(
                    NoteCoreHeldStop::ClearedOtherSide {
                        id: arm.clone(),
                        venue,
                        symbol,
                        position: x
                    },
                    format!(
                        "CORE-HELD STOP {arm} CLEARED: its position in {venue} {symbol} is now on the other side ({x}), \
                         closed by another order, so a stop that outlived it would close the next position opened on \
                         the far side of its trigger. Arm another if you want one."
                    )
                );
                let open = NoteCoreHeldOpen::Open { room: x, venue, symbol };
                let open_words = format!("{x} of {venue} {symbol}");
                back!(open.clone(), open_words.clone());
                for (close, venues_close, how, venues) in closes() {
                    back!(close.clone(), how.clone());
                    back!(venues_close.clone(), venues.clone());
                    back!(
                        NoteCoreHeldStop::Withdrawn {
                            id: arm.clone(),
                            arm: arm.clone(),
                            venue,
                            symbol,
                            close: venues_close
                        },
                        format!(
                            "cancel {arm}: CORE-HELD STOP {arm} on {venue} {symbol} had FIRED; it will not be re-armed. \
                             The close it sent {venues}."
                        )
                    );
                    back!(
                        NoteCoreHeldStop::GaveUpSameRefusal {
                            arm: arm.clone(),
                            close: close.clone(),
                            open: open.clone()
                        },
                        format!(
                            "CORE-HELD STOP {arm} GAVE UP: the close it sent {how}, and the venue refused it the same way \
                             as the close before it: a re-arm would be refused again, so {open_words} is UNPROTECTED. \
                             Look at the account, then arm a stop again."
                        )
                    );
                    back!(
                        NoteCoreHeldStop::GaveUpMaxRearms {
                            arm: arm.clone(),
                            close: close.clone(),
                            max: u8::MAX,
                            open: open.clone()
                        },
                        format!(
                            "CORE-HELD STOP {arm} GAVE UP: the close it sent {how}, {} re-arms in a row did not take the \
                             position and {open_words} is UNPROTECTED. Look at the account, then arm a stop again.",
                            u8::MAX
                        )
                    );
                    back!(
                        NoteCoreHeldStop::Rearmed {
                            arm: arm.clone(),
                            new_arm: OrderClientId::from("n2"),
                            close: close.clone(),
                            open: open.clone(),
                            qty: -x,
                            trigger: x,
                            n: 0,
                            max: 3
                        },
                        format!(
                            "CORE-HELD STOP {arm} RE-ARMED as n2: the close it sent {how}, and {open_words} is still \
                             open. Armed again for {} at {x} (re-arm 0 of 3).",
                            -x
                        )
                    );
                    back!(
                        NoteCoreHeldStop::RearmFailed {
                            arm: arm.clone(),
                            close: close.clone(),
                            open: open.clone()
                        },
                        format!(
                            "CORE-HELD STOP {arm} could NOT be re-armed (its close {how}): {open_words} is UNPROTECTED. \
                             Arm a stop again."
                        )
                    );
                }
            }
            back!(
                NoteCoreHeldStop::ClearedFlat { id: arm.clone(), venue, symbol },
                format!(
                    "CORE-HELD STOP {arm} CLEARED: its position in {venue} {symbol} is now flat, closed by another \
                     order, so a stop that outlived it would close the next position opened on the far side of its \
                     trigger. Arm another if you want one."
                )
            );
        }
    }
}

/// Each way a fired stop's close ended: its note in the re-arm's wording and in the cancel's, and the old words of
/// each.
fn closes() -> Vec<(NoteCoreHeldClose, NoteCoreHeldClose, String, String)> {
    let refused = "was refused before it was registered".to_string();
    let mut all = vec![(
        NoteCoreHeldClose::RefusedBeforeRegistered,
        NoteCoreHeldClose::RefusedBeforeRegistered,
        refused.clone(),
        refused,
    )];
    for listed in [vec!["c1"], vec!["c1", "", "ордер"]] {
        let joined = listed.join(", ");
        all.push((
            NoteCoreHeldClose::EndedOpen { closes: List::texts(&listed) },
            NoteCoreHeldClose::VenuesOrder { closes: List::texts(&listed) },
            format!(
                "({joined}) ended with the position still open (refused, or filled only in part)"
            ),
            format!("({joined}) is the venue's order and is not cancelled by this"),
        ));
    }
    all
}
