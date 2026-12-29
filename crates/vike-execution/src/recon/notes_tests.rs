//! **Every held reconcile alert's note renders back to the words its `format!` wrote** (`notes.rs`): its `Display`, its
//! checked code and the generated table's words for its code (what a screen runs) each equal the old `format!` body,
//! kept here, at edge values (an empty, a plain and a non-ASCII text; a negative zero, a tiny, a huge and a non-finite
//! figure), so the alert's words, and the held row's identity built from them, did not move. Every id is built.

use std::collections::BTreeSet;

use super::*;
use crate::recon::ReconcileDivergence;

const FIGURES: [f64; 7] = [0.0, -0.0, -1.5, 1e-9, 123_456_789.125, f64::NAN, f64::INFINITY];
const TEXTS: [&str; 3] = ["", "c-1", "ЖЁЛТЫЙ \"q\" {x}"];
const SIDES: [PositionSide; 3] = [PositionSide::Both, PositionSide::Long, PositionSide::Short];
const STATUSES: [&str; 2] = ["ACCEPTED", "FILLED"];

fn symbols() -> [Symbol; 3] {
    [Symbol::EMPTY, Symbol::new("BTCUSDT"), Symbol::new("ЖЁЛТЫЙ-PERP")]
}

/// `$note` renders back to `$old`: its checked code is its code, and its words, `Display` and the screen's alike.
macro_rules! renders {
    ($note:expr, $old:expr, $built:expr) => {{
        let note = &$note;
        let old: &str = &$old;
        assert_eq!(
            note.checked_error(),
            Some(note.error_code()),
            "{note:?} does not render back to {old:?}"
        );
        assert_eq!(note.to_string(), old, "{note:?}: its words are the old line's");
        let screen =
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &note.error_code()));
        assert_eq!(screen.as_deref(), Some(old), "{note:?}: a screen's words");
        $built.insert(note.id().word());
    }};
}

