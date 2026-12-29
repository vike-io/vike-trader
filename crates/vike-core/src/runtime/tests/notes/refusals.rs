//! **Every order refusal the core types renders back to its words** (decision 0319): the four shapes of an unheld
//! cancel, the two unanswered-command advisories and the trading status's account refusals, whose `error` the strategy
//! drain builds directly (`DrainRefusal::status`, Q2 of 2026-12-11), each against the words its `format!`
//! or its constant wrote before, byte for byte.

use super::refusals::{
    DrainRefusal, RefusalCoreDrain, RefusalCoreDrainId, RefusalCoreOrder, RefusalCoreOrderId,
    RefusalCoreOrphanDrop, RefusalCoreOrphanDropId,
};
use vike_model::RefusalOrderDenial;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_utility::errors::FailureOutcome;

/// Accounts a refusal names: a venue's default account and a named one.
fn accounts() -> [AccountRef; 2] {
    let named = AccountLabel::parse("ALT").expect("a legal label");
    [
        AccountRef { venue: vike_model::Venue::Bybit, label: AccountLabel::Default },
        AccountRef { venue: vike_model::Venue::Ibkr, label: named },
    ]
}

/// `refusal`'s error renders back to exactly its words.
fn renders(refusal: &RefusalCoreOrder) {
    let checked = refusal.checked_error();
    assert!(checked.is_some(), "{refusal:?} does not render back to {:?}", refusal.to_string());
    assert_eq!(Some(refusal.error_code()), checked);
}

/// An unheld cancel's four refusals, each in the words `unheld_cancel_reason` wrote before.
#[test]
fn every_unheld_cancel_renders_back_to_its_words() {
    for (row, detail) in [(7, "BTCUSDT buy 0.1 @ 60000"), (0, ""), (u64::MAX, "ордер {x} #3")]
    {
        let refusal = RefusalCoreOrder::CancelNotHeldRow { row, detail: detail.to_string() };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!(
                "not in this node's order registry: the venue reports it and this node holds it as \
                 UnknownOrder #{row} ({detail}), because it was placed before a restart or outside this node. \
                 Nothing was sent to the venue and `cancel` cannot reach it: cancel it at the venue \
                 (or, on a demo account, `vike-trader trade reconcile cancel {row}` sends the cancel)"
            )
        );
    }
    renders(&RefusalCoreOrder::CancelNotHeldYet);
    assert_eq!(
        RefusalCoreOrder::CancelNotHeldYet.to_string(),
        "not in this node's order registry yet: the ownership file remembers it from before the \
         restart and the first reconcile pass has not judged it. Nothing was sent to the venue; \
         once the pass has run it is either adopted (cancel it again) or held as an UnknownOrder \
         (then cancel it at the venue)"
    );
    for (count, rows) in [(1, "#4"), (7, "#1, #2, #3, #4, #5 and 2 more")] {
        let refusal = RefusalCoreOrder::CancelNotHeldRows { count, rows: rows.to_string() };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!(
                "not in this node's order registry, so nothing was sent to the venue. This node holds {count} \
                 UnknownOrder row(s) for venue orders its registry does not know ({rows}; see `vike-trader trade \
                 recon ls`): an order placed before a restart is one of them and still rests at its venue. \
                 It cannot be cancelled from here: cancel it at the venue"
            )
        );
    }
    renders(&RefusalCoreOrder::CancelNotHeldUnknown);
    assert_eq!(
        RefusalCoreOrder::CancelNotHeldUnknown.to_string(),
        "not in this node's order registry (never placed here, or a mistyped id), so nothing was \
         sent to the venue"
    );
    // a chain member's three (`CoreThread::order_location`), each naming the order and its chain's newest: no word says the
    // order named was replaced, which its chain's newest member was not
    let (order, head): (vike_model::OrderClientId, vike_model::OrderClientId) =
        ("b6s1".into(), "b6s9".into());
    let cases = [
        (
            RefusalCoreOrder::CancelChainEnded { order: order.clone(), last: head.clone() },
            "b6s1 is an order of a modify chain that has ended (its last order is b6s9): nothing was sent to the \
             venue (or the chain's live order rests at the venue unheld since a restart: see `vike-trader trade \
             recon ls`)",
        ),
        (
            RefusalCoreOrder::CancelChainNotHeldYet { order: order.clone(), head: head.clone() },
            "b6s1 is an order of a modify chain whose live order is b6s9, which the ownership file remembers from \
             before the restart and the first reconcile pass has not adopted yet. Nothing was sent to the venue; \
             once the pass has run, b6s9 is either adopted (cancel it again) or held as an UnknownOrder (then cancel \
             it at the venue)",
        ),
        (
            RefusalCoreOrder::CancelChainRow { order: order.clone(), head: head.clone(), row: 7 },
            "b6s1 is an order of a modify chain whose live order is b6s9, which the venue reports and this node \
             holds as UnknownOrder #7 since a restart. Nothing was sent to the venue and `cancel` cannot reach it: \
             cancel it at the venue (or, on a demo account, `vike-trader trade reconcile cancel 7` sends the cancel)",
        ),
    ];
    for (refusal, words) in cases {
        renders(&refusal);
        assert_eq!(refusal.to_string(), words);
        assert!(!words.contains("replaced"), "{words}");
    }
}

