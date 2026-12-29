//! Every mount note and refusal renders back to its words, and a refusal's mounted list reads as the old debug list.

use super::*;

/// The words `assemble.rs`'s account resolution refused with, at their reference spellings (`mounted` the old
/// `{mounted:?}`, `choices` the old backticked join): `RefusalCoreMount`'s three engine variants, built for `venue`.
fn engine_refusals(venue: Venue, items: &[&str]) -> Vec<(RefusalCoreMount, String)> {
    let mounted_debug = format!("{:?}", items.iter().map(|s| (*s).to_string()).collect::<Vec<_>>());
    let mounted = List::texts(items);
    let choices_words = items.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ");
    let choices = List::texts(items.iter().map(|s| format!("`{s}`")));
    let mut out = Vec::new();
    for carriers in COUNTS {
        out.push((
            RefusalCoreMount::VenueAmbiguous {
                venue,
                carriers,
                mounted: mounted.clone(),
                choices: choices.clone(),
            },
            format!(
                "names venue `{venue}` and no account, and this core runs {carriers} \
                 engines of it (mounted: {mounted_debug}). Which one it meant cannot be \
                 inferred: the default account's route key IS the bare venue, so an \
                 account-less mount would resolve to it and look correct. Name the account \
                 on the mount (`account = \"<one of>\"`), choosing from {choices_words}: a \
                 label addresses the labelled account armed from an ACTIVE {venue} account \
                 row carrying it (`vike-trader account ls` lists them), and `DEFAULT` \
                 addresses the unlabelled account this venue already had (its route key \
                 is the bare `{venue}`); the mounted keys above are the spellings this \
                 core answers to"
            ),
        ));
    }
    out.push((
        RefusalCoreMount::NoVenueEngine { venue, mounted: mounted.clone() },
        format!(
            "names venue `{venue}`, and this core runs no engine for it (mounted: \
             {mounted_debug}). It must NOT fall through to ENGINE ZERO — on a live daemon that \
             is whichever venue was mounted first, so every order this strategy places \
             would be signed and sent on a book its author did not choose. That is the \
             same failure the account arm refuses, wearing a venue instead of a label. \
             Mount `{venue}` on this core, or drop the mount"
        ),
    ));
    for key in routes() {
        let label = AccountLabel::parse("ALT").expect("a label");
        out.push((
            RefusalCoreMount::NoAccountEngine { label, venue, key, mounted: mounted.clone() },
            format!(
                "names account `{label}` of venue `{venue}`, and this core runs no engine with \
                 route key `{key}` (mounted: {mounted_debug}). It must NOT fall through to that \
                 venue's default account — a strategy executing on an account its author did \
                 not choose is silent and unrecoverable. Arm the account (an ACTIVE {venue} \
                 account row labelled {label}: `vike-trader account add --venue {venue} \
                 --tier <tier> --label {label}`, or `vike-trader account activate --id \
                 N` on the row `vike-trader account ls` lists, plus its `__{label}` \
                 credential keys), or drop `account` from the mount"
            ),
        ));
    }
    out
}