/// Every `NoteExecutionReconWhat`, `NoteExecutionReconTerms` and `NoteExecutionReconJournal` against
/// `ReconcileDivergence::describe`'s and `diff`'s old `format!`s, each with its words.
fn every_what(built: &mut BTreeSet<&'static str>) -> Vec<(NoteExecutionReconWhat, String)> {
    use NoteExecutionReconWhat as W;
    let mut out = Vec::new();
    for venue in [Venue::Bybit, Venue::Binance] {
        for symbol in symbols() {
            for (k, &qty) in FIGURES.iter().enumerate() {
                let px = FIGURES[(k + 3) % FIGURES.len()];
                for text in TEXTS {
                    let order = OrderClientId::new(text);
                    let some = Some(order.clone());
                    out.push((
                        W::MissingFill { venue, symbol, qty, px, order: order.clone() },
                        format!(
                            "{} {} qty={} px={} order_client_id={:?}",
                            venue, symbol, qty, px, some
                        ),
                    ));
                }
                let none: Option<OrderClientId> = None;
                out.push((
                    W::MissingFillNoOrder { venue, symbol, qty, px },
                    format!(
                        "{} {} qty={} px={} order_client_id={:?}",
                        venue, symbol, qty, px, none
                    ),
                ));
            }
            for status in STATUSES {
                for text in TEXTS {
                    let order = OrderClientId::new(text);
                    let some = Some(order.clone());
                    let head = format!(
                        "{} {} order_client_id={:?} status={:?}",
                        venue, symbol, some, status
                    );
                    out.push((
                        W::MissingTerminal { venue, symbol, order: order.clone(), status },
                        head.clone(),
                    ));
                    out.push((
                        W::UnknownOrder { venue, symbol, order: order.clone(), status },
                        head.clone(),
                    ));
                    for words in TEXTS {
                        out.push((
                            W::UnknownOrderWords {
                                venue,
                                symbol,
                                order: order.clone(),
                                status,
                                words: words.to_string(),
                            },
                            format!("{head} — {words}"),
                        ));
                    }
                }
                let none: Option<OrderClientId> = None;
                let head =
                    format!("{} {} order_client_id={:?} status={:?}", venue, symbol, none, status);
                out.push((W::MissingTerminalNoOrder { venue, symbol, status }, head.clone()));
                out.push((W::UnknownOrderNoOrder { venue, symbol, status }, head));
            }
            for side in SIDES {
                for (k, &qty) in FIGURES.iter().enumerate() {
                    let other = FIGURES[(k + 2) % FIGURES.len()];
                    out.push((
                        W::PositionDrift {
                            venue,
                            symbol,
                            side: side_debug(side),
                            venue_qty: qty,
                            local_qty: other,
                        },
                        format!(
                            "{} {} {:?} venue_qty={} local_qty={other}",
                            venue, symbol, side, qty
                        ),
                    ));
                    out.push((
                        W::PositionOnlyExternal {
                            venue,
                            symbol,
                            side: side_debug(side),
                            qty,
                            average_price: other,
                        },
                        format!(
                            "{} {} {:?} qty={} average_price={} — the venue holds a position this process has \
                             no book for",
                            venue, symbol, side, qty, other
                        ),
                    ));
                }
            }
            for text in TEXTS {
                let journal =
                    NoteExecutionReconJournal::Fill { trade: text.to_string(), venue, symbol };
                let words = format!(
                    "trade_id {} ({} {}) is recorded in the journal but missing from live local \
                     state — possible restore/persistence bug",
                    text, venue, symbol
                );
                renders!(journal, words, built);
                out.push((W::Journal { journal }, words));
                let journal =
                    NoteExecutionReconJournal::Order { order: text.into(), venue, symbol };
                let words = format!(
                    "order {} ({} {}) is recorded live in the journal but missing from live \
                     local state — possible restore/persistence bug",
                    text, venue, symbol
                );
                renders!(journal, words, built);
                out.push((W::Journal { journal }, words));
            }
        }
    }
    for text in TEXTS {
        let order_client_id = OrderClientId::new(text);
        out.push((
            W::OrphanLocalOrder { order: order_client_id.clone() },
            format!("order_client_id={order_client_id}"),
        ));
        for venue in TEXTS {
            for symbol in TEXTS {
                for side in SIDES {
                    for &local_quantity in &FIGURES {
                        out.push((
                            W::OrphanLocalPosition {
                                venue: venue.to_string(),
                                symbol: symbol.to_string(),
                                side,
                                local_qty: local_quantity,
                            },
                            format!(
                                "{venue} {symbol} {side} local_qty={local_quantity} — the venue reports none"
                            ),
                        ));
                    }
                }
                for (k, &local) in FIGURES.iter().enumerate() {
                    let venue_balance = FIGURES[(k + 1) % FIGURES.len()];
                    out.push((
                        W::BalanceDrift {
                            venue: venue.to_string(),
                            asset: symbol.to_string(),
                            local,
                            venue_balance,
                        },
                        format!("{venue} {symbol} local={local} venue={venue_balance}"),
                    ));
                }
                out.push((
                    W::OrderTermsDriftNoTerms {
                        venue: venue.to_string(),
                        symbol: symbol.to_string(),
                        order: order_client_id.clone(),
                    },
                    format!(
                        "{venue} {symbol} order_client_id={order_client_id}  — the venue's order rests at \
                         other terms than the book's (a modify whose answer was lost, or an edit at the venue)"
                    ),
                ));
                for (terms, words) in every_terms(built) {
                    out.push((
                        W::OrderTermsDrift {
                            venue: venue.to_string(),
                            symbol: symbol.to_string(),
                            order: order_client_id.clone(),
                            terms,
                        },
                        format!(
                            "{venue} {symbol} order_client_id={order_client_id} {words} — the venue's order \
                             rests at other terms than the book's (a modify whose answer was lost, or an edit \
                             at the venue)"
                        ),
                    ));
                }
            }
        }
    }
    out
}

/// `drifted_terms` through `ReconcileDivergence::says` (the private helper is reached by its one caller).
fn out_terms(
    price: Option<(f64, f64)>,
    trigger_price: Option<(f64, f64)>,
    qty: Option<(f64, f64)>,
) -> Option<NoteExecutionReconTerms> {
    let d = ReconcileDivergence::OrderTermsDrift {
        venue: "bybit".into(),
        symbol: "BTCUSDT".into(),
        order_client_id: vike_order_sessions::test_support::key("c-1"),
        price,
        trigger_price,
        qty,
        timestamp: 0,
    };
    match d.says(&vike_order_sessions::test_support::table()) {
        NoteExecutionReconWhat::OrderTermsDrift { terms, .. } => Some(terms),
        _ => None,
    }
}