/// An operator's modify that reaches no live order (`CoreThread::report_unheld_modify`): the cancel's one resolution in
/// the modify's words, each naming the order and the one it reaches.
#[test]
fn every_unheld_modify_renders_back_to_its_words() {
    let (order, head): (vike_model::OrderClientId, vike_model::OrderClientId) =
        ("b6s1".into(), "b6s9".into());
    let cases = [
        (
            RefusalCoreOrder::ModifyNotAdoptedYet { order: order.clone(), head: head.clone() },
            "the modify of b6s1 reaches b6s9, an order the ownership file remembers from before the restart that \
             the first reconcile pass has not adopted yet. Nothing was sent to the venue; once the pass has run, \
             b6s9 is either adopted (modify it again) or held as an UnknownOrder (then change it at the venue)",
        ),
        (
            RefusalCoreOrder::ModifyHeldAsRow { order: order.clone(), head: head.clone(), row: 7 },
            "the modify of b6s1 reaches b6s9, which the venue reports and this node holds as UnknownOrder #7, \
             because it was placed before a restart or outside this node. Nothing was sent to the venue and \
             `modify` cannot reach it: change it at the venue",
        ),
        (
            RefusalCoreOrder::ModifyChainEnded { order: order.clone(), last: head.clone() },
            "the modify of b6s1 reaches no live order: its modify chain has ended (its last order is b6s9), so \
             nothing was sent to the venue (or the chain's live order rests at the venue unheld since a restart: see \
             `vike-trader trade recon ls`)",
        ),
        (
            RefusalCoreOrder::ModifyNeverPlaced,
            "the modify reaches no order this node holds or remembers (never placed here, or a mistyped id), so \
             nothing was sent to the venue",
        ),
        (
            RefusalCoreOrder::MountHoldsShare {
                mount: vike_model::MountId::new("grid-1"),
                symbol: vike_marketdata::Symbol::new("BTCUSDT"),
            },
            "stop strategy grid-1 first: it holds the share of BTCUSDT this order would take, and your own share \
             does not cover it. Unmount it (its share is then yours), then close by hand; or `vike-trader trade \
             strategy unmount grid-1 --close` has the core close its share",
        ),
        (
            RefusalCoreOrder::MountUnmounting { mount: vike_model::MountId::new("grid-1") },
            "strategy grid-1 is closing this position; it is removed once flat",
        ),
    ];
    for (refusal, words) in cases {
        renders(&refusal);
        assert_eq!(refusal.to_string(), words);
    }
}

