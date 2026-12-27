//! Every liveness note renders back to its words.

use super::*;

/// Every `NoteCoreLiveness` variant and its sub-notes (`NoteCoreVenueResumed`, `RefusalCoreVenueResume`,
/// `NoteCoreFault`) render back to the words `cold/liveness.rs` wrote, at every edge value.
#[test]
fn every_liveness_note_renders_back_to_its_words() {
    let mut built = BTreeSet::new();
    let mut resumed_ids = BTreeSet::new();
    let mut refused_ids = BTreeSet::new();
    let mut fault_ids = BTreeSet::new();
    for halted in [false, true] {
        let note = if halted {
            NoteCoreLiveness::DeadmanTrippedHalted
        } else {
            NoteCoreLiveness::DeadmanTripped
        };
        let old = format!(
            "dead-man's switch TRIPPED: cancelled every order that can open; reduce-only orders stay{}",
            if halted { " + HALT engaged" } else { "" }
        );
        renders!(note, old, built);
        for symbol in symbols() {
            let trips = [format!("okx/{symbol} [Trades]"), format!("bybit/{symbol} [Quotes]")];
            for n in 1..=trips.len() {
                let links = trips[..n].join(", ");
                let note = if halted {
                    NoteCoreLiveness::LinkDeadmanTrippedHalted { links: List::texts(&trips[..n]) }
                } else {
                    NoteCoreLiveness::LinkDeadmanTripped { links: List::texts(&trips[..n]) }
                };
                let old = format!(
                    "link dead-man TRIPPED on {links}: cancelled that venue's orders that can open; its \
                     reduce-only orders stay{}",
                    if halted {
                        " + that VENUE halted (re-arms when its link is Live again)"
                    } else {
                        ""
                    }
                );
                renders!(note, old, built);
            }
        }
    }
    for venue in [Venue::Okx, Venue::Bybit] {
        renders!(
            NoteCoreLiveness::LinkDeadmanRearmed { venue },
            format!("link dead-man RE-ARMED {venue}: its links are Live again"),
            built
        );
        renders!(
            NoteCoreLiveness::ResumeLeftHalted { venue },
            format!(
                "RESUME LEFT {venue} HALTED: its link is still down (use trade venue resume {venue} --force)"
            ),
            built
        );
        // `try_resume_venue`'s verdicts, said inside the operator's line.
        for resumed in COUNTS {
            for lifted in lists() {
                for down in lists() {
                    for (recorded, restarted) in
                        [(true, false), (false, false), (true, true), (false, true)]
                    {
                        let said = match (recorded, restarted) {
                            (true, false) => NoteCoreVenueResumed::Restored { resumed },
                            (false, false) => NoteCoreVenueResumed::Unrecorded {
                                resumed,
                                lifted: List::texts(&lifted),
                            },
                            (true, true) => NoteCoreVenueResumed::Forced {
                                resumed,
                                down_count: down.len(),
                                down: List::texts(&down),
                            },
                            (false, true) => NoteCoreVenueResumed::UnrecordedForced {
                                resumed,
                                lifted: List::texts(&lifted),
                                down_count: down.len(),
                                down: List::texts(&down),
                            },
                        };
                        let words = format!(
                            "{resumed} engine(s) back to the state they held before the halt{}{}",
                            if recorded {
                                String::new()
                            } else {
                                format!(
                                    " (no recorded prior: taken from the node's state; lifted EVERY halted engine of \
                                     the venue, an account halted on its own with `trade account halt` included: {})",
                                    lifted.join(", ")
                                )
                            },
                            if restarted {
                                format!(
                                    "; FORCED with {} link(s) down ({}), their windows start over and a link that \
                                     stays down trips again after the grace",
                                    down.len(),
                                    down.join(", ")
                                )
                            } else {
                                String::new()
                            }
                        );
                        renders!(said, words, resumed_ids);
                        renders!(
                            NoteCoreLiveness::VenueResumed { venue, said },
                            format!("operator RESUMED {venue}: {words}"),
                            built
                        );
                    }
                }
            }
        }
        let mut refusals = vec![
            (
                RefusalCoreVenueResume::Faulted,
                "the core has faulted (the panic safe state): only an operator `resume` \
                 loosens that"
                    .to_string(),
            ),
            (
                RefusalCoreVenueResume::NotArmed { venue },
                format!(
                    "the link dead-man is not armed on this core, so it holds no halt of {venue}'s to \
                     release (`resume` is the node-wide verb)"
                ),
            ),
            (
                RefusalCoreVenueResume::NoEngine { venue },
                format!("this core runs no engine for {venue}"),
            ),
            (
                RefusalCoreVenueResume::NodeHalt { venue },
                format!(
                    "the link dead-man holds no halt of {venue} and the node is Halted: that is a \
                     node-wide halt, and `resume` lifts it"
                ),
            ),
            (
                RefusalCoreVenueResume::NothingHalted { venue },
                format!("no engine of {venue} is Halted: there is nothing to resume"),
            ),
        ];
        for down in lists() {
            refusals.push((
                RefusalCoreVenueResume::LinkDown { venue, down: List::texts(&down) },
                format!(
                    "{venue}'s link is still down ({}) and the venue stays halted; send the override to \
                     resume it anyway, or wait for the link",
                    down.join(", ")
                ),
            ));
        }
        for (why, words) in refusals {
            renders!(why, words, refused_ids);
            renders!(
                NoteCoreLiveness::VenueResumeRefused { venue, why },
                format!("venue resume {venue} REFUSED: {words}"),
                built
            );
        }
    }
    // `set_trading_state`'s refusal on a faulted core, the fault with each of its flags.
    for cause in [
        FaultCore::HandlerPanic { panic: String::new() },
        FaultCore::HandlerPanic { panic: "ЖЁЛТЫЙ (boom)".to_string() },
        FaultCore::PublishPanic,
        FaultCore::TeardownPanic,
    ] {
        for (sweep, snapshot) in [(false, false), (true, false), (false, true), (true, true)] {
            let fault_said = NoteCoreFault::of(&Fault {
                cause: cause.clone(),
                sweep_panicked: sweep,
                snapshot_lost: snapshot,
            });
            let fault = fault_words(&cause, sweep, snapshot);
            renders!(fault_said, fault, fault_ids);
            for st in STATES {
                renders!(
                    NoteCoreLiveness::NodeStateRefusedFence {
                        state: AsDebug(st),
                        fault: fault_said.clone()
                    },
                    format!(
                        "node-wide {st:?} REFUSED for now: the journal fence halted the node ({fault}), which trades \
                         again after a restart, or by itself once a stall's writer has caught up; the word is kept: \
                         a clean restart or a stall's lift comes back in what each account held before the halt, at \
                         least {st:?} (a crash comes back halted)"
                    ),
                    built
                );
                renders!(
                    NoteCoreLiveness::NodeStateRefusedFault {
                        state: AsDebug(st),
                        fault: fault_said.clone()
                    },
                    format!(
                        "node-wide {st:?} REFUSED: the core faulted ({fault}) and never trades again until the \
                         tradehub restarts"
                    ),
                    built
                );
            }
        }
    }
    for st in STATES {
        for reopened in [
            vec!["okx (Halted)".to_string()],
            vec!["okx (Reducing)".to_string(), "bybit#ALT (Halted)".to_string()],
        ] {
            renders!(
                NoteCoreLiveness::NodeReopened {
                    state: AsDebug(st),
                    count: reopened.len(),
                    accounts: List::texts(&reopened)
                },
                format!(
                    "node-wide {st:?} REOPENED {} account(s) that had their own stricter state: {}",
                    reopened.len(),
                    reopened.join(", ")
                ),
                built
            );
        }
        for route_key in routes() {
            for remembered in [true, false] {
                let (account, state) = (route_key, AsDebug(st));
                let note = if remembered {
                    NoteCoreLiveness::AccountStateSkippedRemembered { account, state }
                } else {
                    NoteCoreLiveness::AccountStateSkippedDropped { account, state }
                };
                let said = format!(
                    "account {route_key} stays Halted: the link dead-man holds its venue (use \
                     trade venue resume); {st:?} {}",
                    if remembered {
                        "is remembered for when the venue is released"
                    } else {
                        "is dropped"
                    }
                );
                renders!(note, format!("SetAccountTradingState SKIPPED: {said}"), built);
            }
            renders!(
                NoteCoreLiveness::AccountStateSet { account: route_key, state: AsDebug(st) },
                format!("account {route_key} trading state -> {st:?}"),
                built
            );
            for floor in STATES {
                let target = floor;
                let said = format!(
                    "account {route_key} asked {st:?} but the node holds {floor:?} (a latch, a node-wide \
                     halt or reduce, a fault, a kept-up twin's hold, or engines that all came up halted or \
                     reducing after a restart): it is {target:?}, and only a node-wide resume clears that"
                );
                renders!(
                    NoteCoreLiveness::AccountStateClamped {
                        account: route_key,
                        asked: AsDebug(st),
                        floor: AsDebug(floor)
                    },
                    format!("SetAccountTradingState CLAMPED: {said}"),
                    built
                );
                let now_state = st;
                renders!(
                    NoteCoreLiveness::AccountHoldReleased {
                        account: route_key,
                        from: AsDebug(now_state),
                        to: AsDebug(floor)
                    },
                    format!("account {route_key} hold RELEASED: {now_state:?} -> {:?}", floor),
                    built
                );
            }
        }
    }
    for route_key in routes() {
        renders!(
            NoteCoreLiveness::AccountHeld { account: route_key },
            format!(
                "account {route_key} HELD closing-only: a node-wide state cannot loosen it until the \
                 hold is released"
            ),
            built
        );
        for why in ["the account is STOPPED (not running)", "no engine for that route key"] {
            let note = if why.starts_with("the account") {
                NoteCoreLiveness::AccountStateRefusedStopped { account: route_key }
            } else {
                NoteCoreLiveness::AccountStateRefusedUnknown { account: route_key }
            };
            renders!(note, format!("SetAccountTradingState REFUSED: {route_key}: {why}"), built);
        }
    }
    let every: BTreeSet<&'static str> =
        NoteCoreLivenessId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every liveness id is built");
    assert_eq!(every.len(), 19, "the liveness family's 19 ids");
    let every: BTreeSet<&'static str> =
        NoteCoreVenueResumedId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(resumed_ids, every, "every venue-resumed id is built");
    assert_eq!(every.len(), 4);
    let every: BTreeSet<&'static str> =
        RefusalCoreVenueResumeId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(refused_ids, every, "every venue-resume refusal id is built");
    assert_eq!(every.len(), 6);
    let every: BTreeSet<&'static str> = NoteCoreFaultId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(fault_ids, every, "every fault id is built");
    assert_eq!(every.len(), 4);
}
