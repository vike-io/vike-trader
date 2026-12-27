//! Every account note renders back to its words, and a fault with its flags publishes a code that says its words.

use super::*;

/// Every `NoteCoreAccount` variant renders back to the words `account_change.rs` wrote.
#[test]
fn every_account_note_renders_back_to_its_words() {
    let mut built = BTreeSet::new();
    renders!(
        NoteCoreAccount::AddRefusedNoDoor,
        "ACCOUNT ADD refused: this core was built without an engine door",
        built
    );
    renders!(
        NoteCoreAccount::AddRefusedParcel,
        "ACCOUNT ADD refused: the parcel is not an engine of this core's client type",
        built
    );
    for key in TEXTS {
        renders!(
            NoteCoreAccount::StopIgnored { account: key.to_string() },
            format!("ACCOUNT STOP ignored: `{key}` is not running"),
            built
        );
    }
    for route_key in routes() {
        for position in COUNTS {
            for reason in TEXTS {
                renders!(
                    NoteCoreAccount::Stopped {
                        account: route_key,
                        engine: position,
                        reason: reason.to_string()
                    },
                    format!("ACCOUNT STOPPED: `{route_key}` (engine {position}) — {}", reason),
                    built
                );
            }
        }
        renders!(
            NoteCoreAccount::DetachIgnored { account: route_key },
            format!("ACCOUNT DETACH ignored: `{route_key}` was not stopped"),
            built
        );
        renders!(
            NoteCoreAccount::AddRefusedRunning { account: route_key },
            format!("ACCOUNT ADD refused: `{route_key}` already runs"),
            built
        );
        for position in COUNTS {
            renders!(
                NoteCoreAccount::Detached { account: route_key, engine: position },
                format!("ACCOUNT DETACHED: `{route_key}` (engine {position})"),
                built
            );
            let dropped = position;
            renders!(
                NoteCoreAccount::StoppedReconcileDropped { account: route_key, dropped },
                format!(
                    "ACCOUNT STOPPED: `{route_key}` — {} held reconcile divergence(s) dropped",
                    dropped
                ),
                built
            );
            for rebound in COUNTS {
                let index = position;
                renders!(
                    NoteCoreAccount::Started { account: route_key, engine: index, mounts: rebound },
                    format!(
                        "ACCOUNT STARTED: `{route_key}` (engine {index}, {} mount(s) follow it)",
                        rebound
                    ),
                    built
                );
            }
        }
    }
    let every: BTreeSet<&'static str> = NoteCoreAccountId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
    assert_eq!(every.len(), 9, "the account family's 9 ids");
}

/// **A halted core publishes its fault as a code, whatever failed after it** (protocol 6: the wire carries the code
/// alone): every cause with each flag the cancel-all sweep or the halt's journaling sets (`cold/watchdog_orders.rs`) has an
/// `error`, which says the very words the fault's `Display` writes. Without it a core whose sweep panicked read "no
/// fault" on every screen.
#[test]
fn a_fault_with_its_flags_publishes_a_code_that_says_its_words() {
    for cause in [
        FaultCore::HandlerPanic { panic: "boom".to_string() },
        FaultCore::PublishPanic,
        FaultCore::TeardownPanic,
    ] {
        for (sweep, snapshot) in [(false, false), (true, false), (false, true), (true, true)] {
            let fault =
                Fault { cause: cause.clone(), sweep_panicked: sweep, snapshot_lost: snapshot };
            let error = fault.error().unwrap_or_else(|| panic!("{fault} publishes no code"));
            assert_eq!(
                said(Some(&error.code()), "<not in the table>"),
                fault_words(&cause, sweep, snapshot),
                "sweep={sweep} snapshot={snapshot}"
            );
        }
    }
}