/// The two unanswered-command advisories keep the words their constants always held, and the backstop renders too.
#[test]
fn the_watchdog_advisories_render_back_to_their_words() {
    renders(&RefusalCoreOrder::UnansweredCancel);
    renders(&RefusalCoreOrder::UnansweredModify);
    renders(&RefusalCoreOrder::StuckOrderBackstop);
    assert_eq!(
        RefusalCoreOrder::UnansweredCancel.to_string(),
        "watchdog: no venue answer to the cancel, not even after the order's confirm: outcome unknown; the order, \
         if live, is still resting"
    );
    assert_eq!(
        RefusalCoreOrderId::UnansweredModify.template(),
        "watchdog: no venue answer to the modify, not even after the order's confirm: outcome unknown; the order \
         may keep its old terms"
    );
    for (gtd_expiry, now) in [(0, 1), (i64::MIN, i64::MAX)] {
        renders(&RefusalCoreOrder::ExpiredBeforeRelease { gtd_expiry, now });
    }
}

/// A combo its venue cannot take (`apply/combo.rs`), in the words its `format!` wrote before it was typed.
#[test]
fn the_combo_rejects_render_back_to_their_words() {
    for venue in [vike_model::Venue::Bybit, vike_model::Venue::Ibkr] {
        let refusal = RefusalCoreOrder::ComboUnsupported { venue };
        renders(&refusal);
        assert_eq!(refusal.to_string(), format!("venue {venue} does not support combo orders"));
        let refusal = RefusalCoreOrder::ComboLegLimit { venue };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!(
                "venue {venue} takes no limit per combo leg: no venue row does, only a paper book fills one"
            )
        );
    }
}

/// A trading-status refusal that names its account: the words `refusal_words` wrote before
/// (`{denial}: account={key}[: {why}]`), and the error the drain builds directly is the checked one.
#[test]
fn every_account_refusal_renders_back_to_its_words() {
    for account in accounts() {
        for why in ["", "not armed: no LIVE keys", "ключи: {нет}"] {
            let said = RefusalCoreOrder::AccountNotRunningWhy { account, why: why.to_string() };
            assert_eq!(
                said.to_string(),
                format!("{}: account={account}: {why}", RefusalOrderDenial::AccountNotRunning)
            );
            renders(&said);
            drained(RefusalOrderDenial::AccountNotRunning, said);
        }
        for (denial, said) in [
            (
                RefusalOrderDenial::AccountNotRunning,
                RefusalCoreOrder::AccountNotRunning { account },
            ),
            (RefusalOrderDenial::AccountStopped, RefusalCoreOrder::AccountStopped { account }),
            (RefusalOrderDenial::OrdersHeld, RefusalCoreOrder::OrdersHeld { account }),
        ] {
            assert_eq!(said.to_string(), format!("{denial}: account={account}"));
            renders(&said);
            drained(denial, said);
        }
    }
    // a status refusal that names no account is its denial's own error, no words beside it (SPEC_NO_TEXT §5.2)
    for denial in [
        RefusalOrderDenial::Halted,
        RefusalOrderDenial::MountBudgetLatch,
        RefusalOrderDenial::GatewayLinkDown,
    ] {
        let (lane, reason, error) = DrainRefusal::status(denial, None).into_parts();
        assert_eq!((lane, reason.as_str()), (denial, ""));
        assert_eq!(error, denial.checked_error());
    }
}