/// Every `RefusalCoreMount` variant renders back to the words its door wrote, and every `NoteCoreMount` too (the
/// refusal said inside `NoteCoreMount::Refused`'s line), at every edge value.
#[test]
fn every_mount_note_and_refusal_renders_back_to_its_words() {
    let mut refusals = BTreeSet::new();
    let mut built = BTreeSet::new();
    let mut every_reason: Vec<(RefusalCoreMount, String)> = Vec::new();
    for venue in [Venue::Okx, Venue::Bybit] {
        for items in lists() {
            every_reason.extend(engine_refusals(venue, &items));
        }
    }
    every_reason.push((
        RefusalCoreMount::NoFactory,
        "— no strategy factory is configured on this core \
         (runtime mounts are disabled on this binary)"
            .to_string(),
    ));
    for text in TEXTS {
        let e = text;
        every_reason.push((RefusalCoreMount::Factory { why: e.to_string() }, format!("— {e}")));
        every_reason.push((
            RefusalCoreMount::FactoryPanicked { panic: text.to_string() },
            format!("— strategy factory panicked: {}", text),
        ));
        every_reason.push((
            RefusalCoreMount::InputsPanicked { panic: text.to_string() },
            format!("— its `Strategy::inputs` panicked: {}", text),
        ));
        let missing = [format!("`{text}`: not served"), "`b`: no lane".to_string()];
        every_reason.push((
            RefusalCoreMount::InputsMissing { missing: missing.join("; ") },
            format!(
                "reads an input the datahub does not serve ({}): a live mount reads every input its strategy \
                 declares, as a backtest does, so it is not mounted (decision 0271). Fill it (`vike-trader data \
                 history fetch …` for a venue's series; Studio → Data → Import CSV, or `vike-trader data history import \
                 csv-bars …`, for a user's lane) and mount again",
                missing.join("; ")
            ),
        ));
        let why = text;
        every_reason.push((
            RefusalCoreMount::LegRespelled { why: why.to_string() },
            format!("a symbol the strategy declares: {why}"),
        ));
        let leg_refusal = RefusalCoreMountLeg::BookRefused { why: why.to_string() };
        every_reason.push((
            RefusalCoreMount::LegName { refusal: leg_refusal },
            format!("a symbol the strategy declares: {why}"),
        ));
        let count = RefusalCoreCountBarMount::Leg {
            leg: text.to_string(),
            symbol: "ETHUSDT".to_string(),
            interval: "100t".to_string(),
        };
        let words = count.to_string();
        every_reason.push((RefusalCoreMount::CountBars { refusal: count }, words));
        for (leg, symbol) in [(text, "ETHUSDT"), ("BTC@okx/ALT", text)] {
            for venue in [Venue::Okx, Venue::Bybit] {
                for (reason, reason_words) in
                    engine_refusals(venue, &["okx", "bybit#ALT"]).into_iter().take(2)
                {
                    every_reason.push((
                        RefusalCoreMount::LegAccount {
                            leg: leg.to_string(),
                            venue,
                            symbol: symbol.to_string(),
                            reason: Box::new(reason),
                        },
                        format!(
                            "— its leg `{}` {reason_words} (a leg names its account as `{}@{venue}/<LABEL>`)",
                            leg, symbol
                        ),
                    ));
                }
                every_reason.push((
                    RefusalCoreMount::LegOwnAccount {
                        leg: leg.to_string(),
                        symbol: symbol.to_string(),
                    },
                    format!(
                        "— its leg `{}` names the mount's own account: a leg there is named by its \
                         symbol alone (`{}`)",
                        leg, symbol
                    ),
                ));
                let mount_venue = Venue::Binance;
                every_reason.push((
                    RefusalCoreMount::LegNamedLikeOwn {
                        leg: leg.to_string(),
                        venue,
                        mount_venue,
                        symbol: symbol.to_string(),
                    },
                    format!(
                        "— its leg `{}` on `{venue}` is named like the mount's own instrument on \
                         `{mount_venue}`, so its orders and reads would resolve to the mount's own book: name \
                         the leg by its account, `{}@{venue}/<LABEL>` (or `{}@{venue}` where `{venue}` runs \
                         one account)",
                        leg, symbol, symbol
                    ),
                ));
            }
        }
    }
    for (symbol, account) in symbols().into_iter().zip(routes().into_iter().cycle()) {
        every_reason.push((
            RefusalCoreMount::SymbolNotAdmitted { symbol, account },
            format!(
                "trades `{symbol}`, which account `{account}` does not trade: its engine was started on another \
                 symbol and no admission added `{symbol}` (decision 0173), so every order of this strategy would be \
                 denied `symbol-not-admitted`. Nothing was mounted and the strategy did not start: mount it on a \
                 symbol the account trades, or admit `{symbol}` into `{account}` first (an order on it through the \
                 node's control door admits it) and mount again"
            ),
        ));
    }
    for items in lists() {
        let names: Vec<String> = items.iter().map(|n| format!("`{n}`")).collect();
        every_reason.push((
            RefusalCoreMount::NoInputOpener { names: List::texts(&names) },
            format!(
                "reads the input {} (`Strategy::inputs`), and this core reads no input (it was handed no \
                 `CoreConfig::input_opener`; a tradehub reads them from the datahub, on its paper arm and its \
                 live one), so it would read nothing where its backtest read one (decision 0271). Mount it on \
                 a tradehub, or mount a strategy that reads no input",
                names.join(", ")
            ),
        ));
    }
    for mid in TEXTS {
        for symbol in symbols() {
            every_reason.push((
                RefusalCoreMount::ShareParked { parked: vike_model::MountId::new(mid), symbol },
                format!(
                    "— the stopped strategy `{mid}` keeps a share of `{symbol}` here: close it, or mount \
                     `{mid}` again to take it back"
                ),
            ));
        }
    }
    for (reason, words) in &every_reason {
        renders!(reason, words, refusals);
        for mid in TEXTS {
            let note = NoteCoreMount::Refused { mount: mid.to_string(), reason: reason.clone() };
            renders!(note, format!("MOUNT REFUSED: `{mid}` {words}"), built);
        }
    }
    let every: BTreeSet<&'static str> =
        RefusalCoreMountId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(refusals, every, "every refusal id is built");
    assert_eq!(every.len(), 17, "the mount refusal's 17 ids");

    // The rest of `NoteCoreMount`, the door lines.
    built.extend(mount_door_lines());
    let every: BTreeSet<&'static str> = NoteCoreMountId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every mount note id is built");
    assert_eq!(every.len(), 23, "the mount family's 23 ids");
}