/// Every drifted-terms combination against the old `terms_words` join.
fn every_terms(built: &mut BTreeSet<&'static str>) -> Vec<(NoteExecutionReconTerms, String)> {
    let old = |price: Option<(f64, f64)>, trigger: Option<(f64, f64)>, qty: Option<(f64, f64)>| {
        let word = |name: &str, t: Option<(f64, f64)>| {
            t.map(|(local, venue)| format!("{name} local={local} venue={venue}"))
        };
        [word("price", price), word("trigger", trigger), word("qty", qty)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(out_terms(None, None, None).is_none(), "no drifted term names none");
    let mut out = Vec::new();
    for (k, &a) in FIGURES.iter().enumerate() {
        let b = FIGURES[(k + 1) % FIGURES.len()];
        let pair = Some((a, b));
        for mask in 1..8_u8 {
            let price = pair.filter(|_| mask & 1 != 0);
            let trigger = pair.map(|(x, y)| (y, x)).filter(|_| mask & 2 != 0);
            let qty = pair.map(|(x, _)| (x, x)).filter(|_| mask & 4 != 0);
            let terms = out_terms(price, trigger, qty).expect("a drifted term");
            let words = old(price, trigger, qty);
            renders!(terms, words, built);
            out.push((terms, words));
        }
    }
    out
}

#[test]
fn every_reconcile_alert_note_renders_back_to_its_words() {
    use NoteExecutionRecon as N;
    let mut built = BTreeSet::new();
    let whats = every_what(&mut built);
    let mut foreigns = Vec::new();
    // `foreign_instance_note`'s old `format!`, `origin` empty where the divergence's words name their tag.
    let foreign_words = |origin: &str, local: &str| {
        format!(
            "placed by ANOTHER INSTANCE ({origin}this instance is {local}) — two \
             deployments are trading this venue account; nothing was folded into local books"
        )
    };
    for local in ["ap1", "ЖЁЛТЫЙ"] {
        foreigns.push((
            NoteExecutionReconForeign::Named { local: local.to_string() },
            foreign_words("", local),
        ));
        for theirs in ["bx2", ""] {
            let origin = format!("origin={theirs}, ");
            foreigns.push((
                NoteExecutionReconForeign::Theirs {
                    theirs: theirs.to_string(),
                    local: local.to_string(),
                },
                foreign_words(&origin, local),
            ));
        }
    }
    let holds = [
        (
            NoteExecutionReconHold::Flat,
            " — the venue row is flat and carries no average price: a confirm \
             closes the LOCAL remainder at the local position's own average price (zero PnL, no commission), \
             never at a price the venue did not report",
        ),
        (
            NoteExecutionReconHold::SpotShrink,
            " — the spot wallet holds less of the coin than the strategy bought \
             (sold or withdrawn by hand): it is held for the operator under every policy, and a confirm shrinks \
             the LOCAL position to the wallet's figure at the local position's own average price (zero PnL, \
             no commission); the wallet's coins beyond the strategy's are the user's and never adopted",
        ),
        (
            NoteExecutionReconHold::Netted,
            " — the venue row carries no usable average price, and a missed \
             fill of this pass nets into it: there is no price to book at, so a confirm folds nothing; \
             confirm the missed fill and the next pass re-checks what is left",
        ),
        (
            NoteExecutionReconHold::Unpriced,
            " — the venue row carries no usable average price (0 or not a \
             number) and is not flat: resolving it would book the difference at that price, and no price \
             of ours is safe to use, so a confirm REFUSES and books nothing; read the position at the \
             venue and fix it there (the next pass raises it again while the row stays unpriced)",
        ),
    ];
    for (foreign, words) in &foreigns {
        renders!(foreign, words, built);
    }
    for (hold, words) in &holds {
        renders!(hold, words, built);
    }
    for (what, words) in &whats {
        renders!(what, words, built);
        renders!(N::Held { what: what.clone() }, words, built);
    }
    // The composites over a sample of each part (the parts render alone above).
    for (what, words) in whats.iter().step_by(97) {
        for (foreign, f) in &foreigns {
            renders!(
                N::HeldForeign { what: what.clone(), foreign: foreign.clone() },
                format!("{words} — {f}"),
                built
            );
            for (hold, h) in &holds {
                renders!(
                    N::HeldForeignNoted {
                        what: what.clone(),
                        foreign: foreign.clone(),
                        hold: hold.clone()
                    },
                    format!("{words} — {f}{h}"),
                    built
                );
            }
        }
        for (hold, h) in &holds {
            renders!(
                N::HeldNoted { what: what.clone(), hold: hold.clone() },
                format!("{words}{h}"),
                built
            );
        }
    }
    for venue in TEXTS {
        for asset in TEXTS {
            for (k, &venue_balance) in FIGURES.iter().enumerate() {
                let expected = FIGURES[(k + 2) % FIGURES.len()];
                renders!(
                    N::BalanceDrift {
                        venue: venue.to_string(),
                        asset: asset.to_string(),
                        venue_balance,
                        expected,
                        unexplained: venue_balance - expected,
                    },
                    format!(
                        "balance drift {venue} {asset}: venue {venue_balance} vs expected {expected} \
                         ({:+} unexplained)",
                        venue_balance - expected
                    ),
                    built
                );
            }
            for side in SIDES {
                for &local_quantity in &FIGURES {
                    let (symbol, position_side) = (asset, side);
                    renders!(
                        N::OrphanPosition {
                            venue: venue.to_string(),
                            symbol: symbol.to_string(),
                            side,
                            local: local_quantity,
                        },
                        format!(
                            "local {venue} {symbol} {position_side} position {local_quantity} has NO venue \
                             position row this pass — the venue never reported it (not a drift: there \
                             is no venue qty to compare against). Nothing is auto-applied: verify at \
                             the venue whether the position is genuinely flat or simply unreported."
                        ),
                        built
                    );
                }
            }
        }
    }
    for ids in [vec!["c-1"], vec!["", "c-1", "ЖЁЛТЫЙ"], (0..8).map(|_| "c-x").collect::<Vec<_>>()]
    {
        let n = ids.len();
        for more in [0, 1, 9_000] {
            let sample = ids.join(", ");
            let shown = if more == 0 { sample.clone() } else { format!("{sample} (+{more} more)") };
            let words = format!(
                "{} live LOCAL order(s) absent from this pass's venue order report: {shown}. Nothing \
                 is auto-applied and there is nothing to confirm INTO an action: an absent row is \
                 equally consistent with a terminal we missed, an order still in flight to the venue, \
                 and an order report that does not echo our client id. Verify at the venue, then \
                 cancel or re-sync by hand.",
                n + more
            );
            let sample = vike_errors::List::texts(ids.iter());
            let note = if more == 0 {
                N::OrphanOrders { count: n, sample }
            } else {
                N::OrphanOrdersMore { count: n + more, sample, more }
            };
            renders!(note, words, built);
        }
    }
    for venue in [Venue::Bybit, Venue::Binance] {
        for symbol in symbols() {
            for text in TEXTS {
                for status in STATUSES {
                    for (k, &filled_qty) in FIGURES.iter().enumerate() {
                        let qty = FIGURES[(k + 4) % FIGURES.len()];
                        renders!(
                            N::UnknownOrder {
                                venue_order_id: text.to_string(),
                                venue,
                                symbol,
                                status,
                                filled: filled_qty,
                                qty,
                            },
                            format!(
                                "unknown venue order {} ({} {}) status {} filled {}/{}",
                                text, venue, symbol, status, filled_qty, qty
                            ),
                            built
                        );
                    }
                }
                for side in SIDES {
                    for &local_quantity in &FIGURES {
                        renders!(
                            N::NothingToReduce {
                                venue,
                                symbol,
                                side,
                                local: local_quantity,
                                order: text.into(),
                            },
                            format!(
                                "local {venue} {} {side} position {local_quantity}: the VENUE refused a \
                                 reduce-only close of it (order client id {}) because it holds nothing in that \
                                 direction to reduce. The book and the venue disagree (the venue closed \
                                 it without telling this node, or it never held it). Nothing is \
                                 auto-applied: look at the account at the venue, then `trade reconcile confirm` \
                                 drops the local position at its own average price (zero PnL, no commission).",
                                symbol, text
                            ),
                            built
                        );
                    }
                }
                for side in [1, -1, 0, i32::MIN] {
                    for (k, &last_qty) in FIGURES.iter().enumerate() {
                        let last_price = FIGURES[(k + 5) % FIGURES.len()];
                        renders!(
                            N::UnprovenFill {
                                trade: text.to_string(),
                                venue,
                                symbol,
                                side,
                                qty: last_qty,
                                px: last_price,
                            },
                            format!(
                                "fill {} ({venue} {} side {} qty {} px {}) carries NO timestamp and its trade id \
                                 is not in the days of fills this account's ledger keeps (restored from a bounded \
                                 journal Snapshot): it cannot be told from a fill booked before them, so it was NOT \
                                 booked. Read the account at the venue; a confirm books nothing.",
                                text, symbol, side, last_qty, last_price
                            ),
                            built
                        );
                    }
                }
            }
        }
    }
    let every: BTreeSet<&'static str> = NoteExecutionReconId::ALL
        .iter()
        .map(|id| id.word())
        .chain(NoteExecutionReconWhatId::ALL.iter().map(|id| id.word()))
        .chain(NoteExecutionReconTermsId::ALL.iter().map(|id| id.word()))
        .chain(NoteExecutionReconJournalId::ALL.iter().map(|id| id.word()))
        .chain(NoteExecutionReconForeignId::ALL.iter().map(|id| id.word()))
        .chain(NoteExecutionReconHoldId::ALL.iter().map(|id| id.word()))
        .collect();
    assert_eq!(built, every, "every id is built");
    assert_eq!(every.len(), 41);
}