/// Every refusal the strategy drain types ([`RefusalCoreDrain`]), at edge values (an empty and a non-ASCII symbol or
/// name, the integer extremes, an empty declared set), renders back to its words from its id and params alone, and its
/// words are the bytes the drain's `format!` (or constant) wrote before it was typed; `DrainRefusal::of` publishes
/// that checked error and its lane, no words beside it (SPEC_NO_TEXT §5.2). Every id is built here.
#[test]
fn every_drain_refusal_renders_back_to_its_words() {
    use vike_marketdata::Symbol;
    use vike_model::{
        RefusalOrderDenial as D, RefusalOrderList, RefusalOrderTerms, TimeInForce, Venue,
    };
    let symbols = ["BTCUSDT", "", "ЭФИР-{1}"];
    let names = ["BTCUSDT.P", "", "ордер {x}"];
    let ints = [0, -1, i64::MIN, i64::MAX];
    let mut said: Vec<(D, RefusalCoreDrain, String)> = vec![
        (
            D::BrokenList,
            RefusalCoreDrain::ListNamesLegIds,
            "a strategy's order list may not name its own leg ids: the core mints every strategy order's id so its \
             strategy travels on it"
                .to_string(),
        ),
        (
            D::BrokenList,
            RefusalCoreDrain::ListBroken { refusal: RefusalOrderList::LinkedToNothing { leg: 1 } },
            "leg 1 is linked to nothing".to_string(),
        ),
        (
            D::BrokenList,
            RefusalCoreDrain::ListBroken { refusal: RefusalOrderList::LadderNoTarget },
            "a ladder needs one take-profit target or more".to_string(),
        ),
    ];
    for requested in symbols.map(Symbol::from) {
        for own in names {
            for (mount, declared) in [(0, ""), (usize::MAX, "BTCUSDT,ETHUSDT"), (3, "ЭФИР")] {
                for venue in [Venue::Bybit, Venue::Sim] {
                    said.push((
                        D::UndeclaredSymbol,
                        RefusalCoreDrain::UndeclaredSymbol {
                            requested,
                            mount,
                            venue,
                            own: own.to_string(),
                            declared: declared.to_string(),
                        },
                        format!(
                            "undeclared symbol `{requested}`: mount {mount} on {venue}/{own} declared \
                             [{declared}]"
                        ),
                    ));
                }
            }
            said.push((
                D::UndeclaredSymbol,
                RefusalCoreDrain::OtherSymbol { own: own.to_string(), requested },
                format!(
                    "this mount trades {own} only: an order on {requested} is refused, never sent on {own}; a \
                     strategy that trades {requested} too declares it (its `symbols`), which mounts it as a leg"
                ),
            ));
        }
        for venue in [Venue::Okx, Venue::Hyperliquid] {
            said.push((
                D::BrokenTerms,
                RefusalCoreDrain::ReleaseNamesVenue { venue, symbol: requested },
                format!(
                    "a strategy's price condition reads its own venue only: this one names {venue} for {requested} \
                     (a strategy reads another venue through its own reference leg)"
                ),
            ));
        }
    }
    for input in names {
        for closed in ints {
            for at in ints {
                said.push((
                    D::InputHold,
                    RefusalCoreDrain::InputStale { input: input.to_string(), closed, at },
                    format!(
                        "input-stale: the input `{input}` last closed at {closed} ms, more than two of its bars \
                         before this decision ({at} ms), so an opening order waits for a fresh bar; a reduce is not \
                         held (decision 0271)"
                    ),
                ));
                for due in [0, i64::MAX] {
                    said.push((
                        D::InputHold,
                        RefusalCoreDrain::InputMissing { input: input.to_string(), due, closed, at },
                        format!(
                            "input-stale: the input `{input}` is missing its bar closing at {due} ms, a span its \
                             market traded in (a later bar came, or two of its bars of open market passed since its \
                             newest closed at {closed} ms), by this decision ({at} ms), so an opening order waits for \
                             a fresh bar; a reduce is not held (decision 0271)"
                        ),
                    ));
                }
            }
        }
    }
    for close in ints {
        said.push((
            D::InputHold,
            RefusalCoreDrain::StepAwaiting { close },
            format!(
                "input-stale: the strategy has not decided at {close} ms, as a bar of its series has not come, so an \
                 opening order waits for it; a reduce is not held (decision 0307)"
            ),
        ));
    }
    for symbol in ["BTCUSDT", "", "ЭФИР-{1}"].map(vike_marketdata::Symbol::from) {
        for (bars, warmup) in [(0, 1), (7, 7), (usize::MAX - 1, usize::MAX)] {
            said.push((
                D::WarmingUp,
                RefusalCoreDrain::WarmingUp { symbol, bars, warmup },
                format!(
                    "warming-up: {symbol} has closed {bars} bars, and its strategy trades a coin only past its first \
                     {warmup} (its `warmup`), so an opening order on it waits; a reduce is not held"
                ),
            ));
        }
    }
    for leg in [0, 7, usize::MAX] {
        for refusal in [
            RefusalOrderTerms::GtdWithoutExpiry,
            RefusalOrderTerms::ExpiryOffGtd { tif: TimeInForce::Ioc },
        ] {
            let words = format!("leg {leg}: {refusal}");
            said.push((D::BrokenList, RefusalCoreDrain::ListLeg { leg, refusal }, words));
        }
    }
    for error in ["", "No space left on device (os error 28)", "диск {полон}"] {
        said.push((
            D::BrokenRebalance,
            RefusalCoreDrain::RebalanceUnjournaled { error: error.to_string() },
            format!("the journal refused its write-ahead record ({error}): nothing was sent"),
        ));
    }
    let mut built = std::collections::HashSet::new();
    for (denial, refusal, words) in said {
        assert_eq!(refusal.to_string(), words);
        let checked = refusal.checked_error();
        assert_eq!(checked, Some(refusal.error_code()), "{refusal:?} renders back to {words:?}");
        built.insert(refusal.id());
        let (lane, reason, error) = DrainRefusal::of(denial, &refusal).into_parts();
        assert_eq!((lane, reason.as_str(), error), (denial, "", checked));
    }
    assert_eq!(built.len(), RefusalCoreDrainId::ALL.len(), "every id is built here");
}

