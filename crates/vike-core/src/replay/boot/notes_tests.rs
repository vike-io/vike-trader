//! **Every journal restore note renders back to its words** (decision 0319): each variant of [`NoteCoreJournalRestore`]
//! and of its sub-notes against the words the `format!` of `crate::replay::boot` and
//! `CoreThread::journal_owed_execution_reports` wrote before they were typed (copied here as they stood), byte for
//! byte, at plain and edge values (zero and the extremes of a count, a sequence and a clock, a negative and a
//! non-finite figure, an empty text, a text with braces, every chain of causes, a list at its edges), and its code
//! alone renders back to those words (`checked_error`), which is what a screen shows.

use super::*;
use std::collections::HashSet;
use vike_journal::JournalCorruptCause;

/// `note` is `words`, byte for byte, and its code alone renders back to them.
fn pinned<E: vike_errors::ErrorEnum + std::fmt::Debug>(note: &E, words: &str) {
    assert_eq!(note.to_string(), words, "{note:?}");
    assert!(note.checked_error().is_some(), "{note:?} does not render back to {words:?}");
}

/// Texts a note names: a path, nothing, braces (no hole), a dash and a quote.
const TEXTS: [&str; 4] =
    ["/var/lib/vike/settings/state/journal", "", "{not a hole}", "a — \"quoted\" `word`"];

/// Counts: none, one, and the largest.
const COUNTS: [usize; 3] = [0, 1, usize::MAX];

/// Sequences and offsets: none, one, and the largest.
const SEQUENCES: [u64; 3] = [0, 1, u64::MAX];

/// Clocks: zero, a real one, and the extremes.
const CLOCKS: [i64; 4] = [0, 1_800_000_000_000, i64::MIN, i64::MAX];