/// `NoteCoreMount`'s lines but `Refused`, each against the `format!` its door wrote; the ids it built.
fn mount_door_lines() -> BTreeSet<&'static str> {
    let mut built = BTreeSet::new();
    let note = NoteCoreMount::RefusedParcel;
    renders!(
        note,
        "MOUNT REFUSED: the deactivated mounts arrived as a parcel of another type",
        built
    );
    let note = NoteCoreMount::UnmountRefusedEmpty;
    renders!(note, "UNMOUNT REFUSED: empty mount id", built);
    for mid in TEXTS {
        let mount = mid.to_string();
        let live = vike_model::MountId::new(mid);
        // the runtime door's words, which the parcel door now says too (its one deliberate change)
        renders!(
            NoteCoreMount::RefusedDuplicate { mount: live },
            format!(
                "MOUNT REFUSED: duplicate strategy-mount id `{mid}` — a mount with this identity \
                 is already live (give the new mount a distinct controller_id)"
            ),
            built
        );
        for key in routes() {
            renders!(
                NoteCoreMount::WaitsForAccount { mount: mount.clone(), account: key },
                format!(
                    "MOUNT `{mid}` waits for its account `{key}`, which does not run: it \
                     mounts when the account starts"
                ),
                built
            );
        }
        for venue in [Venue::Okx, Venue::Bybit] {
            for symbol in symbols() {
                for interval in ["1m", "", "100t"] {
                    let spec = (venue, symbol, interval);
                    renders!(
                        NoteCoreMount::Mounted {
                            mount: live,
                            venue,
                            symbol,
                            interval: interval.to_string(),
                        },
                        format!("MOUNTED strategy `{mid}` ({}/{} @ {})", spec.0, spec.1, spec.2),
                        built
                    );
                    let said = format!("{}/{} @ {}", venue, symbol, interval);
                    renders!(
                        NoteCoreMount::MountedDeactivated {
                            mount: live,
                            venue,
                            symbol,
                            interval: interval.to_string(),
                        },
                        format!(
                            "MOUNTED strategy `{mid}` ({said}): the start deactivated it (its account's venue \
                             was not connected, or its strategy file was still building), and it runs now"
                        ),
                        built
                    );
                }
            }
            for items in lists() {
                renders!(
                    NoteCoreMount::LegsUntraded { mount: live, legs: List::texts(&items), venue },
                    format!(
                        "MOUNT `{mid}`: it also trades {}, which its engine on {} does not trade: undeclared, \
                         so its orders there are refused",
                        items.join(", "),
                        venue
                    ),
                    built
                );
            }
        }
        for panic in TEXTS {
            renders!(
                NoteCoreMount::LegsPanicked { mount: live, panic: panic.to_string() },
                format!(
                    "MOUNT `{mid}`: the strategy's symbol declaration panicked ({}): it trades its own \
                     symbol alone",
                    panic
                ),
                built
            );
        }
        for held in COUNTS {
            renders!(
                NoteCoreMount::OwnersBound { mount: live, held },
                format!(
                    "ORDER OWNERS BOUND: mount `{mid}` took back {held} resting order(s) from before \
                     the restart"
                ),
                built
            );
            let canceled = held;
            let want = mid;
            renders!(
                NoteCoreMount::Unmounted { mount: live, canceled },
                format!("UNMOUNTED strategy `{want}` — canceled {canceled} attributed order(s)"),
                built
            );
            let rows = held;
            renders!(
                NoteCoreMount::SharesParked { mount: live, rows },
                format!(
                    "SHARES PARKED: the stopped strategy `{want}` keeps {rows} non-zero position row(s) under \
                     its id; the operator may close them by hand, and a mount of `{want}` takes them back"
                ),
                built
            );
            renders!(
                NoteCoreMount::UnmountClosing { mount: live, canceled },
                format!(
                    "UNMOUNT AND CLOSE: strategy `{want}` is stopped, {canceled} attributed order(s) canceled, \
                     and the core closes its position; it is unmounted once flat"
                ),
                built
            );
        }
        let want = mid;
        renders!(
            NoteCoreMount::UnmountRefusedClosing { mount: live },
            format!(
                "UNMOUNT REFUSED: strategy `{want}` is closing its position already and is unmounted once flat \
                 (an unmount without `--close` ends the close and keeps the rest)"
            ),
            built
        );
        renders!(
            NoteCoreMount::ResumeRefusedClosing { mount: live },
            format!(
                "MOUNT RESUME REFUSED: mount `{want}` is closing its position for its unmount (an unmount \
                 without `--close` ends the close and keeps the rest; mount it again to run it)"
            ),
            built
        );
        for symbol in symbols() {
            for size in [1.5, -0.0, 1e300] {
                let venue = Venue::Okx;
                renders!(
                    NoteCoreMount::UnmountCloseStalled { mount: live, venue, symbol, size },
                    format!(
                        "UNMOUNT CLOSE STALLED: strategy `{want}` still holds {size} of {venue}/{symbol}, no \
                         close of it is in flight and the account's book shows nothing there to reduce, so \
                         nothing is sent. It is offered again when the book shows room; an unmount without \
                         `--close` keeps the rest"
                    ),
                    built
                );
            }
        }
        renders!(
            NoteCoreMount::UnmountRefusedNoMount { mount: mount.clone() },
            format!("UNMOUNT REFUSED: no live strategy mount with id `{want}`"),
            built
        );
        renders!(
            NoteCoreMount::ResumeRefusedNoMount { mount: mount.clone() },
            format!("MOUNT RESUME REFUSED: no live strategy mount with id `{want}`"),
            built
        );
        renders!(
            NoteCoreMount::ResumeRefusedNotStopped { mount: live },
            format!("MOUNT RESUME REFUSED: mount `{want}` is not stopped"),
            built
        );
        for slot in COUNTS {
            renders!(
                NoteCoreMount::Resumed { slot, mount: live },
                format!("MOUNT RESUMED: mount {slot} (`{want}`) by the operator{}", ""),
                built
            );
            for st in STATES {
                for cause in [
                    None,
                    Some(TradingStatusCause::Operator),
                    Some(TradingStatusCause::LinkDeadman),
                ] {
                    let state = st.word();
                    let said = format!(" at {} {:?}", state, cause);
                    renders!(
                        NoteCoreMount::ResumedAt {
                            slot,
                            mount: live,
                            state,
                            cause: AsDebug(cause)
                        },
                        format!("MOUNT RESUMED: mount {slot} (`{want}`) by the operator{said}"),
                        built
                    );
                    let id = mid;
                    renders!(
                        NoteCoreMount::PolicyStopped {
                            slot,
                            mount: live,
                            state,
                            cause: AsDebug(cause)
                        },
                        format!(
                            "MOUNT STOPPED: mount {slot} (`{id}`) by its not-active policy `stop` ({} {:?}); its \
                             position and its reduce-only orders stay, and `vike-trader trade strategy resume {id}` \
                             runs it again",
                            state, cause
                        ),
                        built
                    );
                    for symbol in symbols() {
                        for (orders, arms) in [(0, usize::MAX), (usize::MAX, 0), (1, 1)] {
                            let venue = Venue::Okx;
                            renders!(
                                NoteCoreMount::PolicyCancelledOpening {
                                    slot,
                                    venue,
                                    symbol,
                                    state,
                                    cause: AsDebug(cause),
                                    orders,
                                    arms,
                                },
                                format!(
                                    "MOUNT NOT-ACTIVE POLICY: mount {slot} ({venue}/{symbol}) {} ({:?}): {} opening \
                                     order(s) cancelled and {} opening conditional(s) disarmed, its reduce-only stops \
                                     and exits kept",
                                    state, cause, orders, arms
                                ),
                                built
                            );
                        }
                    }
                }
            }
        }
    }
    built
}

/// A mount's `mounted` list reads as the route keys' `Debug` list in brackets, the old `{mounted:?}`: the real
/// resolution's refusal, at a venue it runs several engines of and one it runs none of.
#[test]
fn a_refusals_mounted_list_reads_as_the_old_debug_list() {
    use super::assemble::MountedKey;
    use super::mount_engine_resolution;
    let key = |w: &str| AccountRef::from_word(w).expect("a key");
    let mounted = [
        MountedKey { key: key("binance"), stand_in: false, placeholder: false },
        MountedKey { key: key("binance#ALT"), stand_in: false, placeholder: false },
        MountedKey { key: key("okx"), stand_in: true, placeholder: false },
    ];
    let debug = format!("{mounted:?}");
    for venue in ["binance", "bybit"] {
        let refusal = mount_engine_resolution(&mounted, venue, None).expect_err("refused");
        assert!(
            refusal.to_string().contains(&format!("(mounted: {debug})")),
            "{refusal:?} names the mounted keys as {debug}"
        );
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()));
    }
}