/// An operator's confirm that drops no orphan position ([`RefusalCoreOrphanDrop`]): each refusal, at edge values (an
/// empty and a non-ASCII symbol, a negative, a fractional and a non-finite figure), renders back to its words from its
/// id and params alone, and its words are the bytes `drop_orphan_position`'s `format!` wrote before it was typed. Every
/// id is built here.
#[test]
fn every_orphan_drop_refusal_renders_back_to_its_words() {
    use vike_marketdata::Symbol;
    let figures = [0.0, -0.5, 1.25e-7, 60_000.0, f64::NAN, f64::INFINITY];
    let mut said: Vec<(RefusalCoreOrphanDrop, String)> = Vec::new();
    for symbol in ["BTCUSDT", "", "ЭФИР-{1}"].map(Symbol::from) {
        for (now, saw) in figures.iter().zip(figures.iter().rev()).map(|(a, b)| (*a, *b)) {
            said.push((
                RefusalCoreOrphanDrop::QuantityMoved { symbol, now, saw },
                format!(
                    "NOT dropped: the local {symbol} is now {now} where the pass saw {saw}; the next pass \
                     re-raises it"
                ),
            ));
        }
        for left in figures {
            said.push((
                RefusalCoreOrphanDrop::FillRefused { symbol, left },
                format!(
                    "NOT dropped: the engine refused the closing fill, {symbol} still reads {left}"
                ),
            ));
        }
    }
    for average_price in figures {
        said.push((
            RefusalCoreOrphanDrop::UnusablePrice { average_price },
            format!(
                "NOT dropped: the local average price {average_price} is not a usable close price"
            ),
        ));
    }
    let mut built = std::collections::HashSet::new();
    for (refusal, words) in said {
        assert_eq!(refusal.to_string(), words);
        assert_eq!(
            refusal.checked_error(),
            Some(refusal.error_code()),
            "{refusal:?} renders back to {words:?}"
        );
        built.insert(refusal.id());
    }
    assert_eq!(built.len(), RefusalCoreOrphanDropId::ALL.len(), "every id is built here");
}