/// Figures an arm prints: plain, negative zero, a fraction, the extremes, and the three that are not finite.
const FIGURES: [f64; 8] =
    [1.5, -0.0, 0.1, -12_345.678, f64::MAX, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

const CAUSES: [JournalCorruptCause; 3] = [
    JournalCorruptCause::OobLen,
    JournalCorruptCause::CheckMismatch,
    JournalCorruptCause::ParseFailed,
];

/// Id lists a note names: one, two, the most a list holds, and one past it (the old line named every id; a list
/// ends in the kit's mark past `vike_errors::MAX_LIST_ITEMS`).
fn id_lists() -> Vec<Vec<String>> {
    [1, 2, vike_errors::MAX_LIST_ITEMS, vike_errors::MAX_LIST_ITEMS + 1]
        .iter()
        .map(|&n| (0..n).map(|i| format!("S00A{i}")).collect())
        .collect()
}

/// The words the old line wrote for `ids`: every one joined by `, `; past the list's bound the list's own words, its
/// first ids then the mark.
fn id_words(ids: &[String]) -> String {
    if ids.len() > vike_errors::MAX_LIST_ITEMS {
        let kept = ids[..vike_errors::MAX_LIST_ITEMS].join(", ");
        return format!("{kept}, {}", vike_errors::LIST_MORE);
    }
    ids.join(", ")
}

#[test]
fn every_outcome_and_startup_line_renders_back_to_its_words() {
    let (mut lines, mut outcomes, mut counts_seen) =
        (HashSet::new(), HashSet::new(), HashSet::new());
    let mut outcomes_of = Vec::new();
    for text in TEXTS {
        outcomes_of
            .push((NoteCoreJournalOutcome::Fresh { why: text.into() }, format!("fresh ({text})")));
        outcomes_of.push((
            NoteCoreJournalOutcome::SnapOnly { why: text.into() },
            format!("snap-only ({text})"),
        ));
        for cause in CAUSES {
            let token = cause.as_str();
            outcomes_of.push((
                NoteCoreJournalOutcome::BrokenMoved { cause: token, path: text.into() },
                format!("BROKEN ({token}), nothing restored, moved aside to {text}"),
            ));
        }
    }
    outcomes_of.push((NoteCoreJournalOutcome::Full, "full".to_string()));
    for cause in CAUSES {
        let token = cause.as_str();
        for refolded in [true, false] {
            let note = if refolded {
                NoteCoreJournalOutcome::TornRefolded { cause: token }
            } else {
                NoteCoreJournalOutcome::TornSnapOnly { cause: token }
            };
            let how =
                if refolded { "readable prefix refolded" } else { "readable prefix, snap-only" };
            outcomes_of.push((note, format!("torn tail ({token}, {how})")));
        }
        outcomes_of.push((
            NoteCoreJournalOutcome::BrokenNotMoved { cause: token },
            format!("BROKEN ({token}), nothing restored, the directory could NOT be moved aside"),
        ));
    }
    for (outcome, what) in &outcomes_of {
        pinned(outcome, what);
        outcomes.insert(outcome.id());
        for dir in TEXTS {
            let note =
                NoteCoreJournalRestore::Started { outcome: outcome.clone(), dir: dir.into() };
            pinned(&note, &format!("journal restore: {what} from {dir}"));
            lines.insert(note.id());
        }
    }
    let (outcome, what) = &outcomes_of[0];
    for (seq, n) in SEQUENCES.into_iter().zip(COUNTS) {
        for wakers in [0, 1, u64::MAX] {
            let (tail, engines, orders, arms, held) = (n, n, n, n, n);
            let counts = if wakers > 0 {
                NoteCoreJournalCounts::Wakers { seq, tail, wakers, engines, orders, arms, held }
            } else {
                NoteCoreJournalCounts::Plain { seq, tail, engines, orders, arms, held }
            };
            let skipped = if wakers > 0 {
                format!(" ({wakers} waker records skipped)")
            } else {
                String::new()
            };
            let words = format!(
                " (snap seq {seq}, tail {tail} records{skipped}, engines {engines}, resting orders {orders}, arms \
                 {arms}, held exits {held})"
            );
            pinned(&counts, &words);
            counts_seen.insert(counts.id());
            let dir = TEXTS[0];
            let note = NoteCoreJournalRestore::StartedCounted {
                outcome: outcome.clone(),
                dir: dir.into(),
                counts,
            };
            pinned(&note, &format!("journal restore: {what} from {dir}{words}"));
            lines.insert(note.id());
        }
    }
    assert_eq!(outcomes, NoteCoreJournalOutcomeId::ALL.into_iter().collect());
    assert_eq!(counts_seen, NoteCoreJournalCountsId::ALL.into_iter().collect());
    assert_eq!(lines.len(), 2);
}

#[test]
fn every_torn_and_broken_line_renders_back_to_its_words() {
    let (mut lines, mut evidence_seen, mut moved_seen) =
        (HashSet::new(), HashSet::new(), HashSet::new());
    for cause in CAUSES {
        for text in TEXTS {
            let evidences = [
                (NoteCoreJournalEvidence::Kept { path: text.into() }, text.to_string()),
                (
                    NoteCoreJournalEvidence::NotKept { error: text.into() },
                    format!("NOT kept ({text}) — the torn bytes stay only in the segment itself"),
                ),
            ];
            for (offset, seq) in COUNTS.into_iter().zip(SEQUENCES) {
                for (evidence, kept) in &evidences {
                    pinned(evidence, kept);
                    evidence_seen.insert(evidence.id());
                    for to in [Some(seq), None] {
                        let (segment, evidence) = (text.to_string(), evidence.clone());
                        let note = match to {
                            Some(seq) => NoteCoreJournalRestore::TailTorn {
                                seq,
                                offset,
                                segment,
                                cause: cause.note(),
                                evidence,
                            },
                            None => NoteCoreJournalRestore::TailTornNothing {
                                offset,
                                segment,
                                cause: cause.note(),
                                evidence,
                            },
                        };
                        let to = to.map_or_else(|| "nothing".to_string(), |n| format!("seq {n}"));
                        pinned(
                            &note,
                            &format!(
                                "JOURNAL TAIL TORN: restored to {to}; nothing at or after offset {} of {} could be \
                                 read ({}); evidence {kept}; the venue's first reconcile pass is the truth",
                                offset,
                                text,
                                cause.reading(),
                            ),
                        );
                        lines.insert(note.id());
                    }
                }
                let moves = [
                    (
                        NoteCoreJournalMoved::Moved { to: text.into(), dir: TEXTS[0].into() },
                        format!(
                            "moved aside to {}, and a fresh journal starts at {}",
                            text, TEXTS[0]
                        ),
                    ),
                    (
                        NoteCoreJournalMoved::NotMoved { error: text.into(), dir: TEXTS[0].into() },
                        format!(
                            "it could NOT be moved aside ({text}): every later read stops at the same frame — \
                             move {} by hand",
                            TEXTS[0]
                        ),
                    ),
                ];
                for (moved, words) in moves {
                    pinned(&moved, &words);
                    moved_seen.insert(moved.id());
                    for in_tail in [true, false] {
                        let (cause_note, segment, moved) =
                            (cause.note(), text.to_string(), moved.clone());
                        let note = if in_tail {
                            NoteCoreJournalRestore::Broken {
                                cause: cause_note,
                                offset,
                                segment,
                                moved,
                            }
                        } else {
                            NoteCoreJournalRestore::BrokenUnreached {
                                cause: cause_note,
                                offset,
                                segment,
                                moved,
                            }
                        };
                        pinned(
                            &note,
                            &format!(
                                "JOURNAL BROKEN: {} at offset {} of {}{} — nothing was restored from it; {}; the \
                                 ownership file still says who owns each order, and the venue's first reconcile \
                                 pass is the truth",
                                cause.reading(),
                                offset,
                                text,
                                if in_tail {
                                    ""
                                } else {
                                    ", with records written after it that no read can reach"
                                },
                                words,
                            ),
                        );
                        lines.insert(note.id());
                    }
                }
            }
        }
    }
    assert_eq!(evidence_seen, NoteCoreJournalEvidenceId::ALL.into_iter().collect());
    assert_eq!(moved_seen, NoteCoreJournalMovedId::ALL.into_iter().collect());
    assert_eq!(lines.len(), 4);
}

#[test]
fn every_lost_protection_line_renders_back_to_its_words() {
    let mut lines = HashSet::new();
    let uncounted = NoteCoreJournalRestore::ProtectionLostUncounted;
    pinned(
        &uncounted,
        "PROTECTION LOST: the journal holds no readable checkpoint, so the conditional arms and held exits it guarded \
         cannot even be counted — check every open position's protection by hand",
    );
    lines.insert(uncounted.id());
    for arms in COUNTS {
        // the old line's words, `held` held exits and the suffix that names them
        let lost = |held: usize, named: &str| {
            format!(
                "PROTECTION LOST: {arms} conditional arm(s) and {held} held exit(s) were not restored — the positions \
                 they guarded are unprotected{named}"
            )
        };
        let note = NoteCoreJournalRestore::ProtectionLost { arms, held: 0 };
        pinned(&note, &lost(0, ""));
        lines.insert(note.id());
        for ids in id_lists() {
            let note = NoteCoreJournalRestore::ProtectionLostHeld {
                arms,
                held: ids.len(),
                orders: vike_errors::List::texts(&ids),
            };
            let named = format!(
                "; the mount of each held exit hears a terminal reject: {}",
                id_words(&ids)
            );
            pinned(&note, &lost(ids.len(), &named));
            lines.insert(note.id());
            let note = NoteCoreJournalRestore::HeldOrdersLost {
                count: ids.len(),
                orders: vike_errors::List::texts(&ids),
            };
            pinned(
                &note,
                &format!(
                    "HELD ORDERS LOST: {} order(s) held for their release were not restored and will not be sent: {}",
                    ids.len(),
                    id_words(&ids)
                ),
            );
            lines.insert(note.id());
        }
    }
    assert_eq!(lines.len(), 4);
}

#[test]
fn every_journal_and_archive_line_renders_back_to_its_words() {
    let mut lines = HashSet::new();
    let mount = vike_model::MountId::new("maker_b");
    for text in TEXTS {
        for (path, id) in [(text, TEXTS[0]), (TEXTS[0], text)] {
            let note = NoteCoreJournalRestore::PredecessorRecorded {
                path: path.into(),
                journal_id: id.into(),
            };
            pinned(
                &note,
                &format!(
                    "journal restore: the journal moved aside to {} is the fresh journal's predecessor on the \
                     execution stream (`{id}`): its readable executions are still sent",
                    path
                ),
            );
            lines.insert(note.id());
            let note = NoteCoreJournalRestore::PredecessorNotRecorded {
                path: path.into(),
                journal_id: id.into(),
                error: text.into(),
            };
            pinned(
                &note,
                &format!(
                    "journal restore: the journal moved aside to {} could NOT be recorded as the fresh journal's \
                     predecessor on the execution stream (`{id}`, {text}): its executions the datahub has not \
                     acknowledged are not sent",
                    path
                ),
            );
            lines.insert(note.id());
        }
        let note =
            NoteCoreJournalRestore::StrategyFile { mount, path: text.into(), sha256: text.into() };
        pinned(
            &note,
            &format!(
                "journal restore: mount `{mount}` last ran strategy file {} (sha256 {})",
                text, text
            ),
        );
        lines.insert(note.id());
        let note = NoteCoreJournalRestore::SnapOnly { why: text.into() };
        pinned(&note, &format!("journal restore: snap-only because {text}"));
        lines.insert(note.id());
        let note = NoteCoreJournalRestore::ClosedArchiveUnreadable {
            dir: text.into(),
            error: text.into(),
        };
        pinned(
            &note,
            &format!(
                "journal restore: the closed-trade archive of {} cannot be read ({text}): the closed trades it held \
                 are not restored",
                text
            ),
        );
        lines.insert(note.id());
        for (before, after) in [(0, 2), (41, 812), (1, u64::MAX)] {
            let note = NoteCoreJournalRestore::RecordsMissing {
                first: before + 1,
                last: after - 1,
                dir: text.into(),
                before,
                after,
            };
            pinned(
                &note,
                &format!(
                    "journal restore: records {}..={} are missing from {} (the sequence jumps from {before} to \
                     {after}); the restore goes on without them",
                    before + 1,
                    after - 1,
                    text
                ),
            );
            lines.insert(note.id());
        }
    }
    for n in COUNTS {
        let note = NoteCoreJournalRestore::ContingencyLegsEnded { count: n };
        pinned(
            &note,
            &format!(
                "journal restore: {} contingency leg(s) of the checkpoint ended in its tail (filled, released or \
                 canceled) and were not re-armed",
                n
            ),
        );
        lines.insert(note.id());
        let note = NoteCoreJournalRestore::ClosedArchiveDropped { torn: n, duplicates: n };
        pinned(
            &note,
            &format!(
                "journal restore: the closed-trade archive held {} torn stretch(es) (a crash mid-append) and {} \
                 row(s) written again; both were dropped",
                n, n
            ),
        );
        lines.insert(note.id());
        let note = NoteCoreJournalRestore::ReportsRejournaled { count: n };
        pinned(
            &note,
            &format!(
                "journal restore: {} execution report(s) a crash cut off are journaled again",
                n
            ),
        );
        lines.insert(note.id());
    }
    for (found, archived) in SEQUENCES.into_iter().zip(SEQUENCES) {
        let note = NoteCoreJournalRestore::ClosedArchiveShort { found, archived, mount };
        pinned(
            &note,
            &format!(
                "journal restore: the closed-trade archive holds {found} of the {} closed trades of `{}` it should: \
                 its list resumes without the rest",
                archived, mount
            ),
        );
        lines.insert(note.id());
    }
    assert_eq!(lines.len(), 10);
}

#[test]
fn every_arm_walk_line_renders_back_to_its_words() {
    let mut lines = HashSet::new();
    let symbol = vike_marketdata::Symbol::new("BTCUSDT");
    for venue in [vike_model::Venue::Sim, vike_model::Venue::Binance] {
        for arm in ["cafef00da0", ""] {
            let head = format!("RESTORE ARM {arm} {venue} {symbol}");
            for text in TEXTS {
                let note = NoteCoreJournalRestore::ArmHole {
                    arm: arm.into(),
                    venue,
                    symbol,
                    hole: text.into(),
                };
                pinned(&note, &format!("{head}: {text}"));
                lines.insert(note.id());
                for unwalked in COUNTS {
                    let note = NoteCoreJournalRestore::ArmsNotWalked {
                        error: text.into(),
                        count: unwalked,
                    };
                    pinned(
                        &note,
                        &format!(
                            "RESTORE ARMS NOT WALKED: {text}: {unwalked} arm(s) restored as the journal left them"
                        ),
                    );
                    lines.insert(note.id());
                }
            }
            for (since, now_ms) in CLOCKS.into_iter().zip(CLOCKS.into_iter().rev()) {
                let arm = arm.to_string();
                for (opened, note) in [
                    (
                        "",
                        NoteCoreJournalRestore::ArmNotWalked {
                            arm: arm.clone(),
                            venue,
                            symbol,
                            since,
                            now: now_ms,
                        },
                    ),
                    (
                        " opened",
                        NoteCoreJournalRestore::ArmNotWalkedOpened {
                            arm: arm.clone(),
                            venue,
                            symbol,
                            since,
                            now: now_ms,
                        },
                    ),
                ] {
                    pinned(
                        &note,
                        &format!(
                            "{head} NOT WALKED: no stored bar{opened} from {since} to {now_ms}: restored as the \
                             journal left it"
                        ),
                    );
                    lines.insert(note.id());
                }
                for (was, fires) in FIGURES.into_iter().zip(FIGURES.into_iter().rev()) {
                    let at = since;
                    let note = NoteCoreJournalRestore::ArmCrossed {
                        arm: arm.clone(),
                        venue,
                        symbol,
                        at,
                        fires,
                        was,
                    };
                    pinned(
                        &note,
                        &format!(
                            "{head}: the stored bars CROSSED it in the bar opened at {at} (the backtest exits there): \
                             restored at {fires} (the journal's {was}) and it FIRES at the first live price, wherever \
                             that price is"
                        ),
                    );
                    lines.insert(note.id());
                    for bars in COUNTS {
                        let note = NoteCoreJournalRestore::ArmWalked {
                            arm: arm.clone(),
                            venue,
                            symbol,
                            bars,
                            since,
                            was,
                            fires,
                        };
                        pinned(
                            &note,
                            &format!(
                                "{head}: walked over {} stored bars from {since}: fires at {was} -> {fires}",
                                bars
                            ),
                        );
                        lines.insert(note.id());
                    }
                }
            }
        }
    }
    assert_eq!(lines.len(), 6);
}

#[test]
fn every_unverified_window_renders_back_to_its_words() {
    use vike_journal::JournalReportsUnverifiedCause as Cause;
    let (mut lines, mut stamps, mut chains) = (HashSet::new(), HashSet::new(), HashSet::new());
    let causes = [
        Cause::WatchdogTicks { count: 3 },
        Cause::OutsideBase { count: 1 },
        Cause::Unplaced { count: usize::MAX },
        Cause::MarketData { count: 0 },
        Cause::RefoldedNothing { why: "{not a hole}; and more".into() },
        Cause::MovedAsideBroken { cause: "check_mismatch" },
    ];
    for kept in 0..=causes.len() {
        let causes = &causes[..kept];
        let chain = NoteCoreJournalCauses::of(causes);
        let joined = causes.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ");
        pinned(&chain, &joined);
        chains.insert(chain.id());
        for (from, to) in
            [(Some(0), Some(i64::MAX)), (None, Some(-1)), (Some(i64::MIN), None), (None, None)]
        {
            let stamp = |at: Option<i64>| {
                at.map_or(NoteCoreJournalStamp::Unknown, |ms| NoteCoreJournalStamp::At { ms })
            };
            let words = |at: Option<i64>| at.map_or_else(|| "-".to_string(), |t| t.to_string());
            for at in [from, to] {
                pinned(&stamp(at), &words(at));
                stamps.insert(stamp(at).id());
            }
            for (first, last) in SEQUENCES.into_iter().zip(SEQUENCES.into_iter().rev()) {
                for id in TEXTS {
                    let head = format!(
                        "EXECUTION REPORTS UNVERIFIED: the executions of journal `{}` records {}..={} (journal time \
                         {}..{}) may be incomplete: {}",
                        id,
                        first,
                        last,
                        words(from),
                        words(to),
                        joined,
                    );
                    let note = NoteCoreJournalRestore::ReportsUnverified {
                        journal_id: id.into(),
                        first,
                        last,
                        from: stamp(from),
                        to: stamp(to),
                        causes: chain.clone(),
                    };
                    pinned(&note, &head);
                    lines.insert(note.id());
                    for ids in id_lists() {
                        let note = NoteCoreJournalRestore::ReportsUnverifiedOrders {
                            journal_id: id.into(),
                            first,
                            last,
                            from: stamp(from),
                            to: stamp(to),
                            causes: chain.clone(),
                            orders: vike_errors::List::texts(&ids),
                        };
                        pinned(&note, &format!("{head}; orders {}", id_words(&ids)));
                        lines.insert(note.id());
                    }
                }
            }
        }
    }
    assert_eq!(chains, NoteCoreJournalCausesId::ALL.into_iter().collect());
    assert_eq!(stamps, NoteCoreJournalStampId::ALL.into_iter().collect());
    assert_eq!(lines.len(), 2);
}

/// **A broken journal's ERROR log names EVERY id a note lists, past the `List`'s cap too**: an operator after a crash
/// needs each held order and held exit by id, as the old line named them. The ring note keeps the kit's capped list (its
/// `…`), the log line goes on with the whole list, its last id included; a list within the cap logs the note's words
/// alone, the old line byte for byte.
#[test]
fn a_broken_journals_log_names_every_id_past_the_lists_cap() {
    use super::super::{Report, RestoreOutcome, RestoreReport};
    use vike_errors::List;
    let ids: Vec<String> = (0..40).map(|n| format!("held-{n:02}")).collect();
    let few = &ids[..3];
    let mut report = Report::default();
    report.push_listed(
        NoteCoreJournalRestore::HeldOrdersLost { count: ids.len(), orders: List::texts(&ids) },
        NoteCoreJournalRestore::every_id(ids.iter()),
    );
    let within =
        NoteCoreJournalRestore::ProtectionLostHeld { arms: 1, held: 3, orders: List::texts(few) };
    report.push_listed(within.clone(), NoteCoreJournalRestore::every_id(few.iter()));
    let restore = RestoreReport {
        outcome: RestoreOutcome::Broken {
            cause: JournalCorruptCause::CheckMismatch,
            moved_to: None,
        },
        dir: Some("/var/lib/vike/journal".into()),
        report,
        ..RestoreReport::off()
    };

    let ((), said) = vike_log::capture::captured(|| restore.log_startup_line());
    let errors: Vec<&str> = said
        .iter()
        .filter(|e| e.level == tracing::Level::ERROR)
        .map(|e| e.message.as_str())
        .collect();
    let held = errors.iter().find(|l| l.starts_with("HELD ORDERS LOST")).expect("said at ERROR");
    assert!(held.ends_with("held-39"), "the last id ends the line: {held}");
    assert!(ids.iter().all(|id| held.contains(id.as_str())), "every id: {held}");
    let ring = restore.notes()[0].to_string();
    assert!(ring.ends_with(vike_errors::LIST_MORE) && !ring.contains("held-39"), "{ring}");
    assert!(held.starts_with(&ring), "the note's words, then every id: {held}");
    assert!(errors.contains(&within.to_string().as_str()), "within the cap, the words: {errors:?}");
}

/// The tests above between them pin every id of the catalog: a new note is pinned there first.
#[test]
fn the_tests_pin_every_journal_restore_id() {
    assert_eq!(NoteCoreJournalRestoreId::ALL.len(), 2 + 4 + 4 + 10 + 6 + 2);
}