/// `DrainRefusal::status` of `said`: the lane and the error the drain publishes, no words beside it.
fn drained(denial: RefusalOrderDenial, said: RefusalCoreOrder) {
    let checked = said.checked_error();
    let (lane, reason, error) = DrainRefusal::status(denial, Some(said)).into_parts();
    assert_eq!((lane, reason.as_str()), (denial, ""));
    assert_eq!(error, checked, "the drain's direct error is the checked one");
}

/// What the write each core order refusal `id` refuses DID, with the `RefusalOrderId` the core once set beside it when
/// it set one (the others carried the variant's own id, a denial's, or ride no event), one line of reason per row.
/// ⚠ EXHAUSTIVE, no `_` arm: a new variant does not compile until it is judged here.
fn did(id: RefusalCoreOrderId) -> (FailureOutcome, Option<vike_model::RefusalOrderId>) {
    use FailureOutcome::{NotSent, OutcomeUnknown};
    use RefusalCoreOrderId as I;
    use vike_model::RefusalOrderId as R;
    match id {
        // no venue answer even after the confirm: the order may rest at the venue, so a read resolves it
        I::StuckOrderBackstop => (OutcomeUnknown, None),
        // a HELD exit: the core that died kept it off the venue, so it never left
        I::HeldExitLost => (NotSent, None),
        // a held order whose lifetime ended while held: it expires instead of being sent
        I::ExpiredBeforeRelease => (NotSent, None),
        // the operator's cancel reaches no order this node holds: the cancel is not sent (each one's words say so)
        I::CancelNotHeld => (NotSent, None),
        // the same, the id a held UnknownOrder row carries: the cancel is not sent, the row's order still rests
        I::CancelNotHeldRow => (NotSent, None),
        // the same, an id the first reconcile pass has not judged yet: not sent
        I::CancelNotHeldYet => (NotSent, None),
        // the same, while UnknownOrder rows are held: not sent
        I::CancelNotHeldRows => (NotSent, None),
        // the same, an id nothing knows: not sent
        I::CancelNotHeldUnknown => (NotSent, None),
        // a chain member's cancel whose chain's live order this node cannot reach: not sent
        I::CancelChainEnded | I::CancelChainNotHeldYet | I::CancelChainRow => (NotSent, None),
        // a cancel or a modify sent and never answered: it may have reached the venue
        I::UnansweredCancel | I::UnansweredModify => (OutcomeUnknown, Some(R::OutcomeUnknown)),
        // the trading status refuses it at the node (no engine runs the account): never sent
        I::AccountNotRunningWhy | I::AccountNotRunning => (NotSent, None),
        // the account was stopped in the running node: refused at the node, never sent
        I::AccountStopped => (NotSent, None),
        // the account's orders are held at its arming: refused at the node, never sent
        I::OrdersHeld => (NotSent, None),
        // a combo the venue's capability row cannot hold: refused before it is sent
        I::ComboUnsupported | I::ComboLegLimit => (NotSent, Some(R::VenueCapability)),
        // a bracket's or a list's legs refused whole by the capability preflight, before anything is sent
        I::BracketSibling | I::ListSibling | I::ListCannotHold => {
            (NotSent, Some(R::VenueCapability))
        }
        // a lone leg of a list with a release the node would hold: refused at accept, never held or sent
        I::ListLegTakesNoRelease => (NotSent, None),
        // a bracket leg's modify the venue cannot make in place: refused before it is sent
        I::ModifyBracketLeg => (NotSent, Some(R::VenueCapability)),
        // a modify the core refuses before it starts: nothing is sent and the order keeps its terms (the id it once
        // set, `order.amend_refused`, says `Refused`, a venue's no, which the core never states for itself)
        I::ModifyCoreHeldStop
        | I::ModifyAccountStopped
        | I::ModifyInFlight
        | I::ModifyNamesNothing => (NotSent, None),
        // an operator's modify that reaches no live order (the cancel's one resolution): nothing is sent
        I::ModifyNotAdoptedYet
        | I::ModifyHeldAsRow
        | I::ModifyChainEnded
        | I::ModifyNeverPlaced => (NotSent, None),
        // an operator's order on a live strategy's share: refused at dispatch, before its record, never sent
        I::MountHoldsShare | I::MountUnmounting => (NotSent, None),
    }
}

/// The capability preflight's whole-group refusals and the modifies the core refuses before they start
/// (`apply/submit.rs`, `apply/order_list.rs`, `apply/modify.rs`), in the words their `format!` wrote before, byte for
/// byte: the event carries only the error since SPEC_NO_TEXT §5, so a screen renders these.
#[test]
fn the_group_and_modify_refusals_render_back_to_their_words() {
    let cases = [
        (
            RefusalCoreOrder::BracketSibling {
                culprit: "c-sl".into(),
                leg: "stop_loss",
                venue: vike_model::Venue::Polymarket,
            },
            "BRACKET_ATOMIC_REFUSED: culprit=c-sl leg=stop_loss venue=polymarket",
        ),
        (
            RefusalCoreOrder::ListSibling {
                culprit: "c-2".into(),
                leg: 2,
                venue: vike_model::Venue::Ig,
            },
            "ORDER_LIST_ATOMIC_REFUSED: culprit=c-2 leg=2 venue=ig",
        ),
        (
            RefusalCoreOrder::ListCannotHold { reason: "ORDER_LIST_UNSUPPORTED: venue=ig".into() },
            "ORDER_LIST_UNSUPPORTED: venue=ig",
        ),
        (
            RefusalCoreOrder::ListLegTakesNoRelease,
            "a leg of an order list takes no release the node holds: held, it would be out of its list's reach",
        ),
        (
            RefusalCoreOrder::ModifyCoreHeldStop { id: "arm-7".into() },
            "arm-7 is a stop this node holds itself (its venue rests none): it is moved by `cancel arm-7` and a new \
             stop, not by a modify",
        ),
        (
            RefusalCoreOrder::ModifyAccountStopped {
                said: "ACCOUNT_NOT_RUNNING: account=bybit".into(),
            },
            "ACCOUNT_NOT_RUNNING: account=bybit: the account is stopped and its orders are cancelled, so none is \
             changed",
        ),
        (
            RefusalCoreOrder::ModifyBracketLeg {
                venue: vike_model::Venue::Ig,
                kind: "stop".into(),
            },
            "ig cannot change a stop in place and this order is a leg of a bracket: cancel the bracket's leg and \
             place the new one by hand",
        ),
        (
            RefusalCoreOrder::ModifyInFlight { order: "c-1".into() },
            "a modify of order c-1 is already in flight; wait for it to end",
        ),
        (RefusalCoreOrder::ModifyNamesNothing, "a modify names neither a quantity nor a price"),
    ];
    for (refusal, words) in cases {
        renders(&refusal);
        assert_eq!(refusal.to_string(), words);
    }
}

/// Every core order refusal declares what its write did ([`did`]): `Refused` is only a venue's no, which the core
/// never states for itself, so an order the venue may still hold is never said refused. Where the core once set an
/// `RefusalOrderId` beside it, the outcome is that id's (`failure_outcome()`, pinned by `vike-model`).
#[test]
fn every_core_order_refusal_declares_what_its_write_did() {
    for id in RefusalCoreOrderId::ALL {
        let (outcome, old) = did(id);
        assert_eq!(id.failure_outcome(), outcome, "{id:?}");
        if let Some(old) = old {
            assert_eq!(old.failure_outcome(), outcome, "{id:?} says what its old id said");
        }
    }
}
